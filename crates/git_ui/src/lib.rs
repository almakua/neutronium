mod branches;
mod diff_view;
mod history;
mod model;
mod panel;
mod ui;

pub use branches::{BranchPicker, PickerEvent};
pub use diff_view::DiffView;
pub use history::{HistoryEvent, HistoryView};
pub use model::{Entry, GitEvent, GitModel, Notice, Sections, sections};
pub use panel::{GitPanel, GitPanelEvent};

pub fn init(cx: &mut gpui::App) {
    panel::init(cx);
    branches::init(cx);
    diff_view::init(cx);
    history::init(cx);
}

#[cfg(test)]
mod testing;
