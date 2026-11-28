use std::{ops::Range, time::Duration};

use gpui::{Context, MouseDownEvent, MouseMoveEvent, Pixels, Point, Window, point, px};

use crate::{
    Text, motion,
    selection::{Selection, SelectionSet},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DragMode {
    Char,
    Word,
    Line,
}

// the range the drag started on, extended by whole units for word and line drags
pub(crate) struct Drag {
    mode: DragMode,
    anchor: Range<usize>,
}

const AUTOSCROLL_TICK: Duration = Duration::from_millis(16);

impl super::Editor {
    // char offset under a window position
    pub(crate) fn offset_at(&self, position: Point<Pixels>, text: &Text) -> usize {
        let bounds = self.bounds.get();
        let scroll_y = self.scroll.0.borrow().base_handle.offset().y;
        let y = position.y - bounds.origin.y - scroll_y;
        let rows = self.wrap.row_count(text);
        let row = if y < px(0.) {
            0
        } else {
            ((y / self.line_height) as usize).min(rows.saturating_sub(1))
        };
        let x = position.x - bounds.origin.x - self.gutter_w + self.scroll_x;
        let col = (x / self.char_w).round().max(0.) as usize;
        self.wrap.row_to_offset(text, row, col)
    }

    pub(crate) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        let text = self.text(cx);
        let offset = self.offset_at(event.position, &text);
        // cmd+click on a symbol goes to its definition when a server knows the file
        if event.modifiers.platform
            && event.click_count == 1
            && !event.modifiers.shift
            && self.mini.is_none()
            && self.lsp_handle(cx).is_some()
            && motion::word_at(&text, offset).is_some()
        {
            self.goto_at(crate::intel::NavKind::Definition, offset, cx);
            return;
        }
        let add = event.modifiers.platform || event.modifiers.alt;
        let primary = self.selections.primary();
        let (selection, mode, anchor) = match event.click_count {
            1 if event.modifiers.shift => (
                Selection::new(primary.anchor, offset),
                DragMode::Char,
                primary.anchor..primary.anchor,
            ),
            1 => (Selection::cursor(offset), DragMode::Char, offset..offset),
            2 => {
                let range = motion::word_range_at(&text, offset);
                (
                    Selection::new(range.start, range.end),
                    DragMode::Word,
                    range,
                )
            }
            _ => {
                let range = motion::line_range_at(&text, offset);
                (
                    Selection::new(range.start, range.end),
                    DragMode::Line,
                    range,
                )
            }
        };
        let set = if add {
            let mut set = self.selections.clone();
            set.add(selection);
            set
        } else if event.modifiers.shift && event.click_count == 1 {
            self.selections
                .map(|s| if *s == primary { selection } else { *s })
        } else {
            SelectionSet::single(selection)
        };
        self.drag = Some(Drag { mode, anchor });
        self.mouse = event.position;
        self.set_selections(set, cx);
        self.start_autoscroll(cx);
    }

    pub(crate) fn mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.drag.is_none() {
            return;
        }
        if event.pressed_button != Some(gpui::MouseButton::Left) {
            self.drag = None;
            return;
        }
        self.mouse = event.position;
        self.drag_to(cx);
    }

    pub(crate) fn mouse_up(&mut self) {
        self.drag = None;
        self.autoscroll = None;
    }

    fn drag_to(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        let text = self.text(cx);
        let target = self.offset_at(self.mouse, &text);
        let anchor = &drag.anchor;
        let selection = match drag.mode {
            DragMode::Char => Selection::new(anchor.start, target),
            DragMode::Word | DragMode::Line => {
                let unit = if drag.mode == DragMode::Word {
                    motion::word_range_at(&text, target)
                } else {
                    motion::line_range_at(&text, target)
                };
                if unit.start < anchor.start {
                    Selection::new(anchor.end, unit.start)
                } else {
                    Selection::new(anchor.start, unit.end.max(anchor.end))
                }
            }
        };
        let primary = self.selections.primary_index();
        let mut items = self.selections.items().to_vec();
        items[primary] = selection;
        self.set_selections(SelectionSet::from_vec(items, primary), cx);
    }

    // keeps scrolling while the pointer rests outside the view during a drag
    fn start_autoscroll(&mut self, cx: &mut Context<Self>) {
        self.autoscroll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTOSCROLL_TICK).await;
                match this.update(cx, |this, cx| this.autoscroll_tick(cx)) {
                    Ok(true) => {}
                    _ => return,
                }
            }
        }));
    }

    fn autoscroll_tick(&mut self, cx: &mut Context<Self>) -> bool {
        if self.drag.is_none() {
            return false;
        }
        let bounds = self.bounds.get();
        let speed = |distance: Pixels| (distance * 0.4).clamp(px(2.), px(60.));
        let mut moved = false;

        let handle = self.scroll.0.borrow().base_handle.clone();
        let mut offset = handle.offset();
        let max_y = handle.max_offset().height;
        let before = offset.y;
        if self.mouse.y < bounds.top() {
            offset.y = (offset.y + speed(bounds.top() - self.mouse.y)).min(px(0.));
        } else if self.mouse.y > bounds.bottom() {
            offset.y = (offset.y - speed(self.mouse.y - bounds.bottom())).max(-max_y);
        }
        if offset.y != before {
            handle.set_offset(point(offset.x, offset.y));
            moved = true;
        }

        if self.wrap.cols().is_none() {
            let left = bounds.left() + self.gutter_w;
            let max_x = (self.max_line_w - (bounds.size.width - self.gutter_w)).max(px(0.));
            let before = self.scroll_x;
            if self.mouse.x < left {
                self.scroll_x = (self.scroll_x - speed(left - self.mouse.x)).max(px(0.));
            } else if self.mouse.x > bounds.right() {
                self.scroll_x = (self.scroll_x + speed(self.mouse.x - bounds.right())).min(max_x);
            }
            moved |= self.scroll_x != before;
        }
        if moved {
            self.drag_to(cx);
        }
        true
    }
}
