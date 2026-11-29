use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gpui::{App, AppContext, Context, Entity};
use lsp::{
    Encoding,
    position::{to_offset, to_position},
    types::{
        DocumentSymbolParams, DocumentSymbolResponse, GotoDefinitionParams, GotoDefinitionResponse,
        Location, OneOf, ReferenceContext, ReferenceParams, SymbolInformation, SymbolKind,
        TextDocumentIdentifier, TextDocumentPositionParams, WorkspaceSymbolParams,
        WorkspaceSymbolResponse,
        request::{
            DocumentSymbolRequest, GotoDefinition, GotoImplementation, GotoTypeDefinition,
            References, WorkspaceSymbolRequest,
        },
    },
};
use ropey::Rope;

use super::store::{LspStore, PickerItem, PickerSource, PickerSpec, ServerHandle, Target, timed};
use crate::Editor;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NavKind {
    Definition,
    TypeDefinition,
    Implementation,
    References,
}

// a location with where it sits and the text of its line
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Resolved {
    pub target: Target,
    pub preview: String,
}

fn locations(response: GotoDefinitionResponse) -> Vec<Location> {
    match response {
        GotoDefinitionResponse::Scalar(l) => vec![l],
        GotoDefinitionResponse::Array(v) => v,
        GotoDefinitionResponse::Link(links) => links
            .into_iter()
            .map(|l| Location::new(l.target_uri, l.target_selection_range))
            .collect(),
    }
}

// turns server ranges into editor positions, reading files that are not open
pub(crate) fn resolve(
    locs: Vec<Location>,
    enc: Encoding,
    open: &HashMap<PathBuf, Rope>,
) -> Vec<Resolved> {
    let mut cache: HashMap<PathBuf, Option<Rope>> = HashMap::new();
    let mut out = Vec::new();
    for loc in locs {
        let Some(path) = lsp::uri::to_path(&loc.uri) else {
            continue;
        };
        let rope = match open.get(&path) {
            Some(r) => Some(r.clone()),
            None => cache
                .entry(path.clone())
                .or_insert_with(|| {
                    std::fs::read_to_string(&path)
                        .ok()
                        .map(|t| Rope::from_str(&t))
                })
                .clone(),
        };
        let Some(rope) = rope else { continue };
        let start = to_offset(&rope, loc.range.start, enc);
        let end = to_offset(&rope, loc.range.end, enc).max(start);
        let line = rope.char_to_line(start);
        let line_start = rope.line_to_char(line);
        let line_end = line_start + lsp::position::line_len(&rope, line);
        let preview: String = rope
            .line(line)
            .chars()
            .filter(|c| *c != '\n' && *c != '\r')
            .collect::<String>()
            .trim()
            .chars()
            .take(160)
            .collect();
        out.push(Resolved {
            target: Target {
                path,
                line: line + 1,
                col: start - line_start + 1,
                len: end.min(line_end) - start,
            },
            preview,
        });
    }
    out
}

fn kind_name(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::FILE => "file",
        SymbolKind::MODULE => "module",
        SymbolKind::NAMESPACE => "namespace",
        SymbolKind::PACKAGE => "package",
        SymbolKind::CLASS => "class",
        SymbolKind::METHOD => "method",
        SymbolKind::PROPERTY => "property",
        SymbolKind::FIELD => "field",
        SymbolKind::CONSTRUCTOR => "constructor",
        SymbolKind::ENUM => "enum",
        SymbolKind::INTERFACE => "interface",
        SymbolKind::FUNCTION => "function",
        SymbolKind::VARIABLE => "variable",
        SymbolKind::CONSTANT => "constant",
        SymbolKind::STRUCT => "struct",
        SymbolKind::ENUM_MEMBER => "variant",
        SymbolKind::TYPE_PARAMETER => "type",
        _ => "symbol",
    }
}

fn open_ropes(paths: &[PathBuf], cx: &App) -> HashMap<PathBuf, Rope> {
    paths
        .iter()
        .filter_map(|p| {
            let b = crate::Buffer::find_open(p, cx)?;
            Some((p.clone(), b.read(cx).text().rope().clone()))
        })
        .collect()
}

fn navigate_item(
    store: &Entity<LspStore>,
    from: Option<Target>,
    label: String,
    detail: Option<String>,
    hint: Option<String>,
    target: Target,
) -> PickerItem {
    let store = store.clone();
    PickerItem {
        label,
        detail,
        hint,
        accept: Rc::new(move |cx: &mut App| {
            let (from, target) = (from.clone(), target.clone());
            store.update(cx, |s, cx| s.navigate(from, target, cx));
        }),
    }
}

impl Editor {
    pub(crate) fn current_target(&self, cx: &App) -> Option<Target> {
        let buffer = self.buffer.read(cx);
        let path = buffer.path()?.to_path_buf();
        let (line, col) = buffer.text().point(self.selections.primary().head);
        Some(Target {
            path,
            line: line + 1,
            col: col + 1,
            len: 0,
        })
    }

    // go to definition and friends for the symbol at the cursor
    pub(crate) fn goto(&mut self, kind: NavKind, cx: &mut Context<Self>) {
        self.goto_at(kind, self.selections.primary().head, cx);
    }

    pub(crate) fn goto_at(&mut self, kind: NavKind, offset: usize, cx: &mut Context<Self>) {
        let (Some(handle), Some(store)) = (self.lsp_handle(cx), super::store(cx)) else {
            return;
        };
        let supported = match kind {
            NavKind::Definition => handle.caps.definition_provider.is_some(),
            NavKind::TypeDefinition => handle.caps.type_definition_provider.is_some(),
            NavKind::Implementation => handle.caps.implementation_provider.is_some(),
            NavKind::References => handle.caps.references_provider.is_some(),
        };
        if !supported {
            return;
        }
        let text = self.text(cx);
        let position = TextDocumentPositionParams::new(
            TextDocumentIdentifier::new(lsp::uri::from_path(&handle.path)),
            to_position(text.rope(), offset, handle.enc),
        );
        let from = self.current_target(cx);
        let client = handle.client.clone();
        let enc = handle.enc;
        let limit = Duration::from_secs(8);
        cx.spawn(async move |this, cx| {
            let params = GotoDefinitionParams {
                text_document_position_params: position.clone(),
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
            };
            let locs: Vec<Location> = match kind {
                NavKind::References => {
                    let pending = client.request::<References>(ReferenceParams {
                        text_document_position: position,
                        work_done_progress_params: Default::default(),
                        partial_result_params: Default::default(),
                        context: ReferenceContext {
                            include_declaration: true,
                        },
                    });
                    match timed(cx, &client, pending, limit).await {
                        Some(Ok(Some(list))) => list,
                        _ => Vec::new(),
                    }
                }
                NavKind::Definition => {
                    let pending = client.request::<GotoDefinition>(params);
                    match timed(cx, &client, pending, limit).await {
                        Some(Ok(Some(r))) => locations(r),
                        _ => Vec::new(),
                    }
                }
                NavKind::TypeDefinition => {
                    let pending = client.request::<GotoTypeDefinition>(params);
                    match timed(cx, &client, pending, limit).await {
                        Some(Ok(Some(r))) => locations(r),
                        _ => Vec::new(),
                    }
                }
                NavKind::Implementation => {
                    let pending = client.request::<GotoImplementation>(params);
                    match timed(cx, &client, pending, limit).await {
                        Some(Ok(Some(r))) => locations(r),
                        _ => Vec::new(),
                    }
                }
            };
            let Ok(open) = this.update(cx, |_, cx| {
                let paths: Vec<PathBuf> = locs
                    .iter()
                    .filter_map(|l| lsp::uri::to_path(&l.uri))
                    .collect();
                open_ropes(&paths, cx)
            }) else {
                return;
            };
            let resolved = cx
                .background_spawn(async move { resolve(locs, enc, &open) })
                .await;
            this.update(cx, |_, cx| {
                store.update(cx, |store, cx| finish_nav(store, kind, from, resolved, cx));
            })
            .ok();
        })
        .detach();
    }

    // symbols of this file in a picker
    pub(crate) fn document_symbols(&mut self, cx: &mut Context<Self>) {
        let (Some(handle), Some(store)) = (self.lsp_handle(cx), super::store(cx)) else {
            return;
        };
        if handle.caps.document_symbol_provider.is_none() {
            return;
        }
        let pending = handle
            .client
            .request::<DocumentSymbolRequest>(DocumentSymbolParams {
                text_document: TextDocumentIdentifier::new(lsp::uri::from_path(&handle.path)),
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
            });
        let from = self.current_target(cx);
        let client = handle.client.clone();
        let path = handle.path.clone();
        let text = self.text(cx);
        let enc = handle.enc;
        cx.spawn(async move |this, cx| {
            let result = timed(cx, &client, pending, Duration::from_secs(5)).await;
            this.update(cx, |_, cx| {
                let Some(Ok(Some(response))) = result else {
                    return;
                };
                let mut rows: Vec<(String, Option<String>, String, lsp::types::Range)> = Vec::new();
                match response {
                    DocumentSymbolResponse::Nested(list) => {
                        fn walk(
                            out: &mut Vec<(String, Option<String>, String, lsp::types::Range)>,
                            list: &[lsp::types::DocumentSymbol],
                            depth: usize,
                        ) {
                            for s in list {
                                out.push((
                                    format!("{}{}", "  ".repeat(depth), s.name),
                                    s.detail.clone(),
                                    kind_name(s.kind).to_string(),
                                    s.selection_range,
                                ));
                                if let Some(children) = &s.children {
                                    walk(out, children, depth + 1);
                                }
                            }
                        }
                        walk(&mut rows, &list, 0);
                    }
                    DocumentSymbolResponse::Flat(list) => {
                        for s in list {
                            rows.push((
                                s.name,
                                s.container_name,
                                kind_name(s.kind).to_string(),
                                s.location.range,
                            ));
                        }
                    }
                }
                let items: Vec<PickerItem> = rows
                    .into_iter()
                    .map(|(label, detail, kind, range)| {
                        let start = to_offset(text.rope(), range.start, enc);
                        let end = to_offset(text.rope(), range.end, enc).max(start);
                        let (line, col) = text.point(start);
                        let target = Target {
                            path: path.clone(),
                            line: line + 1,
                            col: col + 1,
                            len: end
                                .saturating_sub(start)
                                .min(text.line_len(line).saturating_sub(col)),
                        };
                        navigate_item(&store, from.clone(), label, detail, Some(kind), target)
                    })
                    .collect();
                if items.is_empty() {
                    store.update(cx, |s, cx| {
                        s.show_notice("No symbols in this file".into(), false, cx)
                    });
                    return;
                }
                store.update(cx, |s, cx| {
                    s.show_picker(
                        PickerSpec {
                            placeholder: "Go to symbol in file".into(),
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
}

fn finish_nav(
    store: &mut LspStore,
    kind: NavKind,
    from: Option<Target>,
    mut found: Vec<Resolved>,
    cx: &mut Context<LspStore>,
) {
    if found.is_empty() {
        let what = match kind {
            NavKind::References => "No references found",
            NavKind::Definition => "No definition found",
            NavKind::TypeDefinition => "No type definition found",
            NavKind::Implementation => "No implementation found",
        };
        store.show_notice(what.into(), false, cx);
        return;
    }
    if found.len() == 1 && kind != NavKind::References {
        let one = found.remove(0);
        store.navigate(from, one.target, cx);
        return;
    }
    let me = cx.entity();
    let items: Vec<PickerItem> = found
        .into_iter()
        .map(|r| {
            let label = format!("{}:{}", store.relative(&r.target.path), r.target.line);
            navigate_item(&me, from.clone(), label, Some(r.preview), None, r.target)
        })
        .collect();
    let placeholder = match kind {
        NavKind::References => format!("{} references", items.len()),
        NavKind::Definition => "Definitions".into(),
        NavKind::TypeDefinition => "Type definitions".into(),
        NavKind::Implementation => "Implementations".into(),
    };
    store.show_picker(
        PickerSpec {
            placeholder,
            source: PickerSource::Static(items),
        },
        cx,
    );
}

// the picker of symbols across the workspace, queried as you type
pub fn workspace_symbols(
    near: Option<PathBuf>,
    from: Option<Target>,
    cx: &App,
) -> Option<PickerSpec> {
    let store = super::store(cx)?;
    store.read(cx).any_handle(near.as_deref())?;
    let query_store = store.clone();
    Some(PickerSpec {
        placeholder: "Go to symbol in workspace".into(),
        source: PickerSource::Dynamic(Rc::new(move |query: String, cx: &mut App| {
            let store = query_store.clone();
            let near = near.clone();
            let from = from.clone();
            cx.spawn(async move |cx| {
                let Ok(Some(handle)) = store.update(cx, |s, _| {
                    s.any_handle(near.as_deref())
                        .filter(|h| h.caps.workspace_symbol_provider.is_some())
                }) else {
                    return Vec::new();
                };
                let pending =
                    handle
                        .client
                        .request::<WorkspaceSymbolRequest>(WorkspaceSymbolParams {
                            query,
                            work_done_progress_params: Default::default(),
                            partial_result_params: Default::default(),
                        });
                let Some(Ok(Some(response))) =
                    timed(cx, &handle.client, pending, Duration::from_secs(5)).await
                else {
                    return Vec::new();
                };
                symbol_items(response, &handle, &store, from, cx).await
            })
        })),
    })
}

async fn symbol_items(
    response: WorkspaceSymbolResponse,
    handle: &ServerHandle,
    store: &Entity<LspStore>,
    from: Option<Target>,
    cx: &mut gpui::AsyncApp,
) -> Vec<PickerItem> {
    // (name, container, kind, location, has a range)
    let mut raw: Vec<(String, Option<String>, SymbolKind, Location, bool)> = Vec::new();
    match response {
        WorkspaceSymbolResponse::Flat(list) => {
            for SymbolInformation {
                name,
                kind,
                location,
                container_name,
                ..
            } in list
            {
                raw.push((name, container_name, kind, location, true));
            }
        }
        WorkspaceSymbolResponse::Nested(list) => {
            for s in list {
                match s.location {
                    OneOf::Left(l) => raw.push((s.name, s.container_name, s.kind, l, true)),
                    OneOf::Right(w) => raw.push((
                        s.name,
                        s.container_name,
                        s.kind,
                        Location::new(w.uri, lsp::types::Range::default()),
                        false,
                    )),
                }
            }
        }
    }
    let locs: Vec<Location> = raw.iter().map(|r| r.3.clone()).collect();
    let paths: Vec<PathBuf> = locs
        .iter()
        .filter_map(|l| lsp::uri::to_path(&l.uri))
        .collect();
    let open = cx.update(|cx| open_ropes(&paths, cx)).unwrap_or_default();
    let enc = handle.enc;
    let resolved = cx
        .background_spawn(async move { resolve(locs, enc, &open) })
        .await;
    // resolve skips unreadable files, so match by position in the list of those kept
    let mut iter = resolved.into_iter();
    let mut items = Vec::new();
    for (name, container, kind, loc, _) in raw {
        let Some(path) = lsp::uri::to_path(&loc.uri) else {
            continue;
        };
        if !path.is_file() && !paths.contains(&path) {
            continue;
        }
        let Some(r) = iter.next() else { break };
        let detail = {
            let rel = store
                .update(cx, |s, _| s.relative(&path))
                .unwrap_or_default();
            match container {
                Some(c) if !c.is_empty() => format!("{c}  {rel}"),
                _ => rel,
            }
        };
        let target = r.target;
        let item = store
            .update(cx, |_, cx| {
                navigate_item(
                    &cx.entity(),
                    from.clone(),
                    name,
                    Some(detail),
                    Some(kind_name(kind).to_string()),
                    target,
                )
            })
            .ok();
        items.extend(item);
    }
    items
}

// relative to the deepest root holding the path, with the root name in front when there are several
pub fn relative_to(roots: &[PathBuf], path: &Path) -> String {
    let Some(root) = roots::root_for(roots, path) else {
        return path.display().to_string();
    };
    let rel = path.strip_prefix(root).unwrap_or(path);
    if roots.len() > 1 {
        format!("{}/{}", roots::folder_name(root), rel.display())
    } else {
        rel.display().to_string()
    }
}
