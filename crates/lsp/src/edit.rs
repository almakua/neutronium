use std::{ops::Range, path::PathBuf};

use lsp_types::{
    DocumentChangeOperation, DocumentChanges, OneOf, ResourceOp, TextEdit, WorkspaceEdit,
};
use ropey::Rope;

use crate::{
    position::{Encoding, to_offset},
    uri,
};

// a change of a workspace edit, in the order the server listed them
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Edit { path: PathBuf, edits: Vec<TextEdit> },
    Create(PathBuf),
    Rename { from: PathBuf, to: PathBuf },
    Delete(PathBuf),
}

pub fn changes(edit: &WorkspaceEdit) -> Vec<Change> {
    let mut out = Vec::new();
    match &edit.document_changes {
        Some(DocumentChanges::Edits(docs)) => {
            for doc in docs {
                if let Some(path) = uri::to_path(&doc.text_document.uri) {
                    let edits = doc
                        .edits
                        .iter()
                        .map(|e| match e {
                            OneOf::Left(e) => e.clone(),
                            OneOf::Right(e) => e.text_edit.clone(),
                        })
                        .collect();
                    out.push(Change::Edit { path, edits });
                }
            }
        }
        Some(DocumentChanges::Operations(ops)) => {
            for op in ops {
                match op {
                    DocumentChangeOperation::Edit(doc) => {
                        if let Some(path) = uri::to_path(&doc.text_document.uri) {
                            let edits = doc
                                .edits
                                .iter()
                                .map(|e| match e {
                                    OneOf::Left(e) => e.clone(),
                                    OneOf::Right(e) => e.text_edit.clone(),
                                })
                                .collect();
                            out.push(Change::Edit { path, edits });
                        }
                    }
                    DocumentChangeOperation::Op(ResourceOp::Create(c)) => {
                        out.extend(uri::to_path(&c.uri).map(Change::Create))
                    }
                    DocumentChangeOperation::Op(ResourceOp::Rename(r)) => {
                        if let (Some(from), Some(to)) =
                            (uri::to_path(&r.old_uri), uri::to_path(&r.new_uri))
                        {
                            out.push(Change::Rename { from, to });
                        }
                    }
                    DocumentChangeOperation::Op(ResourceOp::Delete(d)) => {
                        out.extend(uri::to_path(&d.uri).map(Change::Delete))
                    }
                }
            }
        }
        None => {
            if let Some(map) = &edit.changes {
                let mut entries: Vec<_> = map.iter().collect();
                entries.sort_by_key(|(u, _)| u.as_str().to_string());
                for (u, edits) in entries {
                    if let Some(path) = uri::to_path(u) {
                        out.push(Change::Edit {
                            path,
                            edits: edits.clone(),
                        });
                    }
                }
            }
        }
    }
    out
}

// char ranges against `rope`, sorted, overlapping edits dropped
pub fn to_char_edits(
    rope: &Rope,
    edits: &[TextEdit],
    enc: Encoding,
) -> Vec<(Range<usize>, String)> {
    let mut out: Vec<(Range<usize>, String)> = edits
        .iter()
        .map(|e| {
            let start = to_offset(rope, e.range.start, enc);
            let end = to_offset(rope, e.range.end, enc).max(start);
            (start..end, e.new_text.replace("\r\n", "\n"))
        })
        .collect();
    // stable, so inserts at one place keep the server's order
    out.sort_by_key(|(r, _)| r.start);
    let mut last_end = 0;
    out.retain(|(r, _)| {
        let keep = r.start >= last_end;
        if keep {
            last_end = r.end;
        }
        keep
    });
    out
}

// the new text of a file that is not open
pub fn apply_to_string(text: &str, edits: &[TextEdit], enc: Encoding) -> String {
    let mut rope = Rope::from_str(text);
    let char_edits = to_char_edits(&rope, edits, enc);
    for (range, new) in char_edits.iter().rev() {
        rope.remove(range.clone());
        rope.insert(range.start, new);
    }
    rope.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{Position, Range as R, TextDocumentEdit, Uri, VersionedTextDocumentIdentifier};
    use std::{collections::HashMap, str::FromStr};

    fn te(l0: u32, c0: u32, l1: u32, c1: u32, text: &str) -> TextEdit {
        TextEdit::new(
            R::new(Position::new(l0, c0), Position::new(l1, c1)),
            text.into(),
        )
    }

    #[test]
    fn applies_edits_in_original_coordinates() {
        let out = apply_to_string(
            "let foo = foo + 1;\nfoo()",
            &[
                te(1, 0, 1, 3, "bar"),
                te(0, 4, 0, 7, "bar"),
                te(0, 10, 0, 13, "bar"),
            ],
            Encoding::Utf16,
        );
        assert_eq!(out, "let bar = bar + 1;\nbar()");
    }

    #[test]
    fn utf16_columns_after_astral_chars() {
        let out = apply_to_string("😀 x", &[te(0, 3, 0, 4, "y")], Encoding::Utf16);
        assert_eq!(out, "😀 y");
    }

    #[test]
    fn overlapping_edits_are_dropped_and_crlf_normalized() {
        let rope = Rope::from_str("abcdef");
        let edits = to_char_edits(
            &rope,
            &[
                te(0, 0, 0, 4, "X"),
                te(0, 2, 0, 5, "Y"),
                te(0, 5, 0, 6, "a\r\nb"),
            ],
            Encoding::Utf8,
        );
        assert_eq!(
            edits,
            vec![(0..4, "X".to_string()), (5..6, "a\nb".to_string())]
        );
    }

    #[test]
    #[allow(clippy::mutable_key_type)]
    fn collects_changes_from_both_shapes() {
        let uri = Uri::from_str("file:///a/b.rs").unwrap();
        let mut map = HashMap::new();
        map.insert(uri.clone(), vec![te(0, 0, 0, 1, "x")]);
        let simple = WorkspaceEdit {
            changes: Some(map),
            ..Default::default()
        };
        assert_eq!(changes(&simple).len(), 1);

        let doc = TextDocumentEdit {
            text_document: lsp_types::OptionalVersionedTextDocumentIdentifier {
                uri: uri.clone(),
                version: Some(1),
            },
            edits: vec![OneOf::Left(te(0, 0, 0, 1, "x"))],
        };
        let rich = WorkspaceEdit {
            document_changes: Some(DocumentChanges::Operations(vec![
                DocumentChangeOperation::Edit(doc),
                DocumentChangeOperation::Op(ResourceOp::Delete(lsp_types::DeleteFile {
                    uri,
                    options: None,
                })),
            ])),
            ..Default::default()
        };
        let list = changes(&rich);
        assert!(matches!(list[0], Change::Edit { .. }));
        assert_eq!(list[1], Change::Delete(PathBuf::from("/a/b.rs")));
        let _ = VersionedTextDocumentIdentifier::new(Uri::from_str("file:///x").unwrap(), 1);
    }
}
