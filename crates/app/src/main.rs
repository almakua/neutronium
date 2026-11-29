mod keymap;
mod reload;
mod root;
mod session;
mod settings;
mod state;
mod tests_panel;

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc,
};

use futures::{StreamExt, channel::mpsc::unbounded};
use gpui::{
    App, Application, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions, WindowBounds,
    WindowHandle, WindowOptions, actions, point, prelude::*, px, size,
};
use ipc::{Acquired, Mode, PathSpec, Request, Response};
use root::Root;
use state::State;
use theme::{Config, Theme};
use workspace::{
    ActivateTab, CloseTab, FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, ItemFactory,
    NewFile, NextTab, PrevTab, SplitDown, SplitRight,
};

actions!(
    app,
    [
        Quit,
        OpenFile,
        OpenFolder,
        ToggleSidebar,
        ToggleSidebarPosition,
        FocusFiles,
        FocusGit,
        FindFiles,
        FindInFiles,
        CommandPalette,
        GoToLine,
        ShowHistory,
        FileHistory,
        NewWindow,
        NewTerminal,
        NewTerminalTab,
        OpenSettings,
        OpenKeymapFile,
        OpenConfigFile,
        SelectTheme,
        RunTask,
        RerunTask,
        StopTask,
        RunTestAtCursor,
        RunTestsInFile,
        RunAllTests,
        RerunTests,
        ShowTests
    ]
);

// a request from the socket and the channel its reply goes back through
pub struct IpcMessage {
    pub request: Request,
    pub reply: mpsc::Sender<Response>,
}

fn main() {
    let cwd = std::env::current_dir().unwrap_or_default();
    let specs: Vec<PathSpec> = std::env::args()
        .skip(1)
        .map(|arg| PathSpec::from_arg(&arg, &cwd))
        .collect();

    // single instance: hand the arguments to the running one and leave
    let socket = ipc::socket_path();
    let listener = match ipc::acquire(&socket) {
        Ok(Acquired::Listener(listener)) => Some(listener),
        Ok(Acquired::InUse) => {
            let request = Request::Open {
                paths: specs,
                mode: Mode::Tab,
                origin: None,
                wait: false,
            };
            match ipc::send(&socket, &request) {
                Ok(reply) if reply.ok => return,
                Ok(reply) => eprintln!("{}", reply.error.unwrap_or_default()),
                Err(err) => eprintln!("cannot reach the running instance: {err}"),
            }
            std::process::exit(1);
        }
        Err(err) => {
            eprintln!("ipc disabled: {err}");
            None
        }
    };

    let (tx, rx) = unbounded::<IpcMessage>();
    let url_tx = tx.clone();
    if let Some(listener) = listener {
        ipc::serve(listener, move |request| {
            let (reply, answer) = mpsc::channel();
            if tx.unbounded_send(IpcMessage { request, reply }).is_err() {
                return Response::error("neutronium is closing");
            }
            answer
                .recv()
                .unwrap_or_else(|_| Response::error("neutronium is closing"))
        });
    }

    let app = Application::new().with_assets(files::Assets);
    // files opened from Finder
    app.on_open_urls(move |urls| {
        let paths: Vec<PathSpec> = urls
            .iter()
            .filter_map(|url| file_url_path(url))
            .map(|path| PathSpec::from_arg(&path, Path::new("/")))
            .collect();
        if paths.is_empty() {
            return;
        }
        let (reply, _answer) = mpsc::channel();
        let request = Request::Open {
            paths,
            mode: Mode::Tab,
            origin: None,
            wait: false,
        };
        let _ = url_tx.unbounded_send(IpcMessage { request, reply });
    });
    app.run(move |cx: &mut App| {
        theme::fonts::init(cx);
        let config = Config::load();
        cx.set_global(State::load());
        cx.set_global(Theme::by_name(&config.theme));
        cx.set_global(config);
        editor::init(cx);
        editor::init_lsp(cx);
        files::init(cx);
        git_ui::init(cx);
        search_ui::init(cx);
        bind_keys(cx);
        // after the app keys, so its cmd-k wins over the cmd-k chords
        terminal::init(cx);
        // every binding is registered, so this is the table user entries merge over
        keymap::snapshot_defaults(cx);
        reload::start(cx);
        let factory: ItemFactory = Rc::new(|_, cx| Box::new(editor::Editor::empty(cx)));

        // a window without a root, the app stays alive while any window remains
        let new_window_factory = factory.clone();
        cx.on_action(move |_: &NewWindow, cx| {
            open_window(cx, None, Vec::new(), new_window_factory.clone());
        });
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let quit_socket = socket.clone();
        cx.on_app_quit(move |cx| {
            // windows are still alive here, so their sessions can be written
            for window in cx.windows() {
                if let Some(window) = window.downcast::<Root>() {
                    window
                        .update(cx, |root, _, cx| root.save_session_now(cx))
                        .ok();
                }
            }
            let _ = std::fs::remove_file(&quit_socket);
            async {}
        })
        .detach();
        cx.set_menus(vec![Menu {
            name: "Neutronium".into(),
            items: vec![
                MenuItem::action("New Window", NewWindow),
                MenuItem::action("Settings...", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit Neutronium", Quit),
            ],
        }]);

        let (folder, files) = split_args(specs);
        let had_args = folder.is_some() || !files.is_empty();
        let folder = folder
            .or_else(|| {
                files
                    .first()
                    .and_then(|f| state::root_for_file(Path::new(&f.path)))
            })
            .or_else(|| {
                // no arguments: come back to the last root if it still exists
                state::current(cx)
                    .last_root
                    .filter(|root| !had_args && root.is_dir())
            });
        let first = open_window(cx, folder, files, factory.clone());
        cx.spawn(async move |cx| {
            let mut rx = rx;
            while let Some(message) = rx.next().await {
                cx.update(|cx| route(message, &factory, cx)).ok();
            }
        })
        .detach();
        let _ = first;
        cx.activate(true);
    });
}

fn open_window(
    cx: &mut App,
    folder: Option<PathBuf>,
    files: Vec<PathSpec>,
    factory: ItemFactory,
) -> WindowHandle<Root> {
    let mut bounds = Bounds::centered(None, size(px(1200.), px(780.)), cx);
    // cascade so a new window does not hide the previous one
    let offset = px(26.) * cx.windows().len() as f32;
    bounds.origin += point(offset, offset);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Neutronium".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.), px(14.))),
        }),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| Root::new(folder, files, factory.clone(), window, cx))
    })
    .unwrap()
}

// picks the window a request belongs to: the one holding the origin terminal, the one
// showing the folder, else the active one. A folder nobody shows gets a new window
fn route(message: IpcMessage, factory: &ItemFactory, cx: &mut App) {
    let Request::Open { paths, origin, .. } = &message.request;
    let origin: Option<u64> = origin.as_deref().and_then(|id| id.parse().ok());
    let dir = paths
        .iter()
        .map(|p| PathBuf::from(&p.path))
        .find(|p| p.is_dir())
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p));
    let windows: Vec<WindowHandle<Root>> = cx
        .windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Root>())
        .collect();

    let mut target = origin.and_then(|id| {
        windows
            .iter()
            .find(|w| {
                w.update(cx, |root, _, cx| root.has_origin(id, cx))
                    .unwrap_or(false)
            })
            .copied()
    });
    if target.is_none() {
        target = match &dir {
            Some(dir) => windows
                .iter()
                .find(|w| {
                    w.update(cx, |root, _, _| root.folder() == Some(dir.as_path()))
                        .unwrap_or(false)
                })
                .copied(),
            None => cx
                .active_window()
                .and_then(|w| w.downcast::<Root>())
                .or_else(|| windows.first().copied()),
        };
    }
    let target = target.unwrap_or_else(|| open_window(cx, dir, Vec::new(), factory.clone()));
    let handled = target.update(cx, |root, window, cx| root.handle_ipc(message, window, cx));
    if handled.is_err() {
        eprintln!("cannot reach the window for a request");
    }
}

// the first directory becomes the folder, the rest are files
fn split_args(specs: Vec<PathSpec>) -> (Option<PathBuf>, Vec<PathSpec>) {
    let mut folder = None;
    let mut files = Vec::new();
    for spec in specs {
        if folder.is_none() && Path::new(&spec.path).is_dir() {
            folder = Some(PathBuf::from(&spec.path));
        } else {
            files.push(spec);
        }
    }
    (folder, files)
}

// `file:///a%20b/c.rs` as `/a b/c.rs`, other schemes are not files
fn file_url_path(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    let path = rest.find('/').map_or(rest, |ix| &rest[ix..]);
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (
            bytes[i],
            bytes.get(i + 1).and_then(|b| hex(*b)),
            bytes.get(i + 2).and_then(|b| hex(*b)),
        ) {
            (b'%', Some(hi), Some(lo)) => {
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-k cmd-t", SelectTheme, None),
        KeyBinding::new("cmd-o", OpenFile, None),
        KeyBinding::new("cmd-shift-o", OpenFolder, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-alt-b", ToggleSidebarPosition, None),
        KeyBinding::new("cmd-shift-e", FocusFiles, None),
        KeyBinding::new("cmd-shift-g", FocusGit, None),
        KeyBinding::new("cmd-shift-h", ShowHistory, None),
        KeyBinding::new("cmd-p", FindFiles, None),
        KeyBinding::new("cmd-shift-f", FindInFiles, None),
        KeyBinding::new("cmd-shift-p", CommandPalette, None),
        // ctrl-g is the terminal bell, so it only applies in editors
        KeyBinding::new("ctrl-g", GoToLine, Some("Editor")),
        KeyBinding::new("cmd-alt-h", FileHistory, None),
        KeyBinding::new("cmd-n", NewWindow, None),
        KeyBinding::new("cmd-t", NewFile, None),
        KeyBinding::new("cmd-shift-r", RunTask, None),
        KeyBinding::new("cmd-alt-r", RerunTask, None),
        KeyBinding::new("cmd-alt-t", RunTestAtCursor, None),
        KeyBinding::new("cmd-alt-shift-t", RerunTests, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("ctrl-`", NewTerminal, None),
        KeyBinding::new("cmd-shift-t", NewTerminalTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("cmd-shift-]", NextTab, None),
        KeyBinding::new("cmd-shift-[", PrevTab, None),
        KeyBinding::new("cmd-\\", SplitRight, None),
        KeyBinding::new("cmd-shift-\\", SplitDown, None),
        KeyBinding::new("cmd-alt-left", FocusPaneLeft, None),
        KeyBinding::new("cmd-alt-right", FocusPaneRight, None),
        KeyBinding::new("cmd-alt-up", FocusPaneUp, None),
        KeyBinding::new("cmd-alt-down", FocusPaneDown, None),
    ]);
    cx.bind_keys((1..=9).map(|n| KeyBinding::new(&format!("cmd-{n}"), ActivateTab(n - 1), None)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_become_paths() {
        assert_eq!(file_url_path("file:///a/b.rs").as_deref(), Some("/a/b.rs"));
        assert_eq!(
            file_url_path("file:///a%20b/%C3%A8.rs").as_deref(),
            Some("/a b/\u{e8}.rs")
        );
        assert_eq!(file_url_path("file://localhost/x").as_deref(), Some("/x"));
        assert_eq!(file_url_path("https://x.org/a"), None);
    }
}
