mod finder;
mod goto;
mod modal;
mod palette;
mod picker;
mod search_panel;
mod theme_picker;
mod ui;

#[cfg(test)]
mod testing;

pub use finder::{FileIndexModel, Finder, FinderEvent, IndexUpdated};
pub use goto::{GoToLine, GotoEvent};
pub use modal::{Modal, ModalEvent, ModalRow};
pub use palette::{Palette, PaletteEvent};
pub use picker::{ListPicker, ListPickerEvent};
pub use search_panel::{SearchEvent, SearchPanel};
pub use theme_picker::{ThemePicker, ThemePickerEvent};

pub fn init(cx: &mut gpui::App) {
    modal::init(cx);
    search_panel::init(cx);
}
