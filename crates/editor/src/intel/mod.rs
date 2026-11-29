// language server integration: the shared store plus the editor side features
mod actions;
mod codeaction;
mod completion;
mod diagnostics;
mod format;
mod hover;
mod inlay;
mod markdown;
mod nav;
mod rename;
mod runs;
mod signature;
mod store;
mod testrow;

pub use actions::{
    CodeActions, DocumentSymbols, FindReferences, FormatDocument, GoToDefinition,
    GoToImplementation, GoToTypeDefinition, NavigateBack, NavigateForward, NextDiagnostic,
    PrevDiagnostic, RenameSymbol, ShowDiagnostics, ShowHover, ToggleInlayHints, TriggerCompletion,
    WorkspaceSymbols, popup_actions_namespace,
};
pub use diagnostics::{Diag, Severity};
pub use nav::{relative_to, workspace_symbols};
pub use store::{
    LspEvent, LspStore, PickerItem, PickerSource, PickerSpec, ServerState, ServerStatus, Target,
    TaskProblem, init_store, severity_by_path,
};
pub use testrow::{TEST_SOURCE, TestFailure, segments};

pub(crate) use actions::LspView;
pub(crate) use diagnostics::row_overlays;
pub(crate) use nav::NavKind;
pub(crate) use runs::{byte_offsets, hint_cols_before, insert_hints};

use gpui::{App, Entity};

// the store of this app, absent when language servers are not set up (tests)
// tells the language servers that config.toml changed
pub fn config_changed(cx: &mut App) {
    if let Some(store) = store(cx) {
        store.update(cx, |store, cx| store.config_changed(cx));
    }
}

pub fn store(cx: &App) -> Option<Entity<LspStore>> {
    LspStore::try_global(cx)
}
