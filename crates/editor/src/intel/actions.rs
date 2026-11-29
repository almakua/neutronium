use std::ops::Range;

use gpui::{
    Action, App, Context, InteractiveElement, KeyBinding, Pixels, Point, Task, Window, actions,
    point,
};
use lsp::Client;

use super::{
    codeaction::ActionsState,
    completion::{CompletionState, SnippetSession},
    hover::HoverState,
    inlay::InlayState,
    nav::NavKind,
    rename::RenameState,
    runs::hint_cols_before,
    signature::SignatureState,
};
use crate::{Editor, Text};

actions!(
    lsp,
    [
        GoToDefinition,
        GoToImplementation,
        GoToTypeDefinition,
        FindReferences,
        RenameSymbol,
        CodeActions,
        FormatDocument,
        ToggleInlayHints,
        NextDiagnostic,
        PrevDiagnostic,
        ShowHover,
        TriggerCompletion,
        DocumentSymbols,
        WorkspaceSymbols,
        ShowDiagnostics,
        NavigateBack,
        NavigateForward
    ]
);

// keys of popups, not commands of their own
actions!(
    lsp_popup,
    [
        AcceptCompletion,
        CloseCompletion,
        CompletionNext,
        CompletionPrev,
        CloseSignature,
        SignatureNext,
        SignaturePrev,
        ConfirmRename,
        CancelRename
    ]
);

pub fn popup_actions_namespace() -> &'static str {
    "lsp_popup"
}

pub fn init(cx: &mut App) {
    let ed = Some("Editor");
    cx.bind_keys([
        KeyBinding::new("f12", GoToDefinition, ed),
        KeyBinding::new("cmd-f12", GoToImplementation, ed),
        KeyBinding::new("shift-f12", FindReferences, ed),
        KeyBinding::new("alt-f12", GoToTypeDefinition, ed),
        KeyBinding::new("f2", RenameSymbol, ed),
        KeyBinding::new("cmd-.", CodeActions, ed),
        KeyBinding::new("cmd-shift-i", FormatDocument, ed),
        KeyBinding::new("ctrl-alt-h", ToggleInlayHints, ed),
        KeyBinding::new("f8", NextDiagnostic, ed),
        KeyBinding::new("shift-f8", PrevDiagnostic, ed),
        KeyBinding::new("ctrl-space", TriggerCompletion, ed),
        KeyBinding::new("cmd-k cmd-i", ShowHover, ed),
        KeyBinding::new("cmd-shift-.", DocumentSymbols, ed),
        KeyBinding::new("ctrl--", NavigateBack, ed),
        KeyBinding::new("ctrl-shift--", NavigateForward, ed),
        KeyBinding::new("cmd-alt-o", WorkspaceSymbols, None),
        // popups, bound after the editor keys so they win while open
        KeyBinding::new("enter", AcceptCompletion, Some("Completion")),
        KeyBinding::new("tab", AcceptCompletion, Some("Completion")),
        KeyBinding::new("down", CompletionNext, Some("Completion")),
        KeyBinding::new("ctrl-n", CompletionNext, Some("Completion")),
        KeyBinding::new("up", CompletionPrev, Some("Completion")),
        KeyBinding::new("ctrl-p", CompletionPrev, Some("Completion")),
        KeyBinding::new("escape", CloseCompletion, Some("Completion")),
        KeyBinding::new("escape", CloseSignature, Some("Signature")),
        KeyBinding::new("down", SignatureNext, Some("Overloads")),
        KeyBinding::new("up", SignaturePrev, Some("Overloads")),
        KeyBinding::new("enter", ConfirmRename, Some("RenameInput")),
        KeyBinding::new("escape", CancelRename, Some("RenameInput")),
    ]);
}

// everything the editor keeps for language servers
pub(crate) struct LspView {
    pub completion: Option<CompletionState>,
    pub completion_task: Option<Task<()>>,
    pub completion_req: Option<(Client, i64)>,
    pub resolve_task: Option<Task<()>>,
    pub snippet: Option<SnippetSession>,
    pub hover: Option<HoverState>,
    pub hover_task: Option<Task<()>>,
    pub hover_target: Option<usize>,
    // symbol underlined while cmd is held
    pub link: Option<Range<usize>>,
    pub signature: Option<SignatureState>,
    pub signature_task: Option<Task<()>>,
    pub inlay: InlayState,
    pub inlay_on: bool,
    pub actions: Option<ActionsState>,
    pub actions_task: Option<Task<()>>,
    pub rename: Option<RenameState>,
    pub ready: bool,
}

impl LspView {
    pub(crate) fn new(inlay_on: bool) -> Self {
        Self {
            completion: None,
            completion_task: None,
            completion_req: None,
            resolve_task: None,
            snippet: None,
            hover: None,
            hover_task: None,
            hover_target: None,
            link: None,
            signature: None,
            signature_task: None,
            inlay: InlayState::default(),
            inlay_on,
            actions: None,
            actions_task: None,
            rename: None,
            ready: false,
        }
    }
}

impl Editor {
    // position of a char offset inside the editor body
    pub(crate) fn offset_point(&self, offset: usize, text: &Text) -> Point<Pixels> {
        let (row, cols) = self.wrap.offset_to_row(text, offset);
        let (line, col) = text.point(offset);
        let shift = if self.lsp.inlay_on && self.wrap.cols().is_none() {
            let hints = self
                .lsp
                .inlay
                .line_hints(text.line_start(line), text.line_end(line));
            hint_cols_before(&hints, col)
        } else {
            0
        };
        let y = self.line_height * row as f32 + self.scroll.0.borrow().base_handle.offset().y;
        point(
            self.gutter_w + self.char_w * (cols + shift) as f32 - self.scroll_x,
            y,
        )
    }

    // a buffer edit: what hangs on offsets follows along, stale popups go away
    pub(crate) fn lsp_edited(
        &mut self,
        applied: &[crate::buffer::Applied],
        foreign: bool,
        cx: &mut Context<Self>,
    ) {
        if self.mini.is_some() {
            return;
        }
        for a in applied {
            self.lsp.inlay.transform(&a.spans);
            if foreign && let Some(session) = &mut self.lsp.snippet {
                session.transform(&a.spans);
            }
        }
        if foreign {
            self.close_completion(cx);
        }
        self.lsp.actions = None;
        self.close_hover(cx);
        self.inlay_edited(cx);
    }

    pub(crate) fn on_lsp_event(
        &mut self,
        _: gpui::Entity<super::LspStore>,
        event: &super::LspEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            super::LspEvent::DiagnosticsChanged => cx.notify(),
            super::LspEvent::InlayRefresh => {
                self.lsp.inlay.invalidate();
                cx.notify();
            }
            super::LspEvent::StatusChanged => {
                let ready = self.lsp_handle(cx).is_some();
                if ready != self.lsp.ready {
                    self.lsp.ready = ready;
                    self.lsp.inlay.invalidate();
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    // key contexts for the popups that are open
    pub(crate) fn key_context_text(&self) -> String {
        let mut ctx = String::from("Editor");
        if let Some(mode) = self.vim_context() {
            ctx.push_str(" vim ");
            ctx.push_str(mode);
        }
        if self.lsp.completion.is_some() {
            ctx.push_str(" Completion");
        }
        if self.lsp.signature.is_some() {
            ctx.push_str(" Signature");
            if self.has_overloads() {
                ctx.push_str(" Overloads");
            }
        }
        ctx
    }

    // the cursor moved: popups that no longer fit close, code actions are asked again
    pub(crate) fn lsp_selection_changed(&mut self, cx: &mut Context<Self>) {
        if self.mini.is_some() {
            return;
        }
        let head = self.selections.primary().head;
        if let Some(state) = &self.lsp.completion {
            let text = self.buffer.read(cx).text();
            if head < state.anchor() || text.point(head).0 != text.point(state.anchor()).0 {
                self.close_completion(cx);
            }
        }
        if let Some(session) = &self.lsp.snippet
            && !session.contains(head)
        {
            self.lsp.snippet = None;
        }
        if self.lsp.signature.is_some() {
            self.request_signature(false, None, cx);
        }
        self.schedule_actions(cx);
    }

    pub(crate) fn register_lsp_actions<E: InteractiveElement>(el: E, cx: &mut Context<Self>) -> E {
        el.on_action(
            cx.listener(|this, _: &GoToDefinition, _, cx| this.goto(NavKind::Definition, cx)),
        )
        .on_action(
            cx.listener(|this, _: &GoToImplementation, _, cx| {
                this.goto(NavKind::Implementation, cx)
            }),
        )
        .on_action(
            cx.listener(|this, _: &GoToTypeDefinition, _, cx| {
                this.goto(NavKind::TypeDefinition, cx)
            }),
        )
        .on_action(
            cx.listener(|this, _: &FindReferences, _, cx| this.goto(NavKind::References, cx)),
        )
        .on_action(cx.listener(|this, _: &RenameSymbol, window, cx| this.start_rename(window, cx)))
        .on_action(cx.listener(|this, _: &CodeActions, _, cx| this.show_code_actions(cx)))
        .on_action(cx.listener(|this, _: &FormatDocument, _, cx| this.format_document(cx)))
        .on_action(cx.listener(|this, _: &ToggleInlayHints, _, cx| this.toggle_inlay_hints(cx)))
        .on_action(cx.listener(|this, _: &NextDiagnostic, _, cx| this.goto_diagnostic(true, cx)))
        .on_action(cx.listener(|this, _: &PrevDiagnostic, _, cx| this.goto_diagnostic(false, cx)))
        .on_action(cx.listener(|this, _: &ShowHover, _, cx| {
            let head = this.selections.primary().head;
            this.show_hover_at(head, cx)
        }))
        .on_action(cx.listener(|this, _: &TriggerCompletion, _, cx| {
            this.request_completion(lsp::types::CompletionTriggerKind::INVOKED, None, cx)
        }))
        .on_action(cx.listener(|this, _: &DocumentSymbols, _, cx| this.document_symbols(cx)))
        .on_action(
            cx.listener(|this, _: &AcceptCompletion, _, cx| this.accept_completion(None, cx)),
        )
        .on_action(cx.listener(|this, _: &CloseCompletion, _, cx| this.close_completion(cx)))
        .on_action(cx.listener(|this, _: &CompletionNext, _, cx| this.completion_step(1, cx)))
        .on_action(cx.listener(|this, _: &CompletionPrev, _, cx| this.completion_step(-1, cx)))
        .on_action(cx.listener(|this, _: &CloseSignature, _, cx| this.close_signature(cx)))
        .on_action(cx.listener(|this, _: &SignatureNext, _, cx| this.signature_step(1, cx)))
        .on_action(cx.listener(|this, _: &SignaturePrev, _, cx| this.signature_step(-1, cx)))
        .on_action(
            cx.listener(|this, _: &ConfirmRename, window, cx| this.confirm_rename(window, cx)),
        )
        .on_action(cx.listener(|this, _: &CancelRename, window, cx| this.cancel_rename(window, cx)))
    }
}

// keep the compiler honest about unused imports while the module grows
#[allow(dead_code)]
fn _assert_action<A: Action>() {}
#[allow(dead_code)]
fn _window(_: &Window) {}
