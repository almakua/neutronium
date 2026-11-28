use gpui::{
    Action, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    Render, Subscription, Window,
};
use search::rank_strings;

use crate::modal::{Modal, ModalEvent, ModalRow};

// action namespaces that are plumbing of other views, not commands
const HIDDEN: &[&str] = &[
    "line_input",
    "modal",
    "search_panel",
    "branch_picker",
    "lsp_popup",
    "menu",
    "zed",
    "keymap",
];

pub enum PaletteEvent {
    // the registered name of the action to run
    Run(&'static str),
    Dismiss,
}

impl EventEmitter<PaletteEvent> for Palette {}

struct Command {
    name: &'static str,
    label: String,
    binding: Option<String>,
}

pub struct Palette {
    modal: Entity<Modal>,
    commands: Vec<Command>,
    labels: Vec<String>,
    // registered names, most recent first
    recent: Vec<String>,
    shown: Vec<usize>,
    _subscription: Subscription,
}

// `app::ToggleSidebar` becomes `app: Toggle Sidebar`
pub fn human_name(name: &str) -> String {
    let (namespace, action) = name.rsplit_once("::").unwrap_or(("", name));
    let mut words = String::new();
    let mut previous: Option<char> = None;
    for c in action.chars() {
        if c.is_uppercase() && previous.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit()) {
            words.push(' ');
        }
        words.push(c);
        previous = Some(c);
    }
    let namespace = namespace.replace('_', " ");
    if namespace.is_empty() {
        words
    } else {
        format!("{namespace}: {words}")
    }
}

// `cmd-shift-p` as macOS symbols
pub fn binding_text(keystrokes: &str) -> String {
    keystrokes
        .split(' ')
        .map(|chord| {
            let mut out = String::new();
            let mut parts: Vec<&str> = chord.split('-').collect();
            let key = parts.pop().unwrap_or("");
            for part in parts {
                out.push_str(match part {
                    "cmd" => "\u{2318}",
                    "shift" => "\u{21e7}",
                    "alt" => "\u{2325}",
                    "ctrl" => "\u{2303}",
                    other => other,
                });
            }
            // modifiers are written in the macOS order: ctrl, alt, shift, cmd
            let mut symbols: Vec<char> = out.chars().collect();
            let rank = |c: &char| match c {
                '\u{2303}' => 0,
                '\u{2325}' => 1,
                '\u{21e7}' => 2,
                _ => 3,
            };
            symbols.sort_by_key(rank);
            let mut text: String = symbols.into_iter().collect();
            text.push_str(&match key {
                "enter" => "\u{21a9}".to_string(),
                "escape" => "\u{238b}".to_string(),
                "backspace" => "\u{232b}".to_string(),
                "tab" => "\u{21e5}".to_string(),
                "left" => "\u{2190}".to_string(),
                "right" => "\u{2192}".to_string(),
                "up" => "\u{2191}".to_string(),
                "down" => "\u{2193}".to_string(),
                "space" => "Space".to_string(),
                other => other.to_uppercase(),
            });
            text
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn commands(cx: &App) -> Vec<Command> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let mut out: Vec<Command> = cx
        .all_action_names()
        .iter()
        .filter(|name| {
            let namespace = name.split("::").next().unwrap_or("");
            !HIDDEN.contains(&namespace) && name.contains("::")
        })
        .filter_map(|name| {
            let action: Box<dyn Action> = cx.build_action(name, None).ok()?;
            // the last binding added wins
            let binding = keymap.bindings_for_action(action.as_ref()).last().map(|b| {
                let text: Vec<String> =
                    b.keystrokes().iter().map(|k| k.inner().unparse()).collect();
                binding_text(&text.join(" "))
            });
            Some(Command {
                name,
                label: human_name(name),
                binding,
            })
        })
        .collect();
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

impl Palette {
    pub fn new(recent: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let modal = cx.new(|cx| Modal::new("Run a command", window, cx));
        let subscription = cx.subscribe(&modal, Self::on_modal);
        let commands = commands(cx);
        let labels = commands.iter().map(|c| c.label.clone()).collect();
        let mut this = Self {
            modal,
            commands,
            labels,
            recent,
            shown: Vec::new(),
            _subscription: subscription,
        };
        this.refresh(cx);
        this
    }

    fn on_modal(&mut self, _: Entity<Modal>, event: &ModalEvent, cx: &mut Context<Self>) {
        match event {
            ModalEvent::Changed(_) => self.refresh(cx),
            ModalEvent::Accept { index, .. } => {
                if let Some(command) = self.shown.get(*index).map(|ix| &self.commands[*ix]) {
                    cx.emit(PaletteEvent::Run(command.name));
                }
            }
            ModalEvent::Chip | ModalEvent::Selected(_) => {}
            ModalEvent::Dismiss => cx.emit(PaletteEvent::Dismiss),
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.modal.read(cx).query(cx);
        let recent = &self.recent;
        let commands = &self.commands;
        // recent commands get a bonus that fades with age
        let boost = |ix: usize| {
            recent
                .iter()
                .position(|r| r == commands[ix].name)
                .map_or(0, |pos| 1000u32.saturating_sub(pos as u32 * 20))
        };
        let ranked = rank_strings(&self.labels, &query, &boost, 100);
        self.shown = ranked.iter().map(|r| r.index).collect();
        let rows = ranked
            .iter()
            .map(|r| {
                let command = &self.commands[r.index];
                ModalRow {
                    label: command.label.clone().into(),
                    label_hits: r.hits.iter().map(|h| *h as usize).collect(),
                    hint: command.binding.clone().map(Into::into),
                    ..Default::default()
                }
            })
            .collect();
        self.modal.update(cx, |m, cx| m.set_rows(rows, cx));
    }

    #[cfg(test)]
    pub fn shown_names(&self) -> Vec<&'static str> {
        self.shown
            .iter()
            .map(|ix| self.commands[*ix].name)
            .collect()
    }
}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.modal.read(cx).focus_handle(cx)
    }
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.modal.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_names_become_words() {
        assert_eq!(human_name("app::ToggleSidebar"), "app: Toggle Sidebar");
        assert_eq!(human_name("diff_view::NextHunk"), "diff view: Next Hunk");
        assert_eq!(human_name("Quit"), "Quit");
    }

    #[test]
    fn bindings_use_mac_symbols_in_mac_order() {
        assert_eq!(binding_text("cmd-shift-p"), "\u{21e7}\u{2318}P");
        assert_eq!(binding_text("ctrl-g"), "\u{2303}G");
        assert_eq!(binding_text("cmd-alt-left"), "\u{2325}\u{2318}\u{2190}");
        assert_eq!(
            binding_text("cmd-k cmd-right"),
            "\u{2318}K \u{2318}\u{2192}"
        );
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;
    use crate::testing::{init, settle};
    use gpui::TestAppContext;

    #[gpui::test]
    async fn lists_actions_with_bindings_and_recent_first(cx: &mut TestAppContext) {
        init(cx);
        cx.update(|cx| cx.bind_keys([gpui::KeyBinding::new("cmd-alt-y", editor::Find, None)]));
        let (palette, vcx) = cx.add_window_view(|window, cx| {
            Palette::new(vec!["editor::ToggleSoftWrap".into()], window, cx)
        });
        settle(vcx);
        let names = palette.read_with(vcx, |p, _| p.shown_names());
        // plumbing namespaces stay out, real commands are listed, recent ones lead
        assert_eq!(names[0], "editor::ToggleSoftWrap");
        assert!(names.contains(&"editor::Find"));
        assert!(
            names
                .iter()
                .all(|n| !n.starts_with("line_input::") && !n.starts_with("modal::"))
        );
        let binding = palette.read_with(vcx, |p, _| {
            p.commands
                .iter()
                .find(|c| c.name == "editor::Find")
                .and_then(|c| c.binding.clone())
        });
        assert!(binding.is_some());
        // typing filters fuzzily
        palette.update(vcx, |p, cx| {
            p.modal.update(cx, |m, cx| m.set_query("soft wrap", cx))
        });
        settle(vcx);
        assert_eq!(
            palette.read_with(vcx, |p, _| p.shown_names())[0],
            "editor::ToggleSoftWrap"
        );
    }
}
