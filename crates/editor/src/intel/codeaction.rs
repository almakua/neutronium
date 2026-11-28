use std::{rc::Rc, time::Duration};

use gpui::{App, Context, Task, WeakEntity};
use lsp::{
    position::to_position,
    types::{
        CodeAction, CodeActionContext, CodeActionOrCommand, CodeActionParams,
        CodeActionTriggerKind, ExecuteCommandParams, TextDocumentIdentifier,
        request::{CodeActionRequest, CodeActionResolveRequest, ExecuteCommand},
    },
};

use super::store::{PickerItem, PickerSource, PickerSpec, timed};
use crate::Editor;

pub(crate) struct ActionsState {
    pub line: usize,
    pub items: Vec<CodeActionOrCommand>,
}

fn title(action: &CodeActionOrCommand) -> &str {
    match action {
        CodeActionOrCommand::Command(c) => &c.title,
        CodeActionOrCommand::CodeAction(a) => &a.title,
    }
}

impl Editor {
    // after the cursor rests on a line, look for actions to light the bulb
    pub(crate) fn schedule_actions(&mut self, cx: &mut Context<Self>) {
        self.lsp.actions_task = None;
        if self.mini.is_some() || self.lsp.link.is_some() {
            return;
        }
        let line = self.text(cx).point(self.selections.primary().head).0;
        if self.lsp.actions.as_ref().is_some_and(|a| a.line != line) {
            self.lsp.actions = None;
            cx.notify();
        }
        if self.lsp_handle(cx).is_none() {
            return;
        }
        self.lsp.actions_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(350))
                .await;
            let Ok(task) = this.update(cx, |this, cx| this.fetch_actions(false, cx)) else {
                return;
            };
            let found = task.await;
            this.update(cx, |this, cx| {
                this.lsp.actions = found;
                cx.notify();
            })
            .ok();
        }));
    }

    fn fetch_actions(
        &mut self,
        invoked: bool,
        cx: &mut Context<Self>,
    ) -> Task<Option<ActionsState>> {
        let Some(handle) = self
            .lsp_handle(cx)
            .filter(|h| h.caps.code_action_provider.is_some())
        else {
            return Task::ready(None);
        };
        let text = self.text(cx);
        let sel = self.selections.primary();
        let range = lsp::types::Range::new(
            to_position(text.rope(), sel.start(), handle.enc),
            to_position(text.rope(), sel.end(), handle.enc),
        );
        let line = text.point(sel.head).0;
        let diagnostics = super::store(cx)
            .map(|s| s.read(cx).raw_diagnostics_at(&handle.path, range))
            .unwrap_or_default();
        let client = handle.client.clone();
        let pending = client.request::<CodeActionRequest>(CodeActionParams {
            text_document: TextDocumentIdentifier::new(lsp::uri::from_path(&handle.path)),
            range,
            context: CodeActionContext {
                diagnostics,
                only: None,
                trigger_kind: Some(if invoked {
                    CodeActionTriggerKind::INVOKED
                } else {
                    CodeActionTriggerKind::AUTOMATIC
                }),
            },
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        });
        cx.spawn(async move |_, cx| {
            let result = timed(cx, &client, pending, Duration::from_secs(5)).await;
            let Some(Ok(Some(list))) = result else {
                return None;
            };
            let items: Vec<CodeActionOrCommand> = list
                .into_iter()
                .filter(
                    |a| !matches!(a, CodeActionOrCommand::CodeAction(c) if c.disabled.is_some()),
                )
                .collect();
            (!items.is_empty()).then_some(ActionsState { line, items })
        })
    }

    // cmd+.: the actions at the cursor in a picker
    pub(crate) fn show_code_actions(&mut self, cx: &mut Context<Self>) {
        let line = self.text(cx).point(self.selections.primary().head).0;
        let cached = self
            .lsp
            .actions
            .as_ref()
            .filter(|a| a.line == line)
            .map(|a| a.items.clone());
        let task = match cached {
            Some(items) => Task::ready(Some(ActionsState { line, items })),
            None => self.fetch_actions(true, cx),
        };
        cx.spawn(async move |this, cx| {
            let found = task.await;
            this.update(cx, |_, cx| {
                let Some(store) = super::store(cx) else {
                    return;
                };
                let Some(state) = found else {
                    store.update(cx, |s, cx| {
                        s.show_notice("No code actions here".into(), false, cx)
                    });
                    return;
                };
                let weak = cx.entity().downgrade();
                let items: Vec<PickerItem> = state
                    .items
                    .iter()
                    .enumerate()
                    .map(|(ix, action)| {
                        let hint = match action {
                            CodeActionOrCommand::CodeAction(a) => {
                                a.kind.as_ref().map(|k| k.as_str().to_string())
                            }
                            _ => None,
                        };
                        let editor: WeakEntity<Editor> = weak.clone();
                        let action = action.clone();
                        let _ = ix;
                        PickerItem {
                            label: title(&action).to_string(),
                            detail: None,
                            hint,
                            accept: Rc::new(move |cx: &mut App| {
                                let action = action.clone();
                                editor
                                    .update(cx, |editor, cx| editor.run_code_action(action, cx))
                                    .ok();
                            }),
                        }
                    })
                    .collect();
                store.update(cx, |s, cx| {
                    s.show_picker(
                        PickerSpec {
                            placeholder: "Code actions".into(),
                            source: PickerSource::Static(items),
                        },
                        cx,
                    )
                });
            })
            .ok();
        })
        .detach();
    }

    fn run_code_action(&mut self, action: CodeActionOrCommand, cx: &mut Context<Self>) {
        let (Some(handle), Some(store)) = (self.lsp_handle(cx), super::store(cx)) else {
            return;
        };
        let client = handle.client.clone();
        let enc = handle.enc;
        let can_resolve = matches!(
            &handle.caps.code_action_provider,
            Some(lsp::types::CodeActionProviderCapability::Options(o)) if o.resolve_provider == Some(true)
        );
        cx.spawn(async move |_, cx| {
            let command = match action {
                CodeActionOrCommand::Command(c) => Some(c),
                CodeActionOrCommand::CodeAction(mut a) => {
                    if a.edit.is_none() && a.command.is_none() && can_resolve {
                        let pending = client.request::<CodeActionResolveRequest>(a.clone());
                        if let Some(Ok(resolved)) =
                            timed(cx, &client, pending, Duration::from_secs(5)).await
                        {
                            a = resolved;
                        }
                    }
                    let CodeAction { edit, command, .. } = a;
                    if let Some(edit) = edit {
                        store
                            .update(cx, |s, cx| {
                                let summary = s.apply_workspace_edit(edit, enc, cx);
                                if summary.errors > 0 {
                                    s.show_notice(
                                        "Some edits of the action could not be applied".into(),
                                        true,
                                        cx,
                                    );
                                }
                            })
                            .ok();
                    }
                    command
                }
            };
            if let Some(command) = command {
                let pending = client.request::<ExecuteCommand>(ExecuteCommandParams {
                    command: command.command,
                    arguments: command.arguments.unwrap_or_default(),
                    work_done_progress_params: Default::default(),
                });
                if let Some(Err(e)) = timed(cx, &client, pending, Duration::from_secs(30)).await
                    && !e.is_benign()
                {
                    store
                        .update(cx, |s, cx| {
                            s.show_notice(format!("Command failed: {e}"), true, cx)
                        })
                        .ok();
                }
            }
        })
        .detach();
    }
}
