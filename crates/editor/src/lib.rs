mod actions;
mod brackets;
mod buffer;
mod change;
mod comment;
mod conflicts;
mod diag_row;
mod edit;
mod editor;
mod find;
mod find_bar;
mod gitmarks;
mod highlight;
mod history;
mod input;
mod intel;
mod language;
mod motion;
mod mouse;
mod problems_bar;
mod render;
pub mod scroll_lock;
mod selection;
mod syntax;
mod testcases;
mod testrun;
mod text;
mod vimmode;
#[cfg(test)]
mod vimtests;
mod wrap;

pub use actions::init;
pub use actions::{
    CloseFind, Find, FindNext, FindPrev, ToggleCaseSensitive, ToggleRegex, ToggleWholeWord,
};
pub use actions::{ToggleVimMode, VimCheatSheet};
pub use buffer::{Buffer, BufferEvent};
pub use editor::{Editor, TetherFocus};
pub use find::{SearchOptions, build as build_search};
pub use gitmarks::git_changed;
pub use highlight::highlight_lines;
pub use input::{LineInput, LineInputEvent};
pub use intel::{
    CodeActions, Diag, DocumentSymbols, FindReferences, FormatDocument, GoToDefinition,
    GoToImplementation, GoToTypeDefinition, LspEvent, LspStore, NavigateBack, NavigateForward,
    NextDiagnostic, PickerItem, PickerSource, PickerSpec, PrevDiagnostic, RenameSymbol,
    ServerState, ServerStatus, Severity, ShowDiagnostics, ShowHover, Target, TaskProblem,
    TestFailure, ToggleInlayHints, TriggerCompletion, WorkspaceSymbols,
    config_changed as lsp_config_changed, init_store as init_lsp, popup_actions_namespace,
    relative_to, severity_by_path, workspace_symbols,
};
pub use testrun::{Mark, RunBus, RunRequest, TestMarks, run_bus};
pub use text::Text;
pub use vimmode::{VimBus, VimRequest, vim_bus, vim_cheat_sheet};
