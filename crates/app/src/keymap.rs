use std::path::PathBuf;

use gpui::{App, Global, KeyBinding, KeyBindingContextPredicate};
use serde::Deserialize;
use theme::Config;

// one entry of `[[bindings]]` in keymap.toml
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub key: String,
    // empty removes the default bindings of the key
    pub action: String,
    pub context: Option<String>,
    // 1 based line of the entry, for messages
    pub line: usize,
}

#[derive(Deserialize)]
struct File {
    #[serde(default)]
    bindings: Vec<toml::Spanned<toml::Value>>,
}

// the bindings every crate registered at startup, the table user entries are merged over
pub struct DefaultKeymap(pub Vec<KeyBinding>);

impl Global for DefaultKeymap {}

pub fn path() -> Option<PathBuf> {
    Some(Config::dir()?.join("keymap.toml"))
}

pub const TEMPLATE: &str = r#"# Custom key bindings, applied as soon as this file is saved
# Every entry adds a binding on top of the defaults (command palette shows what is active)
# action = "" removes the default bindings of that key, context is optional
#
# [[bindings]]
# key = "cmd-shift-d"
# action = "editor::ToggleSoftWrap"
# context = "Editor"
#
# [[bindings]]
# key = "cmd-b"
# action = ""
"#;

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

// the entries of the file and a message for each one that cannot be read, a file that is not
// valid toml is an error as a whole
pub fn parse(text: &str) -> Result<(Vec<Entry>, Vec<String>), String> {
    let file: File = toml::from_str(text).map_err(|err| {
        let line = err.span().map_or(1, |s| line_of(text, s.start));
        format!(
            "keymap.toml line {line}: {}",
            err.message().lines().next().unwrap_or_default()
        )
    })?;
    let mut entries = Vec::new();
    let mut problems = Vec::new();
    for item in file.bindings {
        let line = line_of(text, item.span().start);
        let value = item.into_inner();
        let field = |name: &str| value.get(name).and_then(toml::Value::as_str);
        match (field("key"), field("action")) {
            (Some(key), Some(action)) => entries.push(Entry {
                key: key.to_string(),
                action: action.to_string(),
                context: field("context").map(str::to_string),
                line,
            }),
            (None, _) => problems.push(format!("keymap.toml line {line}: entry needs a key")),
            (_, None) => problems.push(format!("keymap.toml line {line}: entry needs an action")),
        }
    }
    Ok((entries, problems))
}

// the defaults with the user's entries merged over them, plus a message per bad entry
pub fn merge(
    defaults: &[KeyBinding],
    entries: &[Entry],
    cx: &App,
) -> (Vec<KeyBinding>, Vec<String>) {
    let mut bindings: Vec<KeyBinding> = defaults.to_vec();
    let mut problems = Vec::new();
    for entry in entries {
        let bad = |why: String| format!("keymap.toml line {}: {why}", entry.line);
        let predicate = match entry
            .context
            .as_deref()
            .map(KeyBindingContextPredicate::parse)
        {
            Some(Ok(predicate)) => Some(std::rc::Rc::new(predicate)),
            Some(Err(err)) => {
                problems.push(bad(format!(
                    "bad context \"{}\": {err}",
                    entry.context.clone().unwrap_or_default()
                )));
                continue;
            }
            None => None,
        };
        // an empty action is built from a no-op just to read the keystrokes
        let action = if entry.action.is_empty() {
            Box::new(Unbound) as Box<dyn gpui::Action>
        } else {
            match cx.build_action(&entry.action, None) {
                Ok(action) => action,
                Err(_) => {
                    problems.push(bad(format!("unknown action \"{}\"", entry.action)));
                    continue;
                }
            }
        };
        let binding = match KeyBinding::load(
            &entry.key,
            action,
            predicate.clone(),
            false,
            None,
            cx.keyboard_mapper().as_ref(),
        ) {
            Ok(binding) if binding.keystrokes().is_empty() => {
                problems.push(bad("empty key".into()));
                continue;
            }
            Ok(binding) => {
                // gpui accepts any word as a key, so names are checked here
                let unknown = binding
                    .keystrokes()
                    .iter()
                    .map(|k| k.inner().key.as_str())
                    .find(|key| !known_key(key));
                if let Some(key) = unknown {
                    problems.push(bad(format!("bad key \"{key}\"")));
                    continue;
                }
                binding
            }
            Err(err) => {
                problems.push(bad(format!("bad key \"{}\": {err}", entry.key)));
                continue;
            }
        };
        // the same keys in the same context (or any context when none is given) are replaced
        bindings.retain(|b| {
            let same_keys = b.keystrokes() == binding.keystrokes();
            let same_context =
                predicate.is_none() && entry.action.is_empty() || b.predicate() == predicate;
            !(same_keys && same_context)
        });
        if !entry.action.is_empty() {
            bindings.push(binding);
        }
    }
    (bindings, problems)
}

gpui::actions!(keymap, [Unbound]);

// a single character or one of the named keys
fn known_key(key: &str) -> bool {
    const NAMED: &[&str] = &[
        "enter",
        "escape",
        "tab",
        "space",
        "backspace",
        "delete",
        "up",
        "down",
        "left",
        "right",
        "home",
        "end",
        "pageup",
        "pagedown",
        "insert",
    ];
    if key.chars().count() == 1 || NAMED.contains(&key) {
        return true;
    }
    key.strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=35).contains(&n))
}

// remembers the bindings registered so far as the defaults
pub fn snapshot_defaults(cx: &mut App) {
    let keymap = cx.key_bindings();
    let all: Vec<KeyBinding> = keymap.borrow().bindings().cloned().collect();
    cx.set_global(DefaultKeymap(all));
}

// replaces the active keymap with the defaults and `entries`, returns what was wrong
pub fn apply(entries: &[Entry], cx: &mut App) -> Vec<String> {
    let Some(defaults) = cx.try_global::<DefaultKeymap>().map(|d| d.0.clone()) else {
        return Vec::new();
    };
    let (bindings, problems) = merge(&defaults, entries, cx);
    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    gpui::actions!(testing, [Alpha, Beta]);

    fn entry(key: &str, action: &str, context: Option<&str>) -> Entry {
        Entry {
            key: key.into(),
            action: action.into(),
            context: context.map(Into::into),
            line: 1,
        }
    }

    fn keys_of(bindings: &[KeyBinding], action: &str) -> Vec<String> {
        bindings
            .iter()
            .filter(|b| b.action().name() == action)
            .map(|b| {
                b.keystrokes()
                    .iter()
                    .map(|k| k.inner().unparse())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }

    #[test]
    fn entries_are_read_with_their_lines() {
        let text = "[[bindings]]\nkey = \"cmd-j\"\naction = \"testing::Alpha\"\n\n[[bindings]]\nkey = \"cmd-k\"\n\n[[bindings]]\nkey = \"cmd-l\"\naction = \"\"\ncontext = \"Editor\"\n";
        let (entries, problems) = parse(text).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            Entry {
                key: "cmd-j".into(),
                action: "testing::Alpha".into(),
                context: None,
                line: 1
            }
        );
        assert_eq!(entries[1].context.as_deref(), Some("Editor"));
        assert_eq!(entries[1].line, 8);
        assert_eq!(problems, ["keymap.toml line 5: entry needs an action"]);
    }

    #[test]
    fn broken_toml_is_an_error_with_a_line() {
        let err = parse("[[bindings]]\nkey = \n").unwrap_err();
        assert!(err.starts_with("keymap.toml line 2"), "{err}");
        assert_eq!(parse("").unwrap().0.len(), 0);
        assert_eq!(parse(TEMPLATE).unwrap().0.len(), 0);
    }

    #[gpui::test]
    fn user_entries_override_unbind_and_report_problems(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let defaults = vec![
                KeyBinding::new("cmd-j", Alpha, None),
                KeyBinding::new("cmd-k", Beta, Some("Editor")),
                KeyBinding::new("cmd-k", Alpha, Some("Terminal")),
            ];
            let entries = [
                // a new key for Beta
                entry("cmd-l", "testing::Beta", None),
                // takes over cmd-j from Alpha, both without a context
                entry("cmd-j", "testing::Beta", None),
                // unbinds cmd-k only where the context matches
                entry("cmd-k", "", Some("Editor")),
                entry("cmd-m", "testing::Nope", None),
                entry("not a key!", "testing::Alpha", None),
                entry("cmd-n", "testing::Alpha", Some("((")),
            ];
            let (merged, problems) = merge(&defaults, &entries, cx);
            assert_eq!(keys_of(&merged, "testing::Beta"), ["cmd-l", "cmd-j"]);
            assert_eq!(keys_of(&merged, "testing::Alpha"), ["cmd-k"]);
            assert_eq!(problems.len(), 3, "{problems:?}");
            assert!(problems[0].contains("unknown action"));
            assert!(problems[1].contains("bad key"));
            assert!(problems[2].contains("bad context"));

            // without a context an unbind clears the key everywhere
            let (merged, problems) = merge(&defaults, &[entry("cmd-k", "", None)], cx);
            assert!(problems.is_empty());
            assert_eq!(merged.len(), 1);
        });
    }

    #[gpui::test]
    fn apply_rebuilds_the_live_keymap_from_the_defaults(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.bind_keys([KeyBinding::new("cmd-j", Alpha, None)]);
            snapshot_defaults(cx);
            assert!(apply(&[entry("cmd-l", "testing::Beta", None)], cx).is_empty());
            let keymap = cx.key_bindings();
            let all: Vec<KeyBinding> = keymap.borrow().bindings().cloned().collect();
            assert_eq!(keys_of(&all, "testing::Beta"), ["cmd-l"]);
            // applying again starts from the defaults, not from the last result
            apply(&[], cx);
            let all: Vec<KeyBinding> = cx.key_bindings().borrow().bindings().cloned().collect();
            assert!(keys_of(&all, "testing::Beta").is_empty());
            assert_eq!(keys_of(&all, "testing::Alpha"), ["cmd-j"]);
        });
    }
}
