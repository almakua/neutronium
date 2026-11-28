use std::{rc::Rc, time::Duration};

use editor::{PickerItem, PickerSource, PickerSpec};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render,
    Subscription, Task, Window,
};
use search::rank_strings;

use crate::modal::{Modal, ModalEvent, ModalRow};

pub enum ListPickerEvent {
    // the action of the chosen row, run once the picker is gone
    Accept(Rc<dyn Fn(&mut App)>),
    Dismiss,
}

impl EventEmitter<ListPickerEvent> for ListPicker {}

type Fetch = Rc<dyn Fn(String, &mut App) -> Task<Vec<PickerItem>>>;

// a modal with rows supplied by language servers: a fixed list filtered locally, or rows
// fetched again for every query
pub struct ListPicker {
    modal: Entity<Modal>,
    items: Vec<PickerItem>,
    // what the fuzzy match runs on: label and detail
    haystack: Vec<String>,
    // indices into items in the order shown
    shown: Vec<usize>,
    fetch: Option<Fetch>,
    task: Option<Task<()>>,
    _subscription: Subscription,
}

impl ListPicker {
    pub fn new(spec: PickerSpec, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let modal = cx.new(|cx| Modal::new(&spec.placeholder, window, cx));
        let subscription = cx.subscribe(&modal, Self::on_modal);
        let (items, fetch) = match spec.source {
            PickerSource::Static(items) => (items, None),
            PickerSource::Dynamic(fetch) => (Vec::new(), Some(fetch)),
        };
        let mut this = Self {
            modal,
            items: Vec::new(),
            haystack: Vec::new(),
            shown: Vec::new(),
            fetch,
            task: None,
            _subscription: subscription,
        };
        this.set_items(items, cx);
        if this.fetch.is_some() {
            this.modal.update(cx, |m, cx| {
                m.set_empty_text("Type to search", cx);
            });
            this.refetch(String::new(), cx);
        }
        this
    }

    fn set_items(&mut self, items: Vec<PickerItem>, cx: &mut Context<Self>) {
        self.haystack = items
            .iter()
            .map(|i| match &i.detail {
                Some(d) => format!("{} {d}", i.label),
                None => i.label.clone(),
            })
            .collect();
        self.items = items;
        self.refresh(cx);
    }

    fn on_modal(&mut self, _: Entity<Modal>, event: &ModalEvent, cx: &mut Context<Self>) {
        match event {
            ModalEvent::Changed(query) => {
                if self.fetch.is_some() {
                    self.refetch(query.clone(), cx);
                } else {
                    self.refresh(cx);
                }
            }
            ModalEvent::Accept { index, .. } => {
                if let Some(item) = self.shown.get(*index).and_then(|ix| self.items.get(*ix)) {
                    cx.emit(ListPickerEvent::Accept(item.accept.clone()));
                }
            }
            ModalEvent::Chip | ModalEvent::Selected(_) => {}
            ModalEvent::Dismiss => cx.emit(ListPickerEvent::Dismiss),
        }
    }

    fn refetch(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(fetch) = self.fetch.clone() else {
            return;
        };
        self.modal
            .update(cx, |m, cx| m.set_status(Some("Searching".into()), cx));
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let Ok(task) = this.update(cx, |_, cx| fetch(query, cx)) else {
                return;
            };
            let items = task.await;
            this.update(cx, |this, cx| {
                this.modal.update(cx, |m, cx| m.set_status(None, cx));
                this.set_items(items, cx);
            })
            .ok();
        }));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = if self.fetch.is_some() {
            String::new()
        } else {
            self.modal.read(cx).query(cx)
        };
        let ranked = rank_strings(&self.haystack, &query, &|_| 0, 300);
        // without a query the server's order is kept
        let order: Vec<(usize, Vec<u32>)> = if query.trim().is_empty() {
            (0..self.items.len().min(300))
                .map(|i| (i, Vec::new()))
                .collect()
        } else {
            ranked.into_iter().map(|r| (r.index, r.hits)).collect()
        };
        self.shown = order.iter().map(|(ix, _)| *ix).collect();
        let rows = order
            .iter()
            .map(|(ix, hits)| {
                let item = &self.items[*ix];
                let label_len = item.label.chars().count();
                let label_hits = hits
                    .iter()
                    .map(|h| *h as usize)
                    .filter(|h| *h < label_len)
                    .collect();
                let detail_hits = hits
                    .iter()
                    .map(|h| *h as usize)
                    .filter(|h| *h > label_len)
                    .map(|h| h - label_len - 1)
                    .collect();
                ModalRow {
                    label: item.label.clone().into(),
                    label_hits,
                    detail: item.detail.clone().map(Into::into),
                    detail_hits,
                    hint: item.hint.clone().map(Into::into),
                    ..Default::default()
                }
            })
            .collect();
        self.modal.update(cx, |m, cx| m.set_rows(rows, cx));
    }

    #[cfg(test)]
    pub fn shown_labels(&self) -> Vec<String> {
        self.shown
            .iter()
            .map(|ix| self.items[*ix].label.clone())
            .collect()
    }
}

impl Focusable for ListPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.modal.read(cx).focus_handle(cx)
    }
}

impl Render for ListPicker {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.modal.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{init, settle};
    use gpui::TestAppContext;
    use std::cell::Cell;

    fn item(label: &str, detail: &str, hit: Rc<Cell<usize>>, n: usize) -> PickerItem {
        PickerItem {
            label: label.into(),
            detail: Some(detail.into()),
            hint: None,
            accept: Rc::new(move |_| hit.set(n)),
        }
    }

    #[gpui::test]
    async fn static_items_filter_and_accept(cx: &mut TestAppContext) {
        init(cx);
        let hit = Rc::new(Cell::new(0));
        let items = vec![
            item("src/a.rs:3", "let alpha = 1", hit.clone(), 1),
            item("src/b.rs:9", "fn beta()", hit.clone(), 2),
        ];
        let spec = PickerSpec {
            placeholder: "x".into(),
            source: PickerSource::Static(items),
        };
        let (picker, vcx) = cx.add_window_view(|window, cx| ListPicker::new(spec, window, cx));
        settle(vcx);
        assert_eq!(picker.read_with(vcx, |p, _| p.shown_labels()).len(), 2);
        // the query matches the detail text too
        picker.update(vcx, |p, cx| {
            p.modal.update(cx, |m, cx| m.set_query("beta", cx))
        });
        settle(vcx);
        assert_eq!(
            picker.read_with(vcx, |p, _| p.shown_labels()),
            ["src/b.rs:9"]
        );
        let accepted = Rc::new(Cell::new(false));
        let flag = accepted.clone();
        vcx.update(|_, cx| {
            cx.subscribe(&picker, move |_, event: &ListPickerEvent, cx| {
                if let ListPickerEvent::Accept(run) = event {
                    run(cx);
                    flag.set(true);
                }
            })
            .detach();
        });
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
        assert!(accepted.get());
        assert_eq!(hit.get(), 2);
    }
}
