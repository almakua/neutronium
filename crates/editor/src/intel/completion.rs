use std::{collections::HashMap, ops::Range, time::Duration};

use gpui::{
    AnyElement, Context, FontWeight, HighlightStyle, Hsla, InteractiveElement, IntoElement,
    MouseButton, ParentElement, StatefulInteractiveElement, Styled, StyledText, div, px,
};
use lsp::{
    completion::{Insertion, Match, filter, insertion, word_start},
    position::to_position,
    snippet,
    types::{
        CompletionContext, CompletionItem, CompletionItemKind, CompletionParams,
        CompletionResponse, CompletionTriggerKind, Documentation, TextDocumentIdentifier,
        TextDocumentPositionParams,
        request::{Completion, ResolveCompletionItem},
    },
};
use theme::Theme;

use super::{
    markdown,
    store::{ServerHandle, timed},
};
use crate::{
    Editor, Text,
    change::{Bias, ChangeSpan, transform_offset},
    edit::Plan,
    history::EditKind,
    selection::{Selection, SelectionSet},
};

const VISIBLE: usize = 8;
const ROW_H: f32 = 22.;
const WIDTH: f32 = 420.;
const MAX_MATCHES: usize = 300;

pub(crate) struct CompletionState {
    items: Vec<CompletionItem>,
    incomplete: bool,
    // start of the typed prefix
    anchor: usize,
    matches: Vec<Match>,
    selected: usize,
    top: usize,
    handle: ServerHandle,
    // items already resolved
    resolved: HashMap<usize, bool>,
}

// tab stops of an inserted snippet, kept in place while typing
pub(crate) struct SnippetSession {
    stops: Vec<Vec<Range<usize>>>,
    current: usize,
}

impl SnippetSession {
    pub(crate) fn transform(&mut self, spans: &[ChangeSpan]) {
        for stop in &mut self.stops {
            for r in stop {
                let start = transform_offset(r.start, spans, Bias::Before);
                let end = transform_offset(r.end, spans, Bias::After);
                *r = start..end.max(start);
            }
        }
    }

    pub(crate) fn contains(&self, offset: usize) -> bool {
        let (mut lo, mut hi) = (usize::MAX, 0);
        for r in self.stops.iter().flatten() {
            lo = lo.min(r.start);
            hi = hi.max(r.end);
        }
        offset >= lo && offset <= hi
    }
}

fn kind_chip(kind: Option<CompletionItemKind>, theme: &Theme) -> (&'static str, Hsla) {
    let s = &theme.syntax;
    match kind {
        Some(
            CompletionItemKind::METHOD
            | CompletionItemKind::FUNCTION
            | CompletionItemKind::CONSTRUCTOR,
        ) => ("f", s.function),
        Some(CompletionItemKind::FIELD | CompletionItemKind::PROPERTY) => ("p", s.property),
        Some(CompletionItemKind::VARIABLE) => ("v", s.variable),
        Some(
            CompletionItemKind::CLASS
            | CompletionItemKind::STRUCT
            | CompletionItemKind::INTERFACE
            | CompletionItemKind::TYPE_PARAMETER,
        ) => ("T", s.r#type),
        Some(CompletionItemKind::ENUM | CompletionItemKind::ENUM_MEMBER) => ("E", s.r#type),
        Some(CompletionItemKind::MODULE) => ("m", s.r#type),
        Some(CompletionItemKind::KEYWORD) => ("k", s.keyword),
        Some(CompletionItemKind::CONSTANT) => ("c", s.constant),
        Some(CompletionItemKind::SNIPPET) => ("s", s.string),
        Some(CompletionItemKind::FILE | CompletionItemKind::FOLDER) => ("/", s.string),
        _ => ("\u{b7}", theme.muted_fg),
    }
}

fn doc_text(item: &CompletionItem) -> Option<String> {
    let doc = match item.documentation.as_ref()? {
        Documentation::String(s) => s.clone(),
        Documentation::MarkupContent(m) => m.value.clone(),
    };
    let doc = doc.trim().to_string();
    (!doc.is_empty()).then_some(doc)
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl CompletionState {
    pub(crate) fn anchor(&self) -> usize {
        self.anchor
    }
}

impl Editor {
    pub(crate) fn lsp_handle(&self, cx: &gpui::App) -> Option<ServerHandle> {
        super::store(cx)?.read(cx).handle(self.buffer.entity_id())
    }

    pub(crate) fn close_completion(&mut self, cx: &mut Context<Self>) {
        self.lsp.completion_task = None;
        if let Some((client, id)) = self.lsp.completion_req.take() {
            client.cancel(id);
        }
        self.lsp.resolve_task = None;
        if self.lsp.completion.take().is_some() {
            cx.notify();
        }
    }

    // called after a character was typed
    pub(crate) fn completion_typed(&mut self, typed: &str, cx: &mut Context<Self>) {
        let Some(handle) = self.lsp_handle(cx) else {
            return;
        };
        let mut chars = typed.chars();
        let (Some(ch), None) = (chars.next(), chars.next()) else {
            self.close_completion(cx);
            return;
        };
        self.signature_typed(ch, &handle, cx);
        let triggers = handle
            .caps
            .completion_provider
            .as_ref()
            .and_then(|p| p.trigger_characters.as_ref());
        if handle.caps.completion_provider.is_none() {
            return;
        }
        if triggers.is_some_and(|t| t.iter().any(|s| s.starts_with(ch))) {
            self.request_completion(CompletionTriggerKind::TRIGGER_CHARACTER, Some(ch), cx);
        } else if is_ident(ch) {
            if self.lsp.completion.is_some() {
                self.refilter_completion(cx);
            } else {
                self.lsp.completion_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                    this.update(cx, |this, cx| {
                        this.request_completion(CompletionTriggerKind::INVOKED, None, cx)
                    })
                    .ok();
                }));
            }
        } else {
            self.close_completion(cx);
        }
    }

    // after backspace or delete: shrink the list or close it
    pub(crate) fn completion_deleted(&mut self, cx: &mut Context<Self>) {
        if self.lsp.completion.is_some() {
            self.refilter_completion(cx);
        }
        if self.lsp.signature.is_some() {
            self.request_signature(false, None, cx);
        }
    }

    pub(crate) fn request_completion(
        &mut self,
        kind: CompletionTriggerKind,
        trigger: Option<char>,
        cx: &mut Context<Self>,
    ) {
        let Some(handle) = self.lsp_handle(cx) else {
            return;
        };
        if handle.caps.completion_provider.is_none() {
            return;
        }
        if let Some((client, id)) = self.lsp.completion_req.take() {
            client.cancel(id);
        }
        let text = self.text(cx);
        let head = self.selections.primary().head;
        let params = CompletionParams {
            text_document_position: TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(lsp::uri::from_path(&handle.path)),
                to_position(text.rope(), head, handle.enc),
            ),
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            context: Some(CompletionContext {
                trigger_kind: kind,
                trigger_character: trigger.map(|c| c.to_string()),
            }),
        };
        let client = handle.client.clone();
        let pending = client.request::<Completion>(params);
        self.lsp.completion_req = Some((client.clone(), pending.id));
        self.lsp.completion_task = Some(cx.spawn(async move |this, cx| {
            let result = timed(cx, &client, pending, Duration::from_secs(5)).await;
            this.update(cx, |this, cx| {
                this.lsp.completion_req = None;
                if let Some(Ok(Some(response))) = result {
                    this.show_completion(response, head, handle, cx);
                }
            })
            .ok();
        }));
    }

    fn show_completion(
        &mut self,
        response: CompletionResponse,
        requested_at: usize,
        handle: ServerHandle,
        cx: &mut Context<Self>,
    ) {
        let (items, incomplete) = match response {
            CompletionResponse::Array(items) => (items, false),
            CompletionResponse::List(list) => (list.items, list.is_incomplete),
        };
        let text = self.text(cx);
        let head = self.selections.primary().head;
        let anchor = word_start(text.rope(), requested_at);
        if items.is_empty() || head < anchor || text.point(head).0 != text.point(anchor).0 {
            self.close_completion(cx);
            return;
        }
        self.lsp.completion = Some(CompletionState {
            items,
            incomplete,
            anchor,
            matches: Vec::new(),
            selected: 0,
            top: 0,
            handle,
            resolved: HashMap::new(),
        });
        self.refilter_completion(cx);
    }

    fn refilter_completion(&mut self, cx: &mut Context<Self>) {
        let text = self.text(cx);
        let head = self.selections.primary().head;
        let Some(state) = &mut self.lsp.completion else {
            return;
        };
        if head < state.anchor || text.point(head).0 != text.point(state.anchor).0 {
            self.close_completion(cx);
            return;
        }
        let prefix = text.text_for_range(state.anchor..head);
        if !prefix.chars().all(is_ident) {
            self.close_completion(cx);
            return;
        }
        let mut matches = filter(&state.items, &prefix);
        matches.truncate(MAX_MATCHES);
        if matches.is_empty() {
            self.close_completion(cx);
            return;
        }
        state.matches = matches;
        state.selected = 0;
        state.top = 0;
        let incomplete = state.incomplete;
        self.schedule_resolve(cx);
        if incomplete && !prefix.is_empty() {
            self.request_completion(
                CompletionTriggerKind::TRIGGER_FOR_INCOMPLETE_COMPLETIONS,
                None,
                cx,
            );
        }
        cx.notify();
    }

    pub(crate) fn completion_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(state) = &mut self.lsp.completion else {
            return;
        };
        let len = state.matches.len() as isize;
        if len == 0 {
            return;
        }
        state.selected = (state.selected as isize + delta).rem_euclid(len) as usize;
        if state.selected < state.top {
            state.top = state.selected;
        } else if state.selected >= state.top + VISIBLE {
            state.top = state.selected + 1 - VISIBLE;
        }
        self.schedule_resolve(cx);
        cx.notify();
    }

    // asks for the documentation of the selected item once the selection rests
    fn schedule_resolve(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &self.lsp.completion else {
            return;
        };
        let Some(m) = state.matches.get(state.selected) else {
            return;
        };
        let index = m.index;
        if state.resolved.contains_key(&index)
            || state
                .handle
                .caps
                .completion_provider
                .as_ref()
                .and_then(|p| p.resolve_provider)
                != Some(true)
        {
            return;
        }
        self.lsp.resolve_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            let Ok(Some((item, client))) = this.update(cx, |this, _| {
                let state = this.lsp.completion.as_mut()?;
                state.resolved.insert(index, true);
                Some((state.items.get(index)?.clone(), state.handle.client.clone()))
            }) else {
                return;
            };
            let pending = client.request::<ResolveCompletionItem>(item);
            if let Some(Ok(resolved)) = timed(cx, &client, pending, Duration::from_secs(3)).await {
                this.update(cx, |this, cx| {
                    if let Some(state) = &mut this.lsp.completion
                        && let Some(slot) = state.items.get_mut(index)
                    {
                        slot.documentation = resolved.documentation.or(slot.documentation.take());
                        slot.detail = resolved.detail.or(slot.detail.take());
                        slot.additional_text_edits = resolved
                            .additional_text_edits
                            .or(slot.additional_text_edits.take());
                        cx.notify();
                    }
                })
                .ok();
            }
        }));
    }

    pub(crate) fn accept_completion(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let Some(mut state) = self.lsp.completion.take() else {
            return;
        };
        if let Some(index) = index {
            state.selected = index;
        }
        self.lsp.completion_task = None;
        let Some(m) = state.matches.get(state.selected) else {
            return;
        };
        let item = state.items[m.index].clone();
        let text = self.text(cx);
        let primary = self.selections.primary();
        let ins = insertion(&item, text.rope(), primary.head, state.handle.enc);
        self.apply_insertion(ins, &text, cx);
        cx.notify();
    }

    // the insertion at the primary cursor, and a plain copy at every other cursor
    fn apply_insertion(&mut self, ins: Insertion, text: &Text, cx: &mut Context<Self>) {
        #[derive(PartialEq)]
        enum Role {
            Main,
            Other,
            Extra,
        }
        let primary_ix = self.selections.primary_index();
        let head = self.selections.primary().head;
        let prefix_len = head.saturating_sub(ins.range.start);
        let indent = line_indent(text, head);
        let source = if ins.snippet {
            ins.text.replace('\n', &format!("\n{indent}"))
        } else {
            ins.text.clone()
        };
        let expanded = if ins.snippet {
            snippet::parse(&source)
        } else {
            snippet::Snippet {
                text: source.clone(),
                stops: Vec::new(),
            }
        };
        let mut edits: Vec<(Range<usize>, String, Role)> =
            vec![(ins.range.clone(), expanded.text.clone(), Role::Main)];
        for (ix, s) in self.selections.items().iter().enumerate() {
            if ix == primary_ix {
                continue;
            }
            let from = s.head.saturating_sub(prefix_len);
            edits.push((from..s.head, expanded.text.clone(), Role::Other));
        }
        for (range, new) in &ins.additional {
            edits.push((range.clone(), new.clone(), Role::Extra));
        }
        edits.sort_by_key(|(r, _, _)| (r.start, r.end));
        let mut kept: Vec<(Range<usize>, String, Role)> = Vec::new();
        for e in edits {
            if kept.last().is_none_or(|l| e.0.start >= l.0.end) {
                kept.push(e);
            }
        }
        // a snippet that is only a final stop puts every caret there, no session needed
        let caret_at = match expanded.stops.as_slice() {
            [only] => only.ranges.first().map(|r| r.start),
            _ => None,
        };
        let mut delta = 0isize;
        let mut carets: Vec<usize> = Vec::new();
        let mut main_start = 0;
        let mut main_ix = 0;
        for (range, new, role) in &kept {
            let start = (range.start as isize + delta) as usize;
            let len = new.chars().count();
            if *role == Role::Main {
                main_start = start;
                carets.push(start + caret_at.unwrap_or(len));
                main_ix = carets.len() - 1;
            } else if *role == Role::Other {
                carets.push(start + caret_at.unwrap_or(len));
            }
            delta += len as isize - (range.end - range.start) as isize;
        }
        let selections = SelectionSet::from_vec(
            carets.iter().map(|c| Selection::cursor(*c)).collect(),
            main_ix,
        );
        let plan = Plan {
            edits: kept.into_iter().map(|(r, t, _)| (r, t)).collect(),
            selections,
            kind: EditKind::Other,
        };
        self.apply_plan(plan, cx);
        if expanded.stops.len() > 1 {
            let stops: Vec<Vec<Range<usize>>> = expanded
                .stops
                .iter()
                .map(|s| {
                    s.ranges
                        .iter()
                        .map(|r| main_start + r.start..main_start + r.end)
                        .collect()
                })
                .collect();
            let session = SnippetSession { stops, current: 0 };
            self.select_stop(&session, 0, cx);
            self.lsp.snippet = Some(session);
        }
    }

    fn select_stop(&mut self, session: &SnippetSession, ix: usize, cx: &mut Context<Self>) {
        let Some(ranges) = session.stops.get(ix) else {
            return;
        };
        let sels: Vec<Selection> = ranges
            .iter()
            .map(|r| Selection::new(r.start, r.end))
            .collect();
        self.set_selections(SelectionSet::from_vec(sels, 0), cx);
    }

    // tab and shift tab walk the snippet stops, true when it consumed the key
    pub(crate) fn snippet_tab(&mut self, back: bool, cx: &mut Context<Self>) -> bool {
        let Some(mut session) = self.lsp.snippet.take() else {
            return false;
        };
        let target = if back {
            session.current.checked_sub(1)
        } else {
            (session.current + 1 < session.stops.len()).then_some(session.current + 1)
        };
        let Some(ix) = target else {
            return !back;
        };
        session.current = ix;
        self.select_stop(&session, ix, cx);
        // the last stop ends the session
        if ix + 1 < session.stops.len() {
            self.lsp.snippet = Some(session);
        }
        true
    }

    pub(crate) fn render_completion(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.lsp.completion.as_ref()?;
        let text = self.text(cx);
        let origin = self.offset_point(state.anchor, &text);
        let height = ROW_H * state.matches.len().min(VISIBLE) as f32 + 2.;
        let below = origin.y + self.line_height;
        let body_h = self.bounds.get().size.height;
        let top = if below + px(height) > body_h && origin.y > px(height) {
            origin.y - px(height)
        } else {
            below
        };
        let left = origin
            .x
            .min((self.bounds.get().size.width - px(WIDTH + 12.)).max(px(0.)));
        let end = (state.top + VISIBLE).min(state.matches.len());
        let mut rows = div().flex().flex_col();
        for pos in state.top..end {
            let m = &state.matches[pos];
            let item = &state.items[m.index];
            let (chip, color) = kind_chip(item.kind, theme);
            let selected = pos == state.selected;
            let hits: Vec<usize> = m.hits.iter().map(|h| *h as usize).collect();
            let runs = hit_runs(&item.label, &hits, theme);
            let detail = item
                .label_details
                .as_ref()
                .and_then(|d| d.detail.clone())
                .or_else(|| item.detail.clone())
                .map(|d| d.lines().next().unwrap_or_default().to_string())
                .unwrap_or_default();
            rows = rows.child(
                div()
                    .id(("completion", pos))
                    .h(px(ROW_H))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when_selected(selected, theme)
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.accept_completion(Some(pos), cx);
                        }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(14.))
                            .text_color(color)
                            .text_center()
                            .child(chip),
                    )
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .child(StyledText::new(item.label.clone()).with_highlights(runs)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_right()
                            .text_color(theme.muted_fg)
                            .text_size(px(11.))
                            .child(detail),
                    ),
            );
        }
        let selected_item = state
            .matches
            .get(state.selected)
            .map(|m| &state.items[m.index]);
        let docs = selected_item.and_then(|item| {
            let doc = doc_text(item);
            let sig = item.detail.clone().filter(|d| !d.is_empty());
            if doc.is_none() && sig.is_none() {
                return None;
            }
            let mut source = String::new();
            if let Some(sig) = sig {
                source.push_str(&format!("```\n{sig}\n```\n\n"));
            }
            if let Some(doc) = doc {
                source.push_str(&doc);
            }
            Some(markdown::parse(&source))
        });
        let default_ext = state_ext(&state.handle);
        let panel = docs.map(|blocks| {
            div()
                .id("completion-docs")
                .ml(px(4.))
                .w(px(360.))
                .max_h(px(260.))
                .overflow_y_scroll()
                .p(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.popover_border)
                .bg(theme.popover_bg)
                .text_color(theme.fg)
                .child(markdown::render(
                    &blocks,
                    theme,
                    self.font_family.clone(),
                    default_ext,
                ))
        });
        Some(
            div()
                .absolute()
                .top(top)
                .left(left)
                .flex()
                .items_start()
                .child(
                    div()
                        .w(px(WIDTH))
                        .py(px(1.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(theme.popover_border)
                        .bg(theme.popover_bg)
                        .shadow_md()
                        .text_color(theme.fg)
                        .child(rows),
                )
                .children(panel)
                .into_any_element(),
        )
    }
}

fn state_ext(handle: &ServerHandle) -> &'static str {
    match handle.lang.key {
        "rust" => "rs",
        "python" => "py",
        "typescript" => "ts",
        "go" => "go",
        "bash" => "sh",
        "toml" => "toml",
        "json" => "json",
        _ => "md",
    }
}

fn line_indent(text: &Text, offset: usize) -> String {
    let line = text.point(offset).0;
    text.line_chars(line)
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

fn hit_runs(label: &str, hits: &[usize], theme: &Theme) -> Vec<(Range<usize>, HighlightStyle)> {
    label
        .char_indices()
        .enumerate()
        .filter(|(i, _)| hits.contains(i))
        .map(|(_, (b, c))| {
            (
                b..b + c.len_utf8(),
                HighlightStyle {
                    color: Some(theme.accent),
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                },
            )
        })
        .collect()
}

trait SelectedRow {
    fn when_selected(self, selected: bool, theme: &Theme) -> Self;
}

impl<T: Styled> SelectedRow for T {
    fn when_selected(self, selected: bool, theme: &Theme) -> Self {
        if selected { self.bg(theme.hover) } else { self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn editor_with(text: &str, cx: &mut TestAppContext) -> gpui::Entity<Editor> {
        cx.update(|cx| cx.set_global(theme::Theme::dark()));
        let editor = cx.update(Editor::empty);
        cx.update(|cx| editor.update(cx, |e, cx| e.set_content(text, cx)));
        editor
    }

    fn insertion(range: Range<usize>, text: &str, snippet: bool) -> Insertion {
        Insertion {
            range,
            text: text.into(),
            snippet,
            additional: Vec::new(),
        }
    }

    #[gpui::test]
    fn plain_insertion_replaces_prefix_and_moves_cursor(cx: &mut TestAppContext) {
        let editor = editor_with("let x = pri", cx);
        cx.update(|cx| {
            editor.update(cx, |e, cx| {
                let text = e.text(cx);
                e.apply_insertion(insertion(8..11, "println!", false), &text, cx);
                assert_eq!(e.content(cx), "let x = println!");
                assert_eq!(e.selections.primary().head, 16);
                assert!(e.lsp.snippet.is_none());
            })
        });
    }

    #[gpui::test]
    fn snippet_selects_stops_and_tab_walks_them(cx: &mut TestAppContext) {
        let editor = editor_with("  foo", cx);
        cx.update(|cx| {
            editor.update(cx, |e, cx| {
                let text = e.text(cx);
                // the continuation line takes the indentation of the cursor line
                e.apply_insertion(
                    insertion(2..5, "fn ${1:name}($2) {\n\t$0\n}", true),
                    &text,
                    cx,
                );
                assert_eq!(e.content(cx), "  fn name() {\n  \t\n  }");
                let first = e.selections.primary();
                assert_eq!(e.text(cx).text_for_range(first.range()), "name");
                assert!(e.snippet_tab(false, cx));
                assert_eq!(e.selections.primary().head, 10);
                // typing in a stop keeps the later stops in place
                assert!(e.snippet_tab(false, cx));
                let end = e.selections.primary().head;
                assert_eq!(e.text(cx).text_for_range(end - 1..end), "\t");
                // after the last stop the session is over and tab indents again
                assert!(e.lsp.snippet.is_none());
                assert!(!e.snippet_tab(false, cx));
            })
        });
    }

    #[gpui::test]
    fn extra_cursors_get_the_plain_text(cx: &mut TestAppContext) {
        let editor = editor_with("ab\nab", cx);
        cx.update(|cx| {
            editor.update(cx, |e, cx| {
                e.selections =
                    SelectionSet::from_vec(vec![Selection::cursor(2), Selection::cursor(5)], 0);
                let text = e.text(cx);
                // the primary replaces `ab`, the other cursor replaces the same number of chars
                e.apply_insertion(insertion(0..2, "abs($0)", true), &text, cx);
                assert_eq!(e.content(cx), "abs()\nabs()");
                assert_eq!(e.selections.len(), 2);
            })
        });
    }
}
