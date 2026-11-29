use std::ops::Range;

use gpui::{
    AnyElement, Context, DispatchPhase, ElementInputHandler, HighlightStyle, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Render, ScrollWheelEvent, Styled, StyledText, TouchPhase, Window, canvas, div,
    prelude::*, px, uniform_list,
};
use theme::{Syntax as SyntaxColors, Theme, metrics};

use crate::{
    Editor, Text, brackets,
    intel::{byte_offsets, hint_cols_before, insert_hints, row_overlays},
    language::Slot,
    scroll_lock::Axis,
    wrap::{char_width, display_width},
};

// room for diagnostic and test marks left of the numbers
const MARK_ROOM: f32 = 20.;
// blank space between the gutter and the code
pub(crate) const CODE_PAD: f32 = 14.;

pub(crate) struct HighlightCache {
    version: u64,
    epoch: u64,
    bytes: Range<usize>,
    spans: Vec<(Range<usize>, Slot)>,
}

pub(crate) fn slot_color(colors: &SyntaxColors, slot: Slot) -> Hsla {
    match slot {
        Slot::Keyword => colors.keyword,
        Slot::Function => colors.function,
        Slot::Type => colors.r#type,
        Slot::String => colors.string,
        Slot::Number => colors.number,
        Slot::Comment => colors.comment,
        Slot::Constant => colors.constant,
        Slot::Variable => colors.variable,
        Slot::Property => colors.property,
        Slot::Operator => colors.operator,
        Slot::Punctuation => colors.punctuation,
        Slot::Attribute => colors.attribute,
        Slot::Tag => colors.tag,
        Slot::Parameter => colors.parameter,
        Slot::Macro => colors.r#macro,
    }
}

// the row text with tabs expanded and the highlight runs shifted to match
fn layout_text(
    chars: &[char],
    seg: Range<usize>,
    base_byte: usize,
    spans: &[(Range<usize>, Slot)],
    colors: &SyntaxColors,
) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let mut out = String::with_capacity(seg.len());
    let mut runs = Vec::new();
    let mut abs = base_byte
        + chars[..seg.start]
            .iter()
            .map(|c| c.len_utf8())
            .sum::<usize>();
    let mut si = spans.partition_point(|(r, _)| r.end <= abs);
    let mut open: Option<(usize, Slot)> = None;
    let style = |slot| HighlightStyle {
        color: Some(slot_color(colors, slot)),
        font_style: (slot == Slot::Comment && colors.italic_comments)
            .then_some(gpui::FontStyle::Italic),
        ..Default::default()
    };
    for &c in &chars[seg] {
        if let Some((start, slot)) = open
            && si < spans.len()
            && abs >= spans[si].0.end
        {
            runs.push((start..out.len(), style(slot)));
            open = None;
            si += 1;
        }
        while si < spans.len() && spans[si].0.end <= abs {
            si += 1;
        }
        if open.is_none() && si < spans.len() && spans[si].0.start <= abs {
            open = Some((out.len(), spans[si].1));
        }
        if c == '\t' {
            out.push_str("    ");
        } else {
            out.push(c);
        }
        abs += c.len_utf8();
    }
    if let Some((start, slot)) = open {
        runs.push((start..out.len(), style(slot)));
    }
    (out, runs)
}

// characters of a line that fall inside the horizontal viewport
fn visible_window(chars: &[char], first_col: usize, cols: usize) -> (Range<usize>, usize) {
    let mut width = 0;
    let mut start = chars.len();
    for (i, &c) in chars.iter().enumerate() {
        let w = char_width(c);
        if width + w > first_col {
            start = i;
            break;
        }
        width += w;
    }
    let origin = width;
    let mut end = start;
    let mut covered = 0;
    while end < chars.len() && covered < cols {
        covered += char_width(chars[end]);
        end += 1;
    }
    (start..end, origin)
}

// a caret box at `y` below the top of the row
fn caret_rect(x: Pixels, y: Pixels, width: Pixels, height: Pixels, color: Hsla) -> AnyElement {
    div()
        .absolute()
        .top(y)
        .left(x)
        .w(width)
        .h(height)
        .bg(color)
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaretShape {
    Beam,
    Block,
    Underline,
}

fn rect(x: Pixels, width: Pixels, height: Pixels, color: Hsla) -> AnyElement {
    div()
        .absolute()
        .top_0()
        .left(x)
        .w(width)
        .h(height)
        .rounded(px(2.))
        .bg(color)
        .into_any_element()
}

impl Editor {
    // horizontal gestures scroll scroll_x and stop the list from also moving vertically
    fn scroll_wheel(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.wrap.cols().is_some() {
            return;
        }
        let mut delta = event.delta.pixel_delta(self.line_height);
        if event.modifiers.shift && delta.x == px(0.) {
            delta = gpui::point(delta.y, px(0.));
        }
        let axis = self.scroll_lock.event(
            matches!(event.touch_phase, TouchPhase::Started),
            matches!(event.touch_phase, TouchPhase::Ended),
            delta.x.into(),
            delta.y.into(),
        );
        if axis != Axis::Horizontal {
            return;
        }
        let width = self.bounds.get().size.width - self.gutter_w;
        let max = (self.max_line_w - width + self.char_w * 4.).max(px(0.));
        self.scroll_x = (self.scroll_x - delta.x).clamp(px(0.), max);
        cx.stop_propagation();
        cx.notify();
    }

    fn do_reveal(&mut self, text: &Text) {
        let head = self.selections.primary().head;
        let (row, x) = self.wrap.offset_to_row(text, head);
        let lh = self.line_height;
        let height = self.visible_height();
        let center = std::mem::take(&mut self.center_reveal);
        if height > px(0.) {
            let handle = self.scroll.0.borrow().base_handle.clone();
            let mut offset = handle.offset();
            let margin = if height > lh * 6. { lh * 2. } else { px(0.) };
            let top = lh * row as f32;
            let bottom = top + lh;
            if center {
                offset.y = -(top - (height - lh) / 2.).max(px(0.));
            } else if top - margin < -offset.y {
                offset.y = -(top - margin).max(px(0.));
            } else if bottom + margin > -offset.y + height {
                offset.y = -(bottom + margin - height);
            }
            handle.set_offset(offset);
        } else {
            let strategy = if center {
                gpui::ScrollStrategy::Center
            } else {
                gpui::ScrollStrategy::Top
            };
            self.scroll.scroll_to_item(row, strategy);
        }
        let width = self.bounds.get().size.width;
        if self.wrap.cols().is_none() && width > px(0.) {
            let avail = (width - self.gutter_w - px(16.)).max(self.char_w * 4.);
            let caret = self.char_w * x as f32;
            if caret < self.scroll_x {
                self.scroll_x = (caret - self.char_w * 4.).max(px(0.));
            } else if caret + self.char_w > self.scroll_x + avail {
                self.scroll_x = caret + self.char_w * 2. - avail;
            }
        }
    }

    fn highlights(
        &mut self,
        bytes: Range<usize>,
        text: &Text,
        cx: &Context<Self>,
    ) -> Vec<(Range<usize>, Slot)> {
        let buffer = self.buffer.read(cx);
        let version = buffer.version();
        if let Some(cache) = &self.highlight_cache
            && cache.version == version
            && cache.epoch == self.syntax_epoch
            && cache.bytes == bytes
        {
            return cache.spans.clone();
        }
        let spans = buffer.syntax().highlights(text, bytes.clone());
        self.highlight_cache = Some(HighlightCache {
            version,
            epoch: self.syntax_epoch,
            bytes,
            spans: spans.clone(),
        });
        spans
    }

    // bracket next to the primary cursor and its partner
    fn bracket_pair(&mut self, text: &Text, cx: &Context<Self>) -> Option<(usize, usize)> {
        let buffer = self.buffer.read(cx);
        let version = buffer.version();
        let head = self.selections.primary().head;
        if let Some((v, h, pair)) = self.bracket_cache
            && v == version
            && h == head
        {
            return pair;
        }
        let syntax = buffer.syntax();
        let pair = brackets::matching_bracket(text, head, &|p| syntax.is_literal_at(text, p));
        self.bracket_cache = Some((version, head, pair));
        pair
    }

    fn render_rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.global::<Theme>().clone();
        let text = self.text(cx);
        let char_w = self.char_w;
        let lh = self.line_height;
        let wrapped = self.wrap.cols().is_some();
        let area_w = (self.bounds.get().size.width - self.gutter_w).max(px(0.));
        let view_cols = (area_w / char_w) as usize + 2;
        let first_col = (self.scroll_x / char_w) as usize;

        let (first_line, _) = self.wrap.row_to_line(range.start);
        let (last_line, _) = self
            .wrap
            .row_to_line(range.end.saturating_sub(1).max(range.start));
        let first_byte = text.char_to_byte(text.line_start(first_line));
        let last_byte = text.char_to_byte(text.line_end(last_line));
        let spans = self.highlights(first_byte..last_byte, &text, cx);
        let bracket = self.bracket_pair(&text, cx);
        let focused = self.focused && self.blink_visible;
        let conflicts = self.conflict_blocks(cx);
        let inlay_on = self.inlay_active(cx) && !wrapped;
        if inlay_on {
            self.ensure_inlay(first_line..last_line + 1, cx);
        }
        let diags = self.lsp_diags_in(text.line_start(first_line)..text.line_end(last_line), cx);
        let link = self.lsp.link.clone();
        let tests = self.test_cases(cx);
        let vim_view = self.vim_view();
        let vim_carets = self.vim_carets();
        let vim_labels = self.vim_labels().to_vec();
        let shape = match vim_view {
            None | Some(vim::View::Insert) => CaretShape::Beam,
            Some(vim::View::Replace | vim::View::OperatorPending) => CaretShape::Underline,
            Some(_) => CaretShape::Block,
        };
        let vim_hits: Vec<Range<usize>> = self
            .vim_matches
            .as_ref()
            .map(|c| {
                let visible = text.line_start(first_line)..text.line_end(last_line);
                c.matches
                    .indices_in(visible)
                    .map(|i| c.matches.ranges[i].clone())
                    .collect()
            })
            .unwrap_or_default();
        let hint_style = HighlightStyle {
            color: Some(theme.inlay_hint_fg),
            background_color: Some(theme.inlay_hint_bg),
            ..Default::default()
        };

        // the visible gutter, the code padding comes after it
        let gutter = if self.mini.is_some() {
            px(0.)
        } else {
            self.gutter_w - px(CODE_PAD)
        };
        let cards = self.test_cards(&text, cx);
        let mut rows = Vec::with_capacity(range.len());
        for row in range {
            if let Some((line, inside)) = self.wrap.block_at(row) {
                if let Some((_, diag)) = cards.iter().find(|(l, _)| *l == line) {
                    rows.push(self.render_card_row(diag, inside, &theme, gutter));
                } else {
                    rows.push(div().h(lh).w_full().into_any_element());
                }
                continue;
            }
            let (line, sub) = self.wrap.row_to_line(row);
            let chars: Vec<char> = text.line_chars(line).collect();
            let line_start = text.line_start(line);
            let line_end = line_start + chars.len();
            let line_width = display_width(chars.iter().copied());
            let row_hints = if inlay_on {
                self.lsp.inlay.line_hints(line_start, line_end)
            } else {
                Vec::new()
            };
            if !wrapped {
                let hint_cols = hint_cols_before(&row_hints, usize::MAX);
                self.max_line_w = self
                    .max_line_w
                    .max(char_w * (line_width + hint_cols) as f32);
            }
            let (seg, origin_cols) = if wrapped {
                (self.wrap.segment(&chars, sub), 0)
            } else {
                visible_window(&chars, first_col, view_cols)
            };
            let x_origin = if wrapped {
                px(0.)
            } else {
                char_w * origin_cols as f32 - self.scroll_x
            };
            let x_of = |col: usize| -> Pixels {
                let col = col.clamp(seg.start, seg.end);
                let cols = display_width(chars[seg.start..col].iter().copied())
                    + hint_cols_before(&row_hints, col);
                x_origin + char_w * cols as f32
            };
            let abs_start = line_start + seg.start;
            let abs_end = line_start + seg.end;
            let last_row_of_line = seg.end == chars.len();

            let mut layers: Vec<AnyElement> = Vec::new();

            // merge conflicts: ours and theirs backgrounds plus accept buttons on the opening line
            if let Some(block) = conflicts.iter().find(|c| c.start <= line && line <= c.end) {
                let bg = if line < block.mid {
                    theme.conflict_ours_bg
                } else {
                    theme.conflict_theirs_bg
                };
                let marker = line == block.start || line == block.mid || line == block.end;
                layers.push(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(lh)
                        .bg(if marker {
                            Hsla {
                                a: (bg.a * 2.).min(1.),
                                ..bg
                            }
                        } else {
                            bg
                        })
                        .into_any_element(),
                );
                if line == block.start && sub == 0 {
                    layers.push(self.conflict_actions(block.start, &theme, cx));
                }
            }

            // find matches
            if let Some(find) = &self.find {
                for ix in find.matches.indices_in(abs_start..abs_end) {
                    let m = &find.matches.ranges[ix];
                    let (a, b) = (m.start.max(abs_start), m.end.min(abs_end));
                    let color = if find.current == Some(ix) {
                        theme.find_match_active
                    } else {
                        theme.find_match
                    };
                    layers.push(rect(
                        x_of(a - line_start),
                        x_of(b - line_start) - x_of(a - line_start),
                        lh,
                        color,
                    ));
                }
            }

            // matches of the last vim search
            for m in &vim_hits {
                let (a, b) = (m.start.max(abs_start), m.end.min(abs_end));
                if a < b {
                    layers.push(rect(
                        x_of(a - line_start),
                        x_of(b - line_start) - x_of(a - line_start),
                        lh,
                        theme.find_match,
                    ));
                }
            }

            // selections
            let items = self.selections.items();
            let from = items.partition_point(|s| s.end() < abs_start);
            for s in &items[from..] {
                if s.start() > abs_end.max(line_end) {
                    break;
                }
                let (a, b) = (s.start().max(abs_start), s.end().min(abs_end));
                let newline = last_row_of_line && s.start() <= line_end && s.end() > line_end;
                if a < b || newline {
                    let (ax, bx) = (x_of(a.min(b) - line_start), x_of(b.max(a) - line_start));
                    let extra = if newline { char_w } else { px(0.) };
                    layers.push(rect(ax, bx - ax + extra, lh, theme.selection));
                }
            }

            // matching brackets
            if let Some((p, q)) = bracket {
                for at in [p, q] {
                    if at >= abs_start && at < abs_end {
                        let x = x_of(at - line_start);
                        layers.push(rect(x, char_w, lh, theme.bracket_match));
                    }
                }
            }

            // text
            let line_byte = text.char_to_byte(line_start);
            let (mut content, mut runs) =
                layout_text(&chars, seg.clone(), line_byte, &spans, &theme.syntax);
            let offsets = byte_offsets(&chars[seg.clone()]);
            let overlays = row_overlays(&diags, link.as_ref(), line_start, &seg, &offsets, &theme);
            if !overlays.is_empty() {
                runs = gpui::combine_highlights(runs, overlays).collect();
            }
            if !row_hints.is_empty() {
                insert_hints(
                    &mut content,
                    &mut runs,
                    &row_hints,
                    &offsets,
                    seg.start,
                    hint_style,
                );
            }
            layers.push(
                div()
                    .absolute()
                    .top_0()
                    .left(x_origin)
                    .whitespace_nowrap()
                    .child(StyledText::new(content).with_highlights(runs))
                    .into_any_element(),
            );

            // carets
            let mut current_line = false;
            let heads: Vec<(usize, bool)> = match &vim_carets {
                Some(carets) => carets.iter().map(|c| (*c, false)).collect(),
                None => self
                    .selections
                    .items()
                    .iter()
                    .map(|s| (s.head, s.is_empty()))
                    .collect(),
            };
            for (head, empty) in heads {
                if head < line_start || head > line_end {
                    continue;
                }
                if empty {
                    current_line = true;
                }
                let col = head - line_start;
                let in_row = col >= seg.start && (col < seg.end || last_row_of_line);
                if focused && in_row {
                    let x = x_of(col);
                    let cell = chars
                        .get(col)
                        .map_or(char_w, |c| char_w * char_width(*c) as f32);
                    layers.push(match shape {
                        CaretShape::Beam => rect(x, px(2.), lh, theme.cursor),
                        CaretShape::Block => caret_rect(
                            x,
                            px(0.),
                            cell,
                            lh,
                            Hsla {
                                a: 0.55,
                                ..theme.cursor
                            },
                        ),
                        CaretShape::Underline => {
                            caret_rect(x, lh - px(3.), cell, px(2.), theme.cursor)
                        }
                    });
                }
            }

            // vim jump labels sit on the first char of their match
            for (offset, label) in &vim_labels {
                if *offset >= abs_start && *offset < abs_end {
                    let x = x_of(*offset - line_start);
                    layers.push(
                        div()
                            .absolute()
                            .top_0()
                            .left(x)
                            .h(lh)
                            .w(char_w * label.chars().count().max(2) as f32)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(2.))
                            .bg(theme.vim_label_bg)
                            .text_color(theme.vim_label_fg)
                            .child(label.clone())
                            .into_any_element(),
                    );
                }
            }

            let mini = self.mini.is_some();
            let error_line = diags.iter().any(|d| {
                d.severity == crate::intel::Severity::Error
                    && d.range.start <= line_end
                    && d.range.end.max(d.range.start + 1) > line_start
            });
            let number = (sub == 0 && !mini).then(|| (line + 1).to_string());
            let marker = if sub == 0 && !mini {
                self.gutter_marker(line, &theme, cx)
            } else {
                None
            };
            let lsp_mark = if sub == 0 && !mini {
                self.lsp_gutter(line, &text, &diags, &theme, cx)
            } else {
                None
            };
            let test_mark = if sub == 0 && !mini {
                self.test_gutter(line, &tests, &theme, cx)
            } else {
                None
            };
            rows.push(
                div()
                    .h(lh)
                    .w_full()
                    .flex()
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .w(gutter)
                            .pr(px(10.))
                            .text_right()
                            .text_color(if current_line {
                                theme.fg
                            } else {
                                theme.faint_fg
                            })
                            .children(number)
                            .children(marker)
                            .children(lsp_mark)
                            .children(test_mark),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .when(current_line && !mini, |d| {
                                d.bg(theme::with_alpha(theme.surface0, 0.53))
                            })
                            .when(error_line, |d| {
                                d.bg(theme::with_alpha(theme.diag_error, 0.15))
                            })
                            .child(div().flex_none().w(self.gutter_w - gutter))
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .overflow_hidden()
                                    .children(layers),
                            ),
                    )
                    .into_any_element(),
            );
        }
        rows
    }
}

impl Render for Editor {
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

        let theme = cx.global::<Theme>().clone();
        let font_id = window
            .text_system()
            .resolve_font(&theme::fonts::with_symbols(self.font_family.clone()));
        self.char_w = window
            .text_system()
            .ch_advance(font_id, self.font_size)
            .unwrap_or(px(8.));
        self.line_height = (self.font_size * 1.5).round();
        let text = self.text(cx);
        let digits = text.line_count().to_string().len().max(2);
        self.gutter_w = if self.mini.is_some() {
            px(4.)
        } else {
            // numbers, 10 right padding and room for marks, then the padding before the code
            (self.char_w * digits as f32 + px(10. + MARK_ROOM)).max(px(metrics::GUTTER_W))
                + px(CODE_PAD)
        };

        let cols = if self.soft_wrap {
            self.text_cols()
        } else {
            None
        };
        self.wrap.set_cols(cols, &text);
        let card_lines: Vec<(usize, u32)> = self
            .test_cards(&text, cx)
            .iter()
            .map(|(line, _)| (*line, crate::diag_row::CARD_ROWS))
            .collect();
        self.wrap.set_blocks(card_lines, &text);
        if cols.is_none() {
            let width = self.bounds.get().size.width;
            let max = (self.max_line_w - (width - self.gutter_w - px(16.))).max(px(0.));
            self.scroll_x = self.scroll_x.clamp(px(0.), max + self.char_w * 4.);
        } else {
            self.scroll_x = px(0.);
        }
        if self.take_reveal() {
            self.do_reveal(&text);
        }
        self.refresh_find(cx);
        self.refresh_vim_search(cx);

        let rows = self.wrap.row_count(&text);
        let entity = cx.entity();
        let bounds_cell = self.bounds.clone();
        let focus_handle = self.focus_handle.clone();
        let wrap_on = self.soft_wrap;
        let laid_out_width = self.bounds.get().size.width;
        let line_height = self.line_height;
        let list = cx.processor(|this: &mut Self, range, _, cx| this.render_rows(range, cx));
        let vim_cmdline = self.render_vim_cmdline(&theme);
        let find_bar = self.render_find_bar(&theme, cx);
        let popover = self.render_popover(&theme, cx);
        let completion = self.render_completion(&theme, cx);
        let hover = self.render_hover(&theme, cx);
        let signature = self.render_signature(&theme, cx);
        let rename = self.render_rename(&theme, cx);
        let body_context = gpui::KeyContext::parse(&self.key_context_text()).unwrap_or_default();
        let placeholder = self.mini.clone().filter(|_| text.is_empty()).map(|hint| {
            div()
                .absolute()
                .top_0()
                .left(self.gutter_w)
                .text_color(theme.muted_fg)
                .child(hint)
        });

        let is_mini = self.mini.is_some();
        let problems_bar = (!is_mini).then(|| self.render_problems_bar(&theme, cx));
        let body = div()
            .key_context(body_context)
            .track_focus(&self.focus_handle)
            .flex_1()
            .min_h_0()
            .relative()
            .font(theme::fonts::with_symbols(self.font_family.clone()))
            .text_size(self.font_size)
            .line_height(line_height)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, window, cx| {
                    this.close_popover(cx);
                    this.close_hover(cx);
                    this.mouse_down(event, window, cx)
                }),
            )
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.mouse_hover(event, cx)),
            )
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |bounds, _, window, cx| {
                        bounds_cell.set(bounds);
                        window.handle_input(
                            &focus_handle,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                        let moves = entity.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, _, _, cx| {
                            if moves.read(cx).drag.is_some() {
                                moves.update(cx, |this, cx| this.mouse_moved(event, cx));
                            }
                        });
                        let wheel = entity.clone();
                        window.on_mouse_event(
                            move |event: &ScrollWheelEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture
                                    && bounds.contains(&event.position)
                                {
                                    wheel.update(cx, |this, cx| {
                                        this.scroll_wheel(event, window, cx)
                                    });
                                }
                            },
                        );
                        let ups = entity.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                            if ups.read(cx).drag.is_some() {
                                ups.update(cx, |this, _| this.mouse_up());
                            }
                        });
                        // soft wrap depends on the width: lay out again when it changed
                        if wrap_on && bounds.size.width != laid_out_width {
                            entity.update(cx, |_, cx| cx.notify());
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .when(!is_mini, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(self.gutter_w - px(CODE_PAD))
                        .bg(theme.crust),
                )
            })
            .child(
                uniform_list("lines", rows, list)
                    .size_full()
                    .track_scroll(self.scroll.clone()),
            )
            .children(placeholder)
            .children(popover)
            .children(completion)
            .children(hover)
            .children(signature)
            .children(rename)
            .children(vim_cmdline);
        let body = Self::register_actions(body, cx);
        let body = Self::register_lsp_actions(body, cx);

        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(if is_mini { theme.crust } else { theme.mantle })
            .text_color(theme.fg)
            .children(find_bar)
            .child(body)
            .children(problems_bar);
        let root = root.on_action(cx.listener(|this, _: &crate::actions::Save, _, cx| {
            if this.mini.is_none() {
                this.save_task(cx).detach();
            }
        }));
        Self::register_find_actions(root, cx)
    }
}
