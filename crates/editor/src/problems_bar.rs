use gpui::{
    AnyElement, Context, Hsla, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use theme::{Theme, metrics};

use crate::{Editor, ServerState, ServerStatus, Severity, ShowDiagnostics};

// how a server is described in the problems bar and in what tone
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Good,
    Muted,
    Warn,
    Bad,
}

// errors and warnings of a list of severities
pub(crate) fn count(severities: impl Iterator<Item = Severity>) -> (usize, usize) {
    let (mut errors, mut warnings) = (0, 0);
    for severity in severities {
        match severity {
            Severity::Error => errors += 1,
            Severity::Warning => warnings += 1,
            _ => {}
        }
    }
    (errors, warnings)
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("{n} {word}")
    } else {
        format!("{n} {word}s")
    }
}

// `1 error`, `2 warnings`, both when both exist, `no problems` when there are none
pub(crate) fn summary(errors: usize, warnings: usize) -> Vec<(String, Severity)> {
    let mut out = Vec::new();
    if errors > 0 {
        out.push((plural(errors, "error"), Severity::Error));
    }
    if warnings > 0 {
        out.push((plural(warnings, "warning"), Severity::Warning));
    }
    out
}

// `rust-analyzer ready`, `rust-analyzer starting`, ...
pub(crate) fn server_text(server: Option<&ServerStatus>) -> (String, Tone) {
    let Some(server) = server else {
        return ("no language server".into(), Tone::Muted);
    };
    let (word, tone) = match server.state {
        ServerState::Ready => ("ready", Tone::Good),
        ServerState::Starting => ("starting", Tone::Muted),
        ServerState::Restarting(_) => ("restarting", Tone::Warn),
        ServerState::Failed => ("stopped", Tone::Bad),
    };
    (format!("{} {word}", server.name), tone)
}

impl Editor {
    // the 30px strip at the bottom of an editor: problem counts and the language server
    pub(crate) fn render_problems_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let (errors, warnings) = count(self.lsp_diags(cx).iter().map(|d| d.severity));
        let server =
            crate::intel::store(cx).and_then(|s| s.read(cx).server_of(self.buffer.entity_id()));
        let (text, tone) = server_text(server.as_ref());
        let tone_color: Hsla = match tone {
            Tone::Good => theme.task_success,
            Tone::Muted => theme.faint_fg,
            Tone::Warn => theme.diag_warning,
            Tone::Bad => theme.diag_error,
        };
        let counts = summary(errors, warnings);
        div()
            .id("problems-bar")
            .flex_none()
            .h(px(metrics::PROBLEMS_BAR_H))
            .w_full()
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(16.))
            .bg(theme.crust)
            .border_t_1()
            .border_color(theme.surface0)
            .text_size(px(11.5))
            .child(
                div()
                    .id("problems-open")
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .cursor_pointer()
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowDiagnostics), cx))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme.fg)
                            .child("PROBLEMS"),
                    )
                    .children(counts.iter().map(|(label, severity)| {
                        div().text_color(severity.color(theme)).child(label.clone())
                    }))
                    .when(counts.is_empty(), |d| {
                        d.child(div().text_color(theme.faint_fg).child("none"))
                    }),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_color(tone_color)
                    .child(format!("\u{25cf} {text}")),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_summary() {
        let list = [
            Severity::Error,
            Severity::Warning,
            Severity::Warning,
            Severity::Hint,
        ];
        assert_eq!(count(list.into_iter()), (1, 2));
        assert_eq!(
            summary(1, 2),
            [
                ("1 error".to_string(), Severity::Error),
                ("2 warnings".to_string(), Severity::Warning)
            ]
        );
        assert!(summary(0, 0).is_empty());
    }

    #[test]
    fn server_states() {
        let server = |state| ServerStatus {
            name: "rust-analyzer".into(),
            state,
            busy: None,
        };
        assert_eq!(
            server_text(Some(&server(ServerState::Ready))),
            ("rust-analyzer ready".to_string(), Tone::Good)
        );
        assert_eq!(
            server_text(Some(&server(ServerState::Starting))).1,
            Tone::Muted
        );
        assert_eq!(server_text(Some(&server(ServerState::Failed))).1, Tone::Bad);
        assert_eq!(server_text(None).1, Tone::Muted);
    }
}
