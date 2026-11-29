use std::time::Duration;

use editor::{LineInput, LineInputEvent};
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, prelude::*, px,
};
use theme::{Config, Setting, SidebarPosition, Theme};
use workspace::Item;

use crate::reload;

pub enum SettingsEvent {
    OpenConfigFile,
    // the sidebar side was picked here, so a toggled side saved in state.json must give way
    SidebarPosition(SidebarPosition),
}

impl EventEmitter<SettingsEvent> for SettingsView {}

// a text setting that is written a moment after typing stops
struct TextField {
    key: &'static str,
    input: Entity<LineInput>,
    committed: String,
    task: Option<Task<()>>,
    _subscription: Subscription,
}

pub struct SettingsView {
    focus: FocusHandle,
    // the dropdown that is open
    open: Option<&'static str>,
    fields: Vec<TextField>,
    error: Option<SharedString>,
    _config: Subscription,
}

// languages with a format on save switch, by the key used in `[lsp.<key>]`
const FORMAT_LANGUAGES: [(&str, &str); 8] = [
    ("rust", "Rust"),
    ("go", "Go"),
    ("python", "Python"),
    ("typescript", "TypeScript and JavaScript"),
    ("bash", "Bash"),
    ("toml", "TOML"),
    ("json", "JSON"),
    ("markdown", "Markdown"),
];

const LABEL_WIDTH: f32 = 230.;

// a number setting with minus and plus buttons
struct Stepper {
    id: &'static str,
    key: &'static [&'static str],
    value: f32,
    step: f32,
    range: (f32, f32),
    integer: bool,
}

fn text_value(config: &Config, key: &str) -> String {
    match key {
        "ui_font_family" => config.ui_font_family.clone().unwrap_or_default(),
        "font_family" => config.font_family.clone(),
        "terminal_font_family" => config.terminal_font_family.clone().unwrap_or_default(),
        "terminal_shell" => config.terminal_shell.clone().unwrap_or_default(),
        _ => String::new(),
    }
}

// rust and go format on save unless configured otherwise
fn format_on_save(config: &Config, key: &str) -> bool {
    config
        .lsp
        .get(key)
        .and_then(|l| l.format_on_save)
        .unwrap_or(matches!(key, "rust" | "go"))
}

impl SettingsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let config = cx.try_global::<Config>().cloned().unwrap_or_default();
        let mut fields = Vec::new();
        for (key, placeholder) in [
            ("ui_font_family", "System font"),
            ("font_family", "Menlo"),
            ("terminal_font_family", "Same as the editor"),
            ("terminal_shell", "$SHELL"),
        ] {
            let input = cx.new(|cx| {
                let mut input = LineInput::new("LineInput SettingsInput", placeholder, cx);
                input.set_width(px(260.));
                input.set_text(&text_value(&config, key), cx);
                input
            });
            let subscription = cx.subscribe(&input, move |this, _, _: &LineInputEvent, cx| {
                this.field_changed(key, cx)
            });
            fields.push(TextField {
                key,
                input,
                committed: text_value(&config, key),
                task: None,
                _subscription: subscription,
            });
        }
        Self {
            focus: cx.focus_handle(),
            open: None,
            fields,
            error: None,
            _config: cx.observe_global::<Config>(Self::config_changed),
        }
    }

    // keeps the text fields in step with edits made in the file
    fn config_changed(&mut self, cx: &mut Context<Self>) {
        let config = cx.global::<Config>().clone();
        for field in &mut self.fields {
            let now = text_value(&config, field.key);
            if now != field.committed {
                field.committed = now.clone();
                if field.input.read(cx).text() != now {
                    field.input.update(cx, |input, cx| input.set_text(&now, cx));
                }
            }
        }
        cx.notify();
    }

    fn field_changed(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let Some(field) = self.fields.iter_mut().find(|f| f.key == key) else {
            return;
        };
        if field.input.read(cx).text() == field.committed {
            field.task = None;
            return;
        }
        field.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(700))
                .await;
            this.update(cx, |this, cx| this.commit_field(key, cx)).ok();
        }));
    }

    fn commit_field(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let Some(field) = self.fields.iter_mut().find(|f| f.key == key) else {
            return;
        };
        let text = field.input.read(cx).text().trim().to_string();
        field.committed = text.clone();
        field.task = None;
        // the editor font always has a value, the others fall back when emptied
        let setting = if text.is_empty() && key != "font_family" {
            Setting::Unset
        } else if text.is_empty() {
            return;
        } else {
            Setting::Str(text)
        };
        self.write(&[key], setting, cx);
    }

    fn write(&mut self, key: &[&str], setting: Setting, cx: &mut Context<Self>) {
        self.error = reload::set_setting(key, &setting, cx)
            .err()
            .map(|err| format!("Cannot save the setting: {err}").into());
        cx.notify();
    }

    fn section(&self, title: &'static str, theme: &Theme, rows: Vec<AnyElement>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .pb_1()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.accent)
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.surface0)
                    .bg(theme.mantle)
                    .children(rows),
            )
            .into_any_element()
    }

    fn row(label: &str, hint: Option<&str>, control: AnyElement, theme: &Theme) -> AnyElement {
        div()
            .flex()
            .items_start()
            .justify_between()
            .gap_4()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(theme.surface0)
            .child(
                div()
                    .w(px(LABEL_WIDTH))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.fg)
                            .child(label.to_string()),
                    )
                    .children(hint.map(|hint| {
                        div()
                            .text_xs()
                            .text_color(theme.muted_fg)
                            .child(hint.to_string())
                    })),
            )
            .child(div().flex_1().flex().justify_end().child(control))
            .into_any_element()
    }

    fn toggle(
        &self,
        id: &'static str,
        key: &'static [&'static str],
        on: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (track, knob) = if on {
            (theme.accent, theme.bg)
        } else {
            (theme.hover, theme.muted_fg)
        };
        div()
            .id(id)
            .cursor_pointer()
            .w(px(34.))
            .h(px(18.))
            .rounded_full()
            .bg(track)
            .border_1()
            .border_color(theme.surface0)
            .relative()
            .on_click(cx.listener(move |this, _, _, cx| this.write(key, Setting::Bool(!on), cx)))
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(if on { px(18.) } else { px(2.) })
                    .size(px(12.))
                    .rounded_full()
                    .bg(knob),
            )
            .into_any_element()
    }

    fn stepper(&self, spec: Stepper, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Stepper {
            id,
            key,
            value,
            step,
            range,
            integer,
        } = spec;
        let button = |sign: &'static str, delta: f32, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("{id}{sign}")))
                .cursor_pointer()
                .size(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .border_color(theme.surface0)
                .text_color(theme.fg)
                .hover(|s| s.bg(theme.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let next = (value + delta).clamp(range.0, range.1);
                    let setting = if integer {
                        Setting::Int(next.round() as i64)
                    } else {
                        Setting::Float(f64::from((next * 100.).round() / 100.))
                    };
                    this.write(key, setting, cx);
                }))
                .child(sign)
        };
        let shown = if integer {
            format!("{}", value.round() as i64)
        } else {
            format!("{value}")
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(button("\u{2212}", -step, cx))
            .child(
                div()
                    .min_w(px(48.))
                    .text_center()
                    .text_sm()
                    .text_color(theme.fg)
                    .child(shown),
            )
            .child(button("+", step, cx))
            .into_any_element()
    }

    // a dropdown that opens inline below its button
    fn select(
        &self,
        id: &'static str,
        current: &str,
        options: Vec<(String, String)>,
        on_pick: impl Fn(&mut Self, &str, &mut Context<Self>) + Clone + 'static,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = options
            .iter()
            .find(|(value, _)| value == current)
            .map_or(current.to_string(), |(_, label)| label.clone());
        let open = self.open == Some(id);
        let list = options.into_iter().enumerate().map(|(ix, (value, label))| {
            let selected = value == current;
            let on_pick = on_pick.clone();
            div()
                .id(SharedString::from(format!("{id}-{ix}")))
                .cursor_pointer()
                .px_2()
                .py_1()
                .rounded(px(3.))
                .text_sm()
                .text_color(if selected { theme.accent } else { theme.fg })
                .hover(|s| s.bg(theme.hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open = None;
                    on_pick(this, &value, cx);
                }))
                .child(label)
        });
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(
                div()
                    .id(SharedString::from(format!("select-{id}")))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .min_w(px(180.))
                    .justify_between()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(theme.surface0)
                    .text_sm()
                    .text_color(theme.fg)
                    .hover(|s| s.bg(theme.hover))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open = if this.open == Some(id) {
                            None
                        } else {
                            Some(id)
                        };
                        cx.notify();
                    }))
                    .child(label)
                    .child(div().text_color(theme.muted_fg).child(if open {
                        "\u{25b4}"
                    } else {
                        "\u{25be}"
                    })),
            )
            .when(open, |d| {
                d.child(
                    div()
                        .min_w(px(180.))
                        .p_1()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(theme.surface0)
                        .bg(theme.mantle)
                        .children(list),
                )
            })
            .into_any_element()
    }

    fn text(&self, key: &'static str) -> AnyElement {
        match self.fields.iter().find(|f| f.key == key) {
            Some(field) => div().child(field.input.clone()).into_any_element(),
            None => div().into_any_element(),
        }
    }
}

impl Item for SettingsView {
    fn title(&self, _: &App) -> SharedString {
        "Settings".into()
    }

    fn view_key(&self) -> Option<String> {
        Some("settings".into())
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.global::<Theme>().clone();
        let config = cx.try_global::<Config>().cloned().unwrap_or_default();
        let t = &theme;

        let themes: Vec<(String, String)> = Theme::names()
            .into_iter()
            .map(|name| {
                let label = Theme::label(&name);
                (name, label)
            })
            .collect();
        let appearance = vec![
            Self::row(
                "Color theme",
                None,
                self.select(
                    "theme",
                    &config.theme,
                    themes,
                    |this, value, cx| this.write(&["theme"], Setting::Str(value.to_string()), cx),
                    t,
                    cx,
                ),
                t,
            ),
            Self::row(
                "Interface font",
                Some("Empty uses the system font"),
                self.text("ui_font_family"),
                t,
            ),
            Self::row("Editor font", None, self.text("font_family"), t),
            Self::row(
                "Editor font size",
                None,
                self.stepper(
                    Stepper {
                        id: "font-size",
                        key: &["font_size"],
                        value: config.font_size,
                        step: 1.,
                        range: (8., 40.),
                        integer: false,
                    },
                    t,
                    cx,
                ),
                t,
            ),
            Self::row(
                "Terminal font",
                Some("Empty uses the editor font"),
                self.text("terminal_font_family"),
                t,
            ),
            Self::row(
                "Terminal font size",
                None,
                self.stepper(
                    Stepper {
                        id: "terminal-font-size",
                        key: &["terminal_font_size"],
                        value: config.terminal_font_size.unwrap_or(config.font_size),
                        step: 1.,
                        range: (8., 40.),
                        integer: false,
                    },
                    t,
                    cx,
                ),
                t,
            ),
        ];

        let mut editor_rows = vec![
            Self::row(
                "Soft wrap",
                Some("New and open editors, alt+z toggles one"),
                self.toggle("soft-wrap", &["soft_wrap"], config.soft_wrap, t, cx),
                t,
            ),
            Self::row(
                "Inlay hints",
                Some("Type and parameter hints from language servers"),
                self.toggle("inlay", &["inlay_hints"], config.inlay_hints, t, cx),
                t,
            ),
            Self::row(
                "Vim mode",
                Some("Modal editing in editors, see Vim Cheat Sheet in the command palette"),
                self.toggle("vim", &["vim_mode"], config.vim_mode, t, cx),
                t,
            ),
            Self::row(
                "Vim system clipboard",
                Some("Yank and paste use the system clipboard by default"),
                self.toggle(
                    "vim-clip",
                    &["vim_use_system_clipboard"],
                    config.vim_use_system_clipboard,
                    t,
                    cx,
                ),
                t,
            ),
            Self::row(
                "Follow active file",
                Some("Reveal the focused file in the sidebar"),
                self.toggle(
                    "follow",
                    &["follow_active_file"],
                    config.follow_active_file,
                    t,
                    cx,
                ),
                t,
            ),
        ];
        for (ix, (key, name)) in FORMAT_LANGUAGES.iter().enumerate() {
            let id: &'static str = [
                "fmt-rust",
                "fmt-go",
                "fmt-python",
                "fmt-ts",
                "fmt-bash",
                "fmt-toml",
                "fmt-json",
                "fmt-md",
            ][ix];
            let path: &'static [&'static str] = match *key {
                "rust" => &["lsp", "rust", "format_on_save"],
                "go" => &["lsp", "go", "format_on_save"],
                "python" => &["lsp", "python", "format_on_save"],
                "typescript" => &["lsp", "typescript", "format_on_save"],
                "bash" => &["lsp", "bash", "format_on_save"],
                "toml" => &["lsp", "toml", "format_on_save"],
                "json" => &["lsp", "json", "format_on_save"],
                _ => &["lsp", "markdown", "format_on_save"],
            };
            editor_rows.push(Self::row(
                &format!("Format {name} on save"),
                None,
                self.toggle(id, path, format_on_save(&config, key), t, cx),
                t,
            ));
        }

        let terminal = vec![
            Self::row(
                "Scrollback lines",
                Some("Applies to new terminals"),
                self.stepper(
                    Stepper {
                        id: "scrollback",
                        key: &["terminal_scrollback"],
                        value: config.terminal_scrollback as f32,
                        step: 1000.,
                        range: (0., 100_000.),
                        integer: true,
                    },
                    t,
                    cx,
                ),
                t,
            ),
            Self::row(
                "Shell",
                Some("Applies to new terminals, empty uses $SHELL"),
                self.text("terminal_shell"),
                t,
            ),
        ];
        let git = vec![Self::row(
            "Auto fetch",
            Some("Every 10 minutes while the window is active"),
            self.toggle(
                "auto-fetch",
                &["git_auto_fetch"],
                config.git_auto_fetch,
                t,
                cx,
            ),
            t,
        )];
        let position = if config.sidebar_position == SidebarPosition::Right {
            "right"
        } else {
            "left"
        };
        let layout = vec![Self::row(
            "Sidebar position",
            None,
            self.select(
                "sidebar",
                position,
                vec![
                    ("left".into(), "Left".into()),
                    ("right".into(), "Right".into()),
                ],
                |this, value, cx| {
                    let side = if value == "right" {
                        SidebarPosition::Right
                    } else {
                        SidebarPosition::Left
                    };
                    this.write(&["sidebar_position"], Setting::Str(value.to_string()), cx);
                    cx.emit(SettingsEvent::SidebarPosition(side));
                },
                t,
                cx,
            ),
            t,
        )];
        let general = vec![Self::row(
            "Restore session",
            Some("Panes, tabs and cursors come back when a folder is opened again"),
            self.toggle(
                "restore",
                &["restore_session"],
                config.restore_session,
                t,
                cx,
            ),
            t,
        )];

        div()
            .id("settings")
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .bg(theme.mantle)
            .text_color(theme.fg)
            .child(
                div()
                    .mx_auto()
                    .max_w(px(720.))
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_xl().child("Settings"))
                            .child(
                                div()
                                    .id("open-config")
                                    .cursor_pointer()
                                    .px_3()
                                    .py_1()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(theme.surface0)
                                    .text_sm()
                                    .hover(|s| s.bg(theme.hover))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(SettingsEvent::OpenConfigFile)
                                    }))
                                    .child("Open config.toml"),
                            ),
                    )
                    .children(self.error.clone().map(|error| {
                        div().text_sm().text_color(theme.diag_error).child(error)
                    }))
                    .child(self.section("Appearance", &theme, appearance))
                    .child(self.section("Editor", &theme, editor_rows))
                    .child(self.section("Terminal", &theme, terminal))
                    .child(self.section("Git", &theme, git))
                    .child(self.section("Layout", &theme, layout))
                    .child(self.section("General", &theme, general))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_fg)
                            .child("Everything else is in config.toml, changes there apply as soon as the file is saved"),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn controls_write_to_config_toml_and_keep_comments(cx: &mut TestAppContext) {
        let _guard = reload::HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("neu-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let dir = home.join(".config/neutronium");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "# my setup\nfont_size = 13.0 # big enough\n",
        )
        .unwrap();
        unsafe { std::env::set_var("HOME", &home) };
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            cx.set_global(Config::load());
        });
        let (view, vcx) = cx.add_window_view(|_, cx| SettingsView::new(cx));
        // every section paints, also with a dropdown open
        view.update(vcx, |v, cx| {
            v.open = Some("theme");
            cx.notify();
        });
        let shown = view.clone();
        vcx.draw(
            gpui::point(px(0.), px(0.)),
            gpui::size(px(900.), px(1600.)),
            move |_, _| shown,
        );
        view.update(vcx, |v, _| v.open = None);
        view.update(vcx, |v, cx| {
            v.write(&["soft_wrap"], Setting::Bool(true), cx);
            v.write(&["font_size"], Setting::Float(15.0), cx);
            v.write(
                &["lsp", "python", "format_on_save"],
                Setting::Bool(true),
                cx,
            );
            v.write(&["terminal_scrollback"], Setting::Int(2000), cx);
            assert!(v.error.is_none());
        });
        let text = std::fs::read_to_string(dir.join("config.toml")).unwrap();
        assert!(text.starts_with("# my setup\n"), "{text}");
        assert!(text.contains("font_size = 15.0 # big enough"), "{text}");
        // the config is applied without waiting for the watcher
        let config = vcx.update(|_, cx| cx.global::<Config>().clone());
        assert!(config.soft_wrap);
        assert_eq!(config.font_size, 15.0);
        assert_eq!(config.terminal_scrollback, 2000);
        assert!(format_on_save(&config, "python") && format_on_save(&config, "rust"));
        assert!(!format_on_save(&config, "toml"));
        // the text fields follow the config, and emptying one removes the key
        view.update(vcx, |v, cx| {
            let input = v
                .fields
                .iter()
                .find(|f| f.key == "terminal_shell")
                .unwrap()
                .input
                .clone();
            input.update(cx, |i, cx| i.set_text("/bin/zsh", cx));
            v.commit_field("terminal_shell", cx);
            input.update(cx, |i, cx| i.set_text("", cx));
            v.commit_field("terminal_shell", cx);
        });
        let text = std::fs::read_to_string(dir.join("config.toml")).unwrap();
        assert!(!text.contains("terminal_shell"), "{text}");
        let _ = std::fs::remove_dir_all(&home);
    }
}
