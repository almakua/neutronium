use std::{path::Path, time::Duration};

use futures::{StreamExt, channel::mpsc::unbounded};
use gpui::{App, AppContext, Context, Entity, Global};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use theme::{Config, Theme};

use crate::keymap::{self, Entry};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Config,
    Theme,
    Keymap,
}

// what is wrong with the files in `~/.config/neutronium`, shown as notices until fixed
#[derive(Default)]
pub struct Hub {
    problems: Vec<(Source, String)>,
    // entries of the keymap currently applied
    entries: Option<Vec<Entry>>,
}

impl Hub {
    pub fn problems(&self) -> impl Iterator<Item = &str> {
        self.problems.iter().map(|(_, text)| text.as_str())
    }

    pub fn dismiss(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.problems.len() {
            self.problems.remove(index);
            cx.notify();
        }
    }

    fn set(&mut self, source: Source, messages: Vec<String>, cx: &mut Context<Self>) {
        let before = self.problems.clone();
        self.problems.retain(|(s, _)| *s != source);
        self.problems
            .extend(messages.into_iter().map(|m| (source, m)));
        if before != self.problems {
            cx.notify();
        }
    }
}

struct HubHandle(Entity<Hub>);

impl Global for HubHandle {}

// keeps the watcher alive
struct Watching(#[allow(dead_code)] RecommendedWatcher);

impl Global for Watching {}

// settings of the workspace file of the active window, applied over config.toml
#[derive(Default)]
struct Overrides(Option<toml::Table>);

impl Global for Overrides {}

// `base` with every key of `over` on top, tables merged key by key
pub fn merge_tables(base: &mut toml::Table, over: &toml::Table) {
    for (key, value) in over {
        match (base.get_mut(key), value) {
            (Some(toml::Value::Table(a)), toml::Value::Table(b)) => merge_tables(a, b),
            _ => {
                base.insert(key.clone(), value.clone());
            }
        }
    }
}

// the config file text with the overrides of the active window applied
fn with_overrides(text: Option<String>, cx: &App) -> Option<String> {
    let over = cx.try_global::<Overrides>().and_then(|o| o.0.clone())?;
    let mut table: toml::Table = text
        .as_deref()
        .and_then(|t| t.parse().ok())
        .unwrap_or_default();
    merge_tables(&mut table, &over);
    toml::to_string(&table).ok()
}

// the active window changed: its workspace settings (or none) apply over the config
pub fn set_overrides(table: Option<toml::Table>, cx: &mut App) {
    let current = cx.try_global::<Overrides>().and_then(|o| o.0.clone());
    if current == table {
        return;
    }
    cx.set_global(Overrides(table));
    reload(cx);
}

pub fn hub(cx: &App) -> Option<Entity<Hub>> {
    cx.try_global::<HubHandle>().map(|h| h.0.clone())
}

// applies the files once, then again whenever they change
pub fn start(cx: &mut App) {
    let hub = cx.new(|_| Hub::default());
    cx.set_global(HubHandle(hub));
    reload(cx);
    let Some(dir) = Config::dir() else { return };
    let (tx, mut rx) = unbounded::<()>();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|e| !e.kind.is_access()) {
            let _ = tx.unbounded_send(());
        }
    });
    let Ok(mut watcher) = watcher else { return };
    // an absent folder is created so there is something to watch
    let _ = std::fs::create_dir_all(&dir);
    if watcher.watch(&dir, RecursiveMode::Recursive).is_err() {
        return;
    }
    cx.set_global(Watching(watcher));
    cx.spawn(async move |cx| {
        while rx.next().await.is_some() {
            // editors write in several steps, wait for the dust to settle
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            while rx.try_recv().is_ok() {}
            if cx.update(reload).is_err() {
                break;
            }
        }
    })
    .detach();
}

fn read(path: Option<std::path::PathBuf>) -> Option<String> {
    std::fs::read_to_string(path?).ok()
}

// reparses config.toml, the theme and keymap.toml, a broken one keeps what was applied before
pub fn reload(cx: &mut App) {
    let mut changed = false;
    let mut problems: Vec<(Source, Vec<String>)> = Vec::new();

    let config_text = read(Config::path());
    let config_text = with_overrides(config_text.clone(), cx).or(config_text);
    let parsed = match config_text.as_deref() {
        Some(text) => Config::parse_strict(text),
        None => Ok(Config::default()),
    };
    match parsed {
        Ok(new) => {
            problems.push((Source::Config, Vec::new()));
            if cx.try_global::<Config>() != Some(&new) {
                cx.set_global(new);
                editor::lsp_config_changed(cx);
                changed = true;
            }
        }
        Err(err) => problems.push((Source::Config, vec![format!("config.toml {err}")])),
    }

    let name = cx
        .try_global::<Config>()
        .map_or_else(|| theme::DEFAULT_THEME.to_string(), |c| c.theme.clone());
    match Theme::load(&name) {
        Ok(new) => {
            problems.push((Source::Theme, Vec::new()));
            if cx.try_global::<Theme>() != Some(&new) {
                cx.set_global(new);
                changed = true;
            }
        }
        Err(err) => problems.push((Source::Theme, vec![err])),
    }

    let keymap_text = read(keymap::path()).unwrap_or_default();
    match keymap::parse(&keymap_text) {
        Ok((entries, mut bad)) => {
            let current = hub(cx).and_then(|h| h.read(cx).entries.clone());
            // applying is cheap, so it also runs when nothing changed to keep the problems
            bad.extend(keymap::apply(&entries, cx));
            if current.as_ref() != Some(&entries) {
                if let Some(hub) = hub(cx) {
                    hub.update(cx, |hub, _| hub.entries = Some(entries));
                }
                changed = true;
            }
            problems.push((Source::Keymap, bad));
        }
        Err(err) => problems.push((Source::Keymap, vec![err])),
    }

    if let Some(hub) = hub(cx) {
        hub.update(cx, |hub, cx| {
            for (source, messages) in problems {
                hub.set(source, messages, cx);
            }
        });
    }
    if changed {
        cx.refresh_windows();
    }
}

// writes one setting into config.toml and applies it right away
pub fn set_setting(key: &[&str], setting: &theme::Setting, cx: &mut App) -> Result<(), String> {
    let path = Config::path().ok_or("no home directory")?;
    theme::set_config_value(&path, key, setting)?;
    reload(cx);
    Ok(())
}

// does nothing when the file already exists
pub fn create_with(path: &Path, content: &str) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, content)
}

#[cfg(test)]
mod override_tests {
    use super::*;

    #[test]
    fn overrides_win_and_tables_merge() {
        let mut base: toml::Table = "font_size = 13.0\ntheme = \"a\"\n[lsp.rust]\nenabled = true\n"
            .parse()
            .unwrap();
        let over: toml::Table = "font_size = 16.0\n[lsp.rust]\nformat_on_save = false\n"
            .parse()
            .unwrap();
        merge_tables(&mut base, &over);
        assert_eq!(base["font_size"].as_float(), Some(16.0));
        assert_eq!(base["theme"].as_str(), Some("a"));
        assert_eq!(base["lsp"]["rust"]["enabled"].as_bool(), Some(true));
        assert_eq!(base["lsp"]["rust"]["format_on_save"].as_bool(), Some(false));
    }
}

// tests that point HOME somewhere else take this so they do not race each other
#[cfg(test)]
pub static HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::fs;

    fn problems(cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            hub(cx)
                .unwrap()
                .read(cx)
                .problems()
                .map(str::to_string)
                .collect()
        })
    }

    #[gpui::test]
    fn files_apply_live_and_broken_ones_keep_the_previous_state(cx: &mut TestAppContext) {
        let _guard = HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("neu-reload-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let dir = home.join(".config/neutronium");
        fs::create_dir_all(dir.join("themes")).unwrap();
        unsafe { std::env::set_var("HOME", &home) };

        cx.update(|cx| {
            cx.set_global(Config::default());
            cx.set_global(Theme::catppuccin_mocha());
            keymap::snapshot_defaults(cx);
            let hub = cx.new(|_| Hub::default());
            cx.set_global(HubHandle(hub));
            reload(cx);
        });
        assert!(problems(cx).is_empty());

        // theme and sizes follow the file
        fs::write(
            dir.join("config.toml"),
            "font_size = 20.0\ntheme = \"catppuccin-latte\"\n",
        )
        .unwrap();
        cx.update(reload);
        cx.update(|cx| {
            assert_eq!(cx.global::<Config>().font_size, 20.0);
            assert_eq!(
                cx.global::<Theme>().bg,
                Theme::by_name("catppuccin-latte").bg
            );
        });

        // a file theme, then a typo in the config keeps what was applied
        fs::write(dir.join("themes/mine.toml"), "bg = \"#010203\"\n").unwrap();
        fs::write(
            dir.join("config.toml"),
            "theme = \"mine\"\nfont_size = 20.0\n",
        )
        .unwrap();
        cx.update(reload);
        cx.update(|cx| {
            assert_eq!(
                cx.global::<Theme>().bg,
                theme::parse_color("#010203").unwrap()
            )
        });
        fs::write(
            dir.join("config.toml"),
            "theme = \"mine\"\nfont_size = \"big\"\n",
        )
        .unwrap();
        cx.update(reload);
        cx.update(|cx| assert_eq!(cx.global::<Config>().font_size, 20.0));
        let shown = problems(cx);
        assert_eq!(shown.len(), 1);
        assert!(shown[0].starts_with("config.toml line 2"), "{shown:?}");
        // fixing the file clears the notice
        fs::write(
            dir.join("config.toml"),
            "theme = \"mine\"\nfont_size = 14.0\n",
        )
        .unwrap();
        cx.update(reload);
        assert!(problems(cx).is_empty());

        // an unknown theme or a broken theme file is reported, the theme stays
        fs::write(dir.join("config.toml"), "theme = \"nope\"\n").unwrap();
        cx.update(reload);
        assert_eq!(problems(cx), ["theme \"nope\" not found"]);
        cx.update(|cx| {
            assert_eq!(
                cx.global::<Theme>().bg,
                theme::parse_color("#010203").unwrap()
            )
        });
        fs::write(dir.join("config.toml"), "theme = \"mine\"\n").unwrap();
        fs::write(dir.join("themes/mine.toml"), "bg = \n").unwrap();
        cx.update(reload);
        assert!(problems(cx)[0].starts_with("theme mine.toml line 1"));
        fs::write(dir.join("themes/mine.toml"), "bg = \"#040506\"\n").unwrap();
        cx.update(reload);
        assert!(problems(cx).is_empty());
        cx.update(|cx| {
            assert_eq!(
                cx.global::<Theme>().bg,
                theme::parse_color("#040506").unwrap()
            )
        });

        // the keymap: bad entries are reported, good ones apply, a broken file is kept out
        fs::write(
            dir.join("keymap.toml"),
            "[[bindings]]\nkey = \"cmd-alt-j\"\naction = \"editor::ToggleSoftWrap\"\n\n[[bindings]]\nkey = \"cmd-alt-k\"\naction = \"editor::Nope\"\n",
        )
        .unwrap();
        cx.update(reload);
        assert_eq!(problems(cx).len(), 1);
        assert!(problems(cx)[0].starts_with("keymap.toml line 5: unknown action"));
        cx.update(|cx| {
            let keymap = cx.key_bindings();
            let bound = keymap.borrow().bindings().any(|b| {
                b.action().name() == "editor::ToggleSoftWrap"
                    && b.keystrokes()
                        .iter()
                        .any(|k| k.inner().unparse() == "alt-cmd-j")
            });
            assert!(bound);
        });
        fs::write(dir.join("keymap.toml"), "[[bindings]\n").unwrap();
        cx.update(reload);
        assert!(problems(cx)[0].starts_with("keymap.toml line 1"));
        fs::write(dir.join("keymap.toml"), "").unwrap();
        cx.update(reload);
        assert!(problems(cx).is_empty());

        // a setting written from the UI keeps comments and applies at once
        fs::write(dir.join("config.toml"), "# mine\ntheme = \"mine\" # look\n").unwrap();
        cx.update(reload);
        cx.update(|cx| set_setting(&["soft_wrap"], &theme::Setting::Bool(true), cx).unwrap());
        let text = fs::read_to_string(dir.join("config.toml")).unwrap();
        assert!(
            text.contains("# mine") && text.contains("# look") && text.contains("soft_wrap = true")
        );
        cx.update(|cx| assert!(cx.global::<Config>().soft_wrap));

        let _ = fs::remove_dir_all(&home);
    }
}
