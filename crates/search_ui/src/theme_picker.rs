use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render,
    Subscription, Window,
};
use search::rank_strings;
use theme::Theme;

use crate::modal::{Modal, ModalEvent, ModalRow};

pub enum ThemePickerEvent {
    // the selection moved, the owner shows the theme without saving it
    Preview(String),
    Accept(String),
    Dismiss,
}

impl EventEmitter<ThemePickerEvent> for ThemePicker {}

// the list of themes, with a live preview while the selection moves
pub struct ThemePicker {
    modal: Entity<Modal>,
    names: Vec<String>,
    labels: Vec<String>,
    // indices into names in the order shown
    shown: Vec<usize>,
    current: String,
    _subscription: Subscription,
}

impl ThemePicker {
    pub fn new(current: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let modal = cx.new(|cx| Modal::new("Select a color theme", window, cx));
        let subscription = cx.subscribe(&modal, Self::on_modal);
        let names = Theme::names();
        let labels = names.iter().map(|n| Theme::label(n)).collect();
        let mut this = Self {
            modal,
            names,
            labels,
            shown: Vec::new(),
            current: current.to_string(),
            _subscription: subscription,
        };
        this.refresh(false, cx);
        let at = this
            .shown
            .iter()
            .position(|ix| this.names[*ix] == this.current)
            .unwrap_or(0);
        this.modal.update(cx, |m, cx| m.set_selected(at, cx));
        this
    }

    fn on_modal(&mut self, _: Entity<Modal>, event: &ModalEvent, cx: &mut Context<Self>) {
        match event {
            ModalEvent::Changed(_) => self.refresh(true, cx),
            ModalEvent::Selected(index) => self.preview(*index, cx),
            ModalEvent::Accept { index, .. } => {
                if let Some(name) = self.name_at(*index) {
                    cx.emit(ThemePickerEvent::Accept(name));
                }
            }
            ModalEvent::Chip => {}
            ModalEvent::Dismiss => cx.emit(ThemePickerEvent::Dismiss),
        }
    }

    fn name_at(&self, index: usize) -> Option<String> {
        self.shown.get(index).map(|ix| self.names[*ix].clone())
    }

    fn preview(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(name) = self.name_at(index) {
            cx.emit(ThemePickerEvent::Preview(name));
        }
    }

    // `preview_top` shows the first match, as typing resets the selection to it
    fn refresh(&mut self, preview_top: bool, cx: &mut Context<Self>) {
        let query = self.modal.read(cx).query(cx);
        let ranked = rank_strings(&self.labels, &query, &|_| 0, 100);
        let order: Vec<(usize, Vec<u32>)> = if query.trim().is_empty() {
            (0..self.names.len()).map(|i| (i, Vec::new())).collect()
        } else {
            ranked.into_iter().map(|r| (r.index, r.hits)).collect()
        };
        self.shown = order.iter().map(|(ix, _)| *ix).collect();
        let rows = order
            .iter()
            .map(|(ix, hits)| ModalRow {
                label: self.labels[*ix].clone().into(),
                label_hits: hits.iter().map(|h| *h as usize).collect(),
                hint: (self.names[*ix] == self.current).then(|| "current".into()),
                ..Default::default()
            })
            .collect();
        self.modal.update(cx, |m, cx| m.set_rows(rows, cx));
        if preview_top {
            self.preview(0, cx);
        }
    }

    #[cfg(test)]
    fn shown_names(&self) -> Vec<String> {
        self.shown
            .iter()
            .map(|ix| self.names[*ix].clone())
            .collect()
    }
}

impl Focusable for ThemePicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.modal.read(cx).focus_handle(cx)
    }
}

impl Render for ThemePicker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.modal.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{init, settle};
    use gpui::TestAppContext;
    use std::{cell::RefCell, rc::Rc};

    #[gpui::test]
    async fn selection_previews_and_filter_narrows(cx: &mut TestAppContext) {
        init(cx);
        let (picker, vcx) =
            cx.add_window_view(|window, cx| ThemePicker::new("catppuccin-latte", window, cx));
        settle(vcx);
        let events = Rc::new(RefCell::new(Vec::new()));
        let log = events.clone();
        vcx.update(|_, cx| {
            cx.subscribe(&picker, move |_, event: &ThemePickerEvent, _| {
                log.borrow_mut().push(match event {
                    ThemePickerEvent::Preview(n) => format!("preview {n}"),
                    ThemePickerEvent::Accept(n) => format!("accept {n}"),
                    ThemePickerEvent::Dismiss => "dismiss".into(),
                })
            })
            .detach();
        });
        // opens on the current theme, moving down previews the next one
        assert_eq!(
            picker.read_with(vcx, |p, cx| p.modal.read(cx).selected()),
            3
        );
        picker.update(vcx, |p, cx| {
            p.modal.update(cx, |m, cx| m.step(true, cx));
        });
        assert_eq!(events.borrow().last().unwrap(), "preview dark");
        // typing narrows the list and previews the best match
        picker.update(vcx, |p, cx| {
            p.modal.update(cx, |m, cx| m.set_query("macch", cx))
        });
        settle(vcx);
        assert_eq!(
            picker.read_with(vcx, |p, _| p.shown_names()),
            ["catppuccin-macchiato"]
        );
        assert_eq!(
            events.borrow().last().unwrap(),
            "preview catppuccin-macchiato"
        );
        picker.update(vcx, |p, cx| {
            p.on_modal(
                p.modal.clone(),
                &ModalEvent::Accept {
                    index: 0,
                    secondary: false,
                },
                cx,
            )
        });
        assert_eq!(
            events.borrow().last().unwrap(),
            "accept catppuccin-macchiato"
        );
    }
}
