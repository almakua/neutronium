use std::ops::Range;

use gpui::{
    AnyElement, Context, Hsla, InteractiveElement, IntoElement, ParentElement, Styled,
    UnderlineStyle, div, px,
};
use lsp::{
    Encoding,
    position::to_offset,
    types::{Diagnostic, DiagnosticSeverity, NumberOrString},
};
use ropey::Rope;
use theme::Theme;

use crate::{
    Editor, Text,
    selection::{Selection, SelectionSet},
};

// most severe first, so `min` picks the worst
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    pub fn from_lsp(severity: Option<DiagnosticSeverity>) -> Self {
        match severity {
            Some(DiagnosticSeverity::WARNING) => Severity::Warning,
            Some(DiagnosticSeverity::INFORMATION) => Severity::Info,
            Some(DiagnosticSeverity::HINT) => Severity::Hint,
            _ => Severity::Error,
        }
    }

    pub fn color(self, theme: &Theme) -> Hsla {
        match self {
            Severity::Error => theme.diag_error,
            Severity::Warning => theme.diag_warning,
            Severity::Info => theme.diag_info,
            Severity::Hint => theme.diag_hint,
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Severity::Error => "\u{25cf}",
            Severity::Warning => "\u{25b2}",
            Severity::Info => "\u{25c6}",
            Severity::Hint => "\u{25cb}",
        }
    }
}

// a diagnostic in char offsets of the buffer, kept in place while editing
#[derive(Clone, Debug, PartialEq)]
pub struct Diag {
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
    pub source: Option<String>,
    pub code: Option<String>,
}

pub(crate) fn resolve_diagnostics(rope: &Rope, raw: &[&Diagnostic], enc: Encoding) -> Vec<Diag> {
    let mut out: Vec<Diag> = raw
        .iter()
        .map(|d| {
            let start = to_offset(rope, d.range.start, enc);
            let mut end = to_offset(rope, d.range.end, enc).max(start);
            // an empty range still gets a visible mark
            if end == start && start < rope.len_chars() && rope.char(start) != '\n' {
                end = start + 1;
            }
            Diag {
                range: start..end,
                severity: Severity::from_lsp(d.severity),
                message: d.message.clone(),
                source: d.source.clone(),
                code: d.code.as_ref().map(|c| match c {
                    NumberOrString::Number(n) => n.to_string(),
                    NumberOrString::String(s) => s.clone(),
                }),
            }
        })
        .collect();
    out.sort_by_key(|d| (d.range.start, d.severity));
    out
}

impl Diag {
    // "message (source code)"
    pub fn text(&self) -> String {
        let tag = match (&self.source, &self.code) {
            (Some(s), Some(c)) => format!(" ({s} {c})"),
            (Some(s), None) => format!(" ({s})"),
            (None, Some(c)) => format!(" ({c})"),
            (None, None) => String::new(),
        };
        format!("{}{tag}", self.message)
    }
}

impl Editor {
    pub(crate) fn lsp_diags(&self, cx: &gpui::App) -> Vec<Diag> {
        super::store(cx)
            .map(|s| s.read(cx).diagnostics(self.buffer.entity_id()).to_vec())
            .unwrap_or_default()
    }

    pub(crate) fn underline_style(severity: Severity, theme: &Theme) -> gpui::HighlightStyle {
        let color = severity.color(theme);
        gpui::HighlightStyle {
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: severity != Severity::Hint,
            }),
            ..Default::default()
        }
    }

    // diagnostics that touch a char range, for rendering
    pub(crate) fn lsp_diags_in(&self, range: Range<usize>, cx: &gpui::App) -> Vec<Diag> {
        super::store(cx)
            .map(|s| {
                s.read(cx)
                    .diagnostics(self.buffer.entity_id())
                    .iter()
                    .filter(|d| d.range.start <= range.end && d.range.end >= range.start)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    // the gutter mark of a line: the code action bulb, else the worst diagnostic starting there
    pub(crate) fn lsp_gutter(
        &self,
        line: usize,
        text: &Text,
        diags: &[Diag],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let start = text.line_start(line);
        let end = text.line_end(line);
        if self.lsp.actions.as_ref().is_some_and(|a| a.line == line) {
            return Some(
                div()
                    .id(("lsp-bulb", line))
                    .absolute()
                    .top_0()
                    .left(px(9.))
                    .w(px(14.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(theme.diag_warning)
                    .child("\u{2726}")
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.show_code_actions(cx);
                        }),
                    )
                    .into_any_element(),
            );
        }
        let worst = diags
            .iter()
            .filter(|d| d.range.start >= start && d.range.start <= end)
            .map(|d| d.severity)
            .min()?;
        Some(
            div()
                .absolute()
                .top_0()
                .left(px(10.))
                .w(px(12.))
                .text_size(px(9.))
                .text_color(worst.color(theme))
                .child(worst.glyph())
                .into_any_element(),
        )
    }

    // moves to the next (or previous) diagnostic, wrapping around
    pub(crate) fn goto_diagnostic(&mut self, forward: bool, cx: &mut Context<Self>) {
        let diags = self.lsp_diags(cx);
        if diags.is_empty() {
            return;
        }
        let head = self.selections.primary().head;
        let target = if forward {
            diags
                .iter()
                .find(|d| d.range.start > head)
                .or(diags.first())
        } else {
            diags
                .iter()
                .rev()
                .find(|d| d.range.start < head)
                .or(diags.last())
        };
        if let Some(d) = target {
            let at = d.range.start;
            self.center_reveal = true;
            self.set_selections(SelectionSet::single(Selection::cursor(at)), cx);
            self.show_hover_at(at, cx);
        }
    }
}

// underline runs of the diagnostics and the cmd hover link on one row segment, in bytes of the row text
pub(crate) fn row_overlays(
    diags: &[Diag],
    link: Option<&Range<usize>>,
    line_start: usize,
    seg: &Range<usize>,
    offsets: &[usize],
    theme: &Theme,
) -> Vec<(Range<usize>, gpui::HighlightStyle)> {
    let abs = line_start + seg.start..line_start + seg.end;
    let bytes = |r: &Range<usize>| -> Option<Range<usize>> {
        let a = r.start.max(abs.start);
        let b = r.end.min(abs.end);
        (a < b).then(|| offsets[a - abs.start]..offsets[b - abs.start])
    };
    let mut out = Vec::new();
    for d in diags {
        if let Some(range) = bytes(&d.range) {
            out.push((range, Editor::underline_style(d.severity, theme)));
        }
    }
    if let Some(range) = link.and_then(bytes) {
        out.push((
            range,
            gpui::HighlightStyle {
                color: Some(theme.accent),
                underline: Some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(theme.accent),
                    wavy: false,
                }),
                ..Default::default()
            },
        ));
    }
    out
}
