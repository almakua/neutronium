use std::ops::Range;

use alacritty_terminal::{
    grid::Dimensions,
    index::Point,
    term::{TermMode, cell::Flags},
    vte::ansi::{Color, CursorShape, NamedColor},
};
use gpui::{
    AnyElement, Bounds, Context, CursorStyle, ElementInputHandler, EntityInputHandler, Font,
    Hitbox, HitboxBehavior, Hsla, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point as GpuiPoint, Render, SharedString, Size,
    StatefulInteractiveElement, StrikethroughStyle, Styled, TextRun, UTF16Selection,
    UnderlineStyle, Window, canvas, div, fill, font, point, prelude::*, px, size,
};
use theme::{Config, Theme};

use crate::{
    color::indexed_rgb,
    terminal::{Hover, Terminal},
};

// one run of text shaped as a unit and painted at a cell
struct Segment {
    origin: GpuiPoint<Pixels>,
    text: SharedString,
    runs: Vec<TextRun>,
    // forced advance of every glyph, keeps text on the cell grid
    advance: Pixels,
}

struct CursorMark {
    bounds: Bounds<Pixels>,
    shape: CursorShape,
}

// everything the paint step needs, built while the terminal is locked
pub(crate) struct Frame {
    bounds: Bounds<Pixels>,
    hitbox: Hitbox,
    font_size: Pixels,
    line_h: Pixels,
    backgrounds: Vec<(Bounds<Pixels>, Hsla)>,
    overlays: Vec<(Bounds<Pixels>, Hsla)>,
    segments: Vec<Segment>,
    cursor: Option<CursorMark>,
    marked: Option<(GpuiPoint<Pixels>, SharedString, Hsla)>,
    link: bool,
    reporting: bool,
}

struct Palette<'a> {
    theme: &'a Theme,
    dynamic: &'a alacritty_terminal::term::color::Colors,
}

impl Palette<'_> {
    fn rgb(rgb: alacritty_terminal::vte::ansi::Rgb) -> Hsla {
        gpui::rgb((u32::from(rgb.r) << 16) | (u32::from(rgb.g) << 8) | u32::from(rgb.b)).into()
    }

    fn resolve(&self, color: Color) -> Hsla {
        match color {
            Color::Spec(rgb) => Self::rgb(rgb),
            Color::Indexed(i) => {
                if let Some(rgb) = self.dynamic[usize::from(i)] {
                    Self::rgb(rgb)
                } else if i < 16 {
                    self.theme.ansi[usize::from(i)]
                } else {
                    let (r, g, b) = indexed_rgb(i);
                    gpui::rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into()
                }
            }
            Color::Named(name) => {
                let index = name as usize;
                if let Some(rgb) = self.dynamic[index] {
                    return Self::rgb(rgb);
                }
                match name {
                    NamedColor::Foreground | NamedColor::BrightForeground => self.theme.fg,
                    NamedColor::DimForeground => self.theme.fg.opacity(0.7),
                    NamedColor::Background => self.theme.crust,
                    NamedColor::Cursor => self.theme.cursor,
                    _ if index < 16 => self.theme.ansi[index],
                    // dim colors follow the DimBlack..DimWhite block after the cursor slot
                    _ => {
                        self.theme.ansi[(index - NamedColor::DimBlack as usize).min(7)].opacity(0.7)
                    }
                }
            }
        }
    }
}

// builds one row of segments and background runs
struct RowBuilder {
    row: usize,
    open: Option<OpenSegment>,
    pending_blanks: usize,
    background: Option<(usize, Hsla, usize)>,
}

struct OpenSegment {
    start: usize,
    text: String,
    runs: Vec<TextRun>,
    style: (usize, Hsla, bool, bool),
}

impl RowBuilder {
    fn new(row: usize) -> Self {
        Self {
            row,
            open: None,
            pending_blanks: 0,
            background: None,
        }
    }
}

struct FrameBuilder {
    origin: GpuiPoint<Pixels>,
    cell_w: Pixels,
    line_h: Pixels,
    fonts: [Font; 4],
    backgrounds: Vec<(Bounds<Pixels>, Hsla)>,
    segments: Vec<Segment>,
}

impl FrameBuilder {
    fn cell_origin(&self, row: usize, col: usize) -> GpuiPoint<Pixels> {
        point(
            self.origin.x + self.cell_w * col as f32,
            self.origin.y + self.line_h * row as f32,
        )
    }

    fn flush_background(&mut self, row: &mut RowBuilder) {
        if let Some((start, color, cols)) = row.background.take() {
            let bounds = Bounds::new(
                self.cell_origin(row.row, start),
                size(self.cell_w * cols as f32, self.line_h),
            );
            self.backgrounds.push((bounds, color));
        }
    }

    fn flush_segment(&mut self, row: &mut RowBuilder, wide_advance: Option<Pixels>) {
        row.pending_blanks = 0;
        if let Some(open) = row.open.take() {
            self.segments.push(Segment {
                origin: self.cell_origin(row.row, open.start),
                text: open.text.into(),
                runs: open.runs,
                advance: wide_advance.unwrap_or(self.cell_w),
            });
        }
    }
}

impl Terminal {
    // regular, bold, italic, bold italic
    fn fonts(&self) -> [Font; 4] {
        let base = theme::fonts::with_symbols(self.font_family.clone());
        [
            base.clone(),
            base.clone().bold(),
            base.clone().italic(),
            base.bold().italic(),
        ]
    }

    fn refresh_metrics(&mut self, window: &Window, cx: &Context<Self>) {
        let config = cx.try_global::<Config>().cloned().unwrap_or_default();
        self.font_family = config
            .terminal_font_family
            .unwrap_or(config.font_family)
            .into();
        self.font_size = px(config.terminal_font_size.unwrap_or(config.font_size));
        let id = window
            .text_system()
            .resolve_font(&theme::fonts::with_symbols(self.font_family.clone()));
        self.cell_w = window
            .text_system()
            .ch_advance(id, self.font_size)
            .unwrap_or(px(8.));
        self.line_h = (self.font_size * 1.3).round();
    }

    // locks the terminal and turns the visible grid into paint instructions
    fn build_frame(
        &mut self,
        bounds: Bounds<Pixels>,
        hitbox: Hitbox,
        theme: &Theme,
        window: &Window,
    ) -> Frame {
        let focused = self.focus_handle.is_focused(window) && window.is_window_active();
        let term = self.term.lock();
        let content = term.renderable_content();
        let palette = Palette {
            theme,
            dynamic: content.colors,
        };
        let (cols, rows) = (term.columns(), term.screen_lines());
        let offset = content.display_offset as i32;
        let cursor_point = content.cursor.point;
        let cursor_shape = content.cursor.shape;
        let block_cursor = focused && cursor_shape == CursorShape::Block;
        let task_links = self.task_underlines(&term, offset, rows);

        let mut builder = FrameBuilder {
            origin: bounds.origin,
            cell_w: self.cell_w,
            line_h: self.line_h,
            fonts: self.fonts(),
            backgrounds: Vec::new(),
            segments: Vec::new(),
        };
        let mut row: Option<RowBuilder> = None;
        let mut cursor_cells = 1;

        for cell in content.display_iter {
            let flags = cell.flags;
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let line = cell.point.line.0;
            let col = cell.point.column.0;
            let row_ix = (line + offset) as usize;
            if row.as_ref().is_none_or(|r| r.row != row_ix) {
                if let Some(mut done) = row.take() {
                    builder.flush_background(&mut done);
                    builder.flush_segment(&mut done, None);
                }
                row = Some(RowBuilder::new(row_ix));
            }
            let r = row.as_mut().unwrap();

            let wide = flags.contains(Flags::WIDE_CHAR);
            let width = if wide { 2 } else { 1 };
            let at_cursor = cell.point == cursor_point;
            if at_cursor && wide {
                cursor_cells = 2;
            }

            let mut fg = palette.resolve(cell.fg);
            let mut bg =
                (cell.bg != Color::Named(NamedColor::Background)).then(|| palette.resolve(cell.bg));
            if flags.contains(Flags::INVERSE) {
                let old_fg = fg;
                fg = bg.unwrap_or(theme.crust);
                bg = Some(old_fg);
            }
            if at_cursor && block_cursor {
                fg = theme.crust;
                bg = Some(theme.cursor);
            }
            if flags.contains(Flags::HIDDEN) {
                fg = bg.unwrap_or(theme.crust);
            }
            if flags.contains(Flags::DIM) {
                fg = fg.opacity(0.7);
            }

            // background runs
            match (bg, r.background) {
                (Some(color), Some((start, run_color, len))) if run_color == color => {
                    r.background = Some((start, color, len + width));
                    let _ = start;
                }
                (Some(color), _) => {
                    builder.flush_background(r);
                    r.background = Some((col, color, width));
                }
                (None, _) => builder.flush_background(r),
            }

            // text
            let linked = self
                .hover
                .as_ref()
                .is_some_and(|h: &Hover| h.line == line && h.cols.contains(&col))
                || task_links
                    .iter()
                    .any(|(l, cols)| *l == line && cols.contains(&col));
            let underline = linked || flags.intersects(Flags::ALL_UNDERLINES);
            let strike = flags.contains(Flags::STRIKEOUT);
            let ch = if cell.c.is_control() { ' ' } else { cell.c };
            let zero = cell.zerowidth().unwrap_or_default();
            let blank = ch == ' ' && !underline && !strike && zero.is_empty();
            if blank {
                if r.open.is_some() {
                    r.pending_blanks += 1;
                }
                continue;
            }
            let font_ix = usize::from(flags.contains(Flags::BOLD))
                + 2 * usize::from(flags.contains(Flags::ITALIC));
            let style = (font_ix, fg, underline, strike);
            let run_font = builder.fonts[font_ix].clone();
            let run_for = |len: usize| TextRun {
                len,
                font: run_font.clone(),
                color: fg,
                background_color: None,
                underline: underline.then(|| UnderlineStyle {
                    thickness: px(1.),
                    color: Some(if linked { theme.accent } else { fg }),
                    wavy: false,
                }),
                strikethrough: strike.then(|| StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(fg),
                }),
            };
            if wide {
                builder.flush_segment(r, None);
                let mut text = String::from(ch);
                text.extend(zero);
                let len = text.len();
                builder.segments.push(Segment {
                    origin: builder.cell_origin(r.row, col),
                    text: text.into(),
                    runs: vec![run_for(len)],
                    advance: builder.cell_w * 2.,
                });
                continue;
            }
            let open = r.open.get_or_insert_with(|| OpenSegment {
                start: col,
                text: String::new(),
                runs: Vec::new(),
                style,
            });
            // deferred blanks join the segment with the style of what follows
            let mut added =
                r.pending_blanks + ch.len_utf8() + zero.iter().map(|c| c.len_utf8()).sum::<usize>();
            open.text.extend(std::iter::repeat_n(' ', r.pending_blanks));
            r.pending_blanks = 0;
            open.text.push(ch);
            open.text.extend(zero);
            if open.style == style
                && let Some(last) = open.runs.last_mut()
            {
                last.len += added;
                added = 0;
            }
            if added > 0 {
                open.runs.push(run_for(added));
                open.style = style;
            }
        }
        if let Some(mut done) = row.take() {
            builder.flush_background(&mut done);
            builder.flush_segment(&mut done, None);
        }

        // selection and search highlights
        let mut overlays = Vec::new();
        let span = |row: usize, from: usize, to: usize, color: Hsla| {
            let origin = point(
                bounds.origin.x + self.cell_w * from as f32,
                bounds.origin.y + self.line_h * row as f32,
            );
            (
                Bounds::new(
                    origin,
                    size(self.cell_w * (to - from + 1) as f32, self.line_h),
                ),
                color,
            )
        };
        let visible_lines = -offset..(rows as i32 - offset);
        let mut line_spans = |start: Point, end: Point, block: bool, color: Hsla| {
            for line in
                start.line.0.max(visible_lines.start)..=end.line.0.min(visible_lines.end - 1)
            {
                let (from, to) = if block {
                    (
                        start.column.0.min(end.column.0),
                        start.column.0.max(end.column.0),
                    )
                } else {
                    (
                        if line == start.line.0 {
                            start.column.0
                        } else {
                            0
                        },
                        if line == end.line.0 {
                            end.column.0
                        } else {
                            cols - 1
                        },
                    )
                };
                if from <= to {
                    overlays.push(span(
                        (line + offset) as usize,
                        from,
                        to.min(cols - 1),
                        color,
                    ));
                }
            }
        };
        if let Some(find) = &self.find {
            let first = find
                .matches
                .partition_point(|m| m.1.line.0 < visible_lines.start);
            for (ix, (start, end)) in find.matches.iter().enumerate().skip(first) {
                if start.line.0 >= visible_lines.end {
                    break;
                }
                let color = if find.current == Some(ix) {
                    theme.find_match_active
                } else {
                    theme.find_match
                };
                line_spans(*start, *end, false, color);
            }
        }
        if let Some(selection) = content.selection {
            line_spans(
                selection.start,
                selection.end,
                selection.is_block,
                theme.selection,
            );
        }

        // cursor, a focused block is already drawn through the cell colors
        let cursor_row = cursor_point.line.0 + offset;
        let cursor = (cursor_shape != CursorShape::Hidden
            && (0..rows as i32).contains(&cursor_row)
            && !(block_cursor && self.marked.is_none()))
        .then(|| {
            let origin = builder.cell_origin(cursor_row as usize, cursor_point.column.0);
            CursorMark {
                bounds: Bounds::new(origin, size(self.cell_w * cursor_cells as f32, self.line_h)),
                shape: if focused {
                    cursor_shape
                } else {
                    CursorShape::HollowBlock
                },
            }
        });
        let marked = self
            .marked
            .clone()
            .filter(|_| (0..rows as i32).contains(&cursor_row))
            .map(|text| {
                (
                    builder.cell_origin(cursor_row as usize, cursor_point.column.0),
                    SharedString::from(text),
                    theme.fg,
                )
            });

        let mode = content.mode;
        Frame {
            bounds,
            hitbox,
            font_size: self.font_size,
            line_h: self.line_h,
            backgrounds: builder.backgrounds,
            overlays,
            segments: builder.segments,
            cursor,
            marked,
            link: self.hover.is_some(),
            reporting: mode.intersects(TermMode::MOUSE_MODE),
        }
    }

    fn render_find_bar(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let query = find.query.read(cx).text();
        let status = if query.is_empty() {
            String::new()
        } else if find.matches.is_empty() {
            "No results".to_string()
        } else {
            format!(
                "{} of {}",
                find.current
                    .map_or("?".to_string(), |c| (c + 1).to_string()),
                find.matches.len()
            )
        };
        let (case, regex) = (find.options.case_sensitive, find.options.regex);
        let query_input = find.query.clone();

        let toggle = |id: &'static str, on: bool| {
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(4.))
                .text_xs()
                .cursor_pointer()
                .text_color(if on { theme.fg } else { theme.muted_fg })
                .when(on, |d| d.bg(theme.selection))
                .hover(|s| s.bg(theme.hover))
        };
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .h(px(24.))
                .px_2()
                .rounded(px(4.))
                .text_xs()
                .cursor_pointer()
                .text_color(theme.muted_fg)
                .hover(|s| s.bg(theme.hover).text_color(theme.fg))
                .child(label)
        };

        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .p_2()
                .bg(theme.mantle)
                .border_b_1()
                .border_color(theme.surface0)
                .text_sm()
                .child(query_input)
                .child(
                    toggle("term-find-case", case)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_case(cx)))
                        .child("Aa"),
                )
                .child(
                    toggle("term-find-regex", regex)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_regex(cx)))
                        .child(".*"),
                )
                .child(
                    div()
                        .flex_none()
                        .min_w(px(70.))
                        .px_2()
                        .text_xs()
                        .text_color(theme.muted_fg)
                        .child(status),
                )
                .child(
                    button("term-find-prev", "\u{2191}")
                        .on_click(cx.listener(|this, _, _, cx| this.find_step_button(false, cx))),
                )
                .child(
                    button("term-find-next", "\u{2193}")
                        .on_click(cx.listener(|this, _, _, cx| this.find_step_button(true, cx))),
                )
                .child(button("term-find-close", "\u{d7}").on_click(
                    cx.listener(|this, _, window, cx| this.close_find_button(window, cx)),
                ))
                .into_any_element(),
        )
    }
}

fn paint_frame(frame: Frame, theme: &Theme, window: &mut Window, cx: &mut gpui::App) {
    for (bounds, color) in &frame.backgrounds {
        window.paint_quad(fill(*bounds, *color));
    }
    for (bounds, color) in &frame.overlays {
        window.paint_quad(fill(*bounds, *color));
    }
    for segment in frame.segments {
        let shaped = window.text_system().shape_line(
            segment.text,
            frame.font_size,
            &segment.runs,
            Some(segment.advance),
        );
        shaped.paint(segment.origin, frame.line_h, window, cx).ok();
    }
    if let Some(mark) = frame.cursor {
        let b = mark.bounds;
        match mark.shape {
            CursorShape::Beam => {
                window.paint_quad(fill(
                    Bounds::new(b.origin, size(px(2.), b.size.height)),
                    theme.cursor,
                ));
            }
            CursorShape::Underline => {
                let origin = point(b.origin.x, b.origin.y + b.size.height - px(2.));
                window.paint_quad(fill(
                    Bounds::new(origin, size(b.size.width, px(2.))),
                    theme.cursor,
                ));
            }
            CursorShape::Block => window.paint_quad(fill(b, theme.cursor)),
            _ => window.paint_quad(gpui::outline(b, theme.cursor, gpui::BorderStyle::Solid)),
        }
    }
    if let Some((origin, text, color)) = frame.marked {
        let len = text.len();
        let run = TextRun {
            len,
            font: font(window.text_style().font_family.clone()),
            color,
            background_color: None,
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            }),
            strikethrough: None,
        };
        let shaped = window
            .text_system()
            .shape_line(text, frame.font_size, &[run], None);
        window.paint_quad(fill(
            Bounds::new(origin, size(shaped.width, frame.line_h)),
            theme.mantle,
        ));
        shaped.paint(origin, frame.line_h, window, cx).ok();
    }
    let style = if frame.link {
        CursorStyle::PointingHand
    } else if frame.reporting {
        CursorStyle::Arrow
    } else {
        CursorStyle::IBeam
    };
    window.set_cursor_style(style, &frame.hitbox);
}

impl Render for Terminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.hooked {
            self.hooked = true;
            let handle = self.focus_handle.clone();
            let focus_in = cx.on_focus_in(&handle, window, |this, window, cx| {
                this.set_focus_state(true, window.is_window_active(), cx)
            });
            let focus_out = cx.on_focus_out(&handle, window, |this, _, window, cx| {
                this.set_focus_state(false, window.is_window_active(), cx)
            });
            let activation = cx.observe_window_activation(window, |this, window, cx| {
                let focused = this.focus_handle.is_focused(window);
                this.set_focus_state(focused, window.is_window_active(), cx)
            });
            self.subscriptions.extend([focus_in, focus_out, activation]);
            let focused = self.focus_handle.is_focused(window);
            self.set_focus_state(focused, window.is_window_active(), cx);
        }
        self.refresh_metrics(window, cx);

        let theme = cx.global::<Theme>().clone();
        let entity = cx.entity();
        let paint_entity = entity.clone();
        let handle = self.focus_handle.clone();
        let paint_theme = theme.clone();
        let find_bar = self.render_find_bar(&theme, cx);

        let surface = canvas(
            move |bounds, window, cx| {
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                entity.update(cx, |this, cx| {
                    this.resize_to(bounds);
                    let theme = cx.global::<Theme>().clone();
                    this.build_frame(bounds, hitbox, &theme, window)
                })
            },
            move |bounds, frame, window, cx| {
                window.handle_input(
                    &handle,
                    ElementInputHandler::new(bounds, paint_entity.clone()),
                    cx,
                );
                let moves = paint_entity.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, _, _, cx| {
                    if moves.read(cx).dragging() {
                        moves.update(cx, |this, cx| this.on_mouse_move(event, cx));
                    }
                });
                let ups = paint_entity.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, _, _, cx| {
                    if ups.read(cx).dragging() {
                        ups.update(cx, |this, cx| this.on_mouse_up(event, cx));
                    }
                });
                debug_assert!(frame.bounds == bounds);
                paint_frame(frame, &paint_theme, window, cx);
            },
        )
        .absolute()
        .size_full();

        let area = div()
            .key_context("Terminal")
            .track_focus(&self.focus_handle)
            .flex_1()
            .min_h_0()
            .relative()
            .bg(theme.crust)
            .on_key_down(
                cx.listener(|this, event, window, cx| this.key_listener(event, window, cx)),
            )
            .on_scroll_wheel(cx.listener(|this, event, _, cx| this.scroll_listener(event, cx)))
            .on_modifiers_changed(
                cx.listener(|this, event, _, cx| this.modifiers_listener(event, cx)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, window, cx| this.on_mouse_down(event, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event, window, cx| this.on_mouse_down(event, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event, window, cx| this.on_mouse_down(event, window, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event, _, cx| this.on_mouse_up(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, event, _, cx| this.on_mouse_up(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, event, _, cx| this.on_mouse_up(event, cx)),
            )
            .on_mouse_move(cx.listener(|this, event, _, cx| this.on_mouse_move(event, cx)))
            .child(
                div()
                    .absolute()
                    .top(px(4.))
                    .left(px(8.))
                    .right(px(0.))
                    .bottom(px(0.))
                    .child(surface),
            );
        let area = Self::register_actions(area, cx);

        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.crust)
            .text_color(theme.fg)
            .children(find_bar)
            .child(area);
        Self::register_find_actions(root, cx)
    }
}

impl EntityInputHandler for Terminal {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        self.input_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!text.is_empty()).then(|| text.to_string());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (col, row) = self.cursor_cell();
        let origin = point(
            self.bounds.origin.x + self.cell_w * col as f32,
            self.bounds.origin.y + self.line_h * row as f32,
        );
        Some(Bounds::new(
            origin,
            Size {
                width: self.cell_w,
                height: self.line_h,
            },
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: GpuiPoint<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
