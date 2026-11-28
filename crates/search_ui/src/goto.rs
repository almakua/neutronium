use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render,
    Subscription, Window,
};
use search::parse_goto;

use crate::modal::{Modal, ModalEvent, ModalRow};

pub enum GotoEvent {
    // 1 based
    Go { line: usize, col: usize },
    Dismiss,
}

impl EventEmitter<GotoEvent> for GoToLine {}

pub struct GoToLine {
    modal: Entity<Modal>,
    lines: usize,
    target: Option<(usize, usize)>,
    _subscription: Subscription,
}

// the line clamped into the file, a column of 0 means the start
pub fn resolve(input: &str, lines: usize) -> Option<(usize, usize)> {
    let (line, col) = parse_goto(input)?;
    Some((line.clamp(1, lines.max(1)), col.unwrap_or(1).max(1)))
}

impl GoToLine {
    pub fn new(lines: usize, current: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let modal = cx.new(|cx| Modal::new("Line or line:column", window, cx));
        let subscription = cx.subscribe(&modal, Self::on_modal);
        let this = Self {
            modal,
            lines,
            target: None,
            _subscription: subscription,
        };
        this.modal.update(cx, |m, cx| {
            m.set_empty_text(
                &format!("Current line {current}, type a line between 1 and {lines}"),
                cx,
            )
        });
        this
    }

    fn on_modal(&mut self, _: Entity<Modal>, event: &ModalEvent, cx: &mut Context<Self>) {
        match event {
            ModalEvent::Changed(text) => {
                self.target = resolve(text, self.lines);
                let rows = self
                    .target
                    .map(|(line, col)| {
                        let label = if col > 1 {
                            format!("Go to line {line}, column {col}")
                        } else {
                            format!("Go to line {line}")
                        };
                        vec![ModalRow {
                            label: label.into(),
                            ..Default::default()
                        }]
                    })
                    .unwrap_or_default();
                self.modal.update(cx, |m, cx| m.set_rows(rows, cx));
            }
            ModalEvent::Accept { .. } => {
                if let Some((line, col)) = self.target {
                    cx.emit(GotoEvent::Go { line, col });
                }
            }
            ModalEvent::Chip | ModalEvent::Selected(_) => {}
            ModalEvent::Dismiss => cx.emit(GotoEvent::Dismiss),
        }
    }
}

impl Focusable for GoToLine {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.modal.read(cx).focus_handle(cx)
    }
}

impl Render for GoToLine {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.modal.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_clamped_to_the_file() {
        assert_eq!(resolve("5", 100), Some((5, 1)));
        assert_eq!(resolve("500", 100), Some((100, 1)));
        assert_eq!(resolve("0", 100), Some((1, 1)));
        assert_eq!(resolve("12:7", 100), Some((12, 7)));
        assert_eq!(resolve("abc", 100), None);
        assert_eq!(resolve("3", 0), Some((1, 1)));
    }
}
