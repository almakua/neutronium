mod keymap;
mod logo;
mod reload;
mod root;
mod routing;
mod session;
mod settings;
mod state;
mod status;
mod testdiag;
mod tests_panel;
mod tether;
mod windows;

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

use futures::{StreamExt, channel::mpsc::unbounded};
use gpui::{
    Action, App, Application, Bounds, Global, KeyBinding, TitlebarOptions, WindowBounds,
    WindowHandle, WindowOptions, actions, point, prelude::*, px, size,
};
use ipc::{Acquired, Mode, PathSpec, Request, Response};
use root::Root;
use routing::{Decision, WindowInfo};
use state::State;
use theme::{Config, Theme};
use windows::WindowTarget;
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
        CloseWindow,
        NextWindow,
        PreviousWindow,
        OpenRecent,
        AddFolderToWorkspace,
        RemoveFolderFromWorkspace,
        SaveWorkspaceAs,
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

// the Window menu entry for the window at an index, hidden from the palette
#[derive(Clone, PartialEq, Action)]
#[action(namespace = menu, no_json)]
pub struct ActivateWindow(pub usize);

// how new windows get their empty editor
struct AppFactory(ItemFactory);

impl Global for AppFactory {}

// set once the app starts to quit, so closing windows is not taken for the user's choice
static QUITTING: AtomicBool = AtomicBool::new(false);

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
                add: false,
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
            add: false,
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
        cx.set_global(AppFactory(factory.clone()));

        // a window without a root, the app stays alive while any window remains
        let new_window_factory = factory.clone();
        cx.on_action(move |_: &NewWindow, cx| {
            open_window(
                cx,
                WindowTarget::default(),
                Vec::new(),
                None,
                new_window_factory.clone(),
            );
        });
        cx.on_action(|_: &NextWindow, cx| windows::cycle(1, cx));
        cx.on_action(|_: &PreviousWindow, cx| windows::cycle(-1, cx));
        cx.on_action(|action: &ActivateWindow, cx| {
            if let Some(window) = windows::root_windows(cx).get(action.0).copied() {
                windows::activate(window, cx);
            }
        });
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            } else {
                windows::changed(cx);
            }
        })
        .detach();
        let quit_socket = socket.clone();
        cx.on_app_quit(move |cx| {
            // windows are still alive here, so their sessions and places can be written
            windows::save_windows(cx);
            QUITTING.store(true, Ordering::Relaxed);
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
        windows::refresh_menu(cx);

        let (target, files) = split_args(specs);
        let had_args = !target.is_empty() || !files.is_empty();
        if had_args {
            // the root of a lone file is the repository around it
            let target = if target.roots.is_empty()
                && let Some(root) = files
                    .first()
                    .and_then(|f| state::root_for_file(Path::new(&f.path)))
            {
                WindowTarget::folder(root)
            } else {
                target
            };
            open_window(cx, target, files, None, factory.clone());
        } else if !restore_windows(cx, &factory) {
            open_window(
                cx,
                WindowTarget::default(),
                Vec::new(),
                None,
                factory.clone(),
            );
        }
        cx.spawn(async move |cx| {
            let mut rx = rx;
            while let Some(message) = rx.next().await {
                cx.update(|cx| route(message, &factory, cx)).ok();
            }
        })
        .detach();
        cx.activate(true);
    });
}

// reopens the windows saved at the last quit, true when there was any
fn restore_windows(cx: &mut App, factory: &ItemFactory) -> bool {
    let saved = state::restorable(&state::current(cx).windows);
    let mut opened = false;
    for window in saved {
        let target = match &window.workspace {
            Some(file) if file.is_file() => match WindowTarget::from_workspace_file(file) {
                Ok(target) => target,
                Err(err) => {
                    eprintln!("{err}");
                    WindowTarget::folders(window.roots.clone())
                }
            },
            _ => WindowTarget::folders(
                window
                    .roots
                    .iter()
                    .filter(|r| r.is_dir())
                    .cloned()
                    .collect(),
            ),
        };
        open_window(cx, target, Vec::new(), Some(&window), factory.clone());
        opened = true;
    }
    opened
}

// opens a folder or workspace file from a list: the window showing it, else a new one
pub fn open_path_in_window(path: &Path, cx: &mut App) {
    let Some(factory) = cx.try_global::<AppFactory>().map(|f| f.0.clone()) else {
        return;
    };
    let paths = [path.to_path_buf()];
    let infos = window_infos(None, cx);
    match routing::decide(&infos.1, &paths, false) {
        Decision::Window(ix) => windows::activate(infos.0[ix], cx),
        Decision::New(target) => {
            open_window(cx, target, Vec::new(), None, factory);
        }
        Decision::Error(err) => eprintln!("{err}"),
    }
}

fn open_window(
    cx: &mut App,
    target: WindowTarget,
    files: Vec<PathSpec>,
    saved: Option<&state::SavedWindow>,
    factory: ItemFactory,
) -> WindowHandle<Root> {
    let default = || {
        let mut bounds = Bounds::centered(None, size(px(1200.), px(780.)), cx);
        // cascade so a new window does not hide the previous one
        let offset = px(26.) * cx.windows().len() as f32;
        bounds.origin += point(offset, offset);
        bounds
    };
    let remembered = saved
        .and_then(|w| w.bounds.map(|b| (b, w.fullscreen)))
        .filter(|(b, _)| b.width >= 320. && b.height >= 240.);
    let window_bounds = match remembered {
        Some((b, fullscreen)) => {
            let bounds = Bounds {
                origin: point(px(b.x), px(b.y)),
                size: size(px(b.width), px(b.height)),
            };
            if fullscreen {
                WindowBounds::Fullscreen(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            }
        }
        None => WindowBounds::Windowed(default()),
    };
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar: Some(TitlebarOptions {
            title: Some("Neutronium".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.), px(14.))),
        }),
        ..Default::default()
    };
    let handle = cx
        .open_window(options, move |window, cx| {
            cx.new(|cx| Root::new(target, files, factory.clone(), window, cx))
        })
        .unwrap();
    cx.defer(windows::changed);
    handle
}

// what the router needs to know about each window, with the handles in the same order
fn window_infos(origin: Option<u64>, cx: &mut App) -> (Vec<WindowHandle<Root>>, Vec<WindowInfo>) {
    let handles = windows::root_windows(cx);
    let active = cx.active_window().map(|w| w.window_id());
    let infos = handles
        .iter()
        .map(|w| {
            w.update(cx, |root, _, cx| WindowInfo {
                roots: root.roots().to_vec(),
                workspace_file: root.workspace_file().map(Path::to_path_buf),
                has_origin: origin.is_some_and(|id| root.has_origin(id, cx)),
                active: Some(w.window_id()) == active,
            })
            .unwrap_or_default()
        })
        .collect();
    (handles, infos)
}

// hands a request to the window it belongs to, a new one when none does
fn route(message: IpcMessage, factory: &ItemFactory, cx: &mut App) {
    let Request::Open {
        paths, origin, add, ..
    } = &message.request;
    let origin: Option<u64> = origin.as_deref().and_then(|id| id.parse().ok());
    let add = *add;
    let list: Vec<PathBuf> = paths.iter().map(|p| PathBuf::from(&p.path)).collect();
    let (handles, infos) = window_infos(origin, cx);
    let target = match routing::decide(&infos, &list, add) {
        Decision::Window(ix) => handles[ix],
        Decision::New(target) => open_window(cx, target, Vec::new(), None, factory.clone()),
        Decision::Error(err) => {
            let _ = message.reply.send(Response::error(err));
            return;
        }
    };
    let handled = target.update(cx, |root, window, cx| root.handle_ipc(message, window, cx));
    if handled.is_err() {
        eprintln!("cannot reach the window for a request");
    }
}

// a workspace file or the folders become the window, the rest are files
fn split_args(specs: Vec<PathSpec>) -> (WindowTarget, Vec<PathSpec>) {
    let mut folders = Vec::new();
    let mut workspace = None;
    let mut files = Vec::new();
    for spec in specs {
        let path = PathBuf::from(&spec.path);
        if workspace.is_none() && roots::is_workspace_file(&path) && path.is_file() {
            workspace = Some(path);
        } else if path.is_dir() {
            folders.push(path);
        } else {
            files.push(spec);
        }
    }
    let target = match workspace {
        Some(file) => WindowTarget::from_workspace_file(&file).unwrap_or_else(|err| {
            eprintln!("{err}");
            WindowTarget::folders(folders)
        }),
        None => WindowTarget::folders(folders),
    };
    (target, files)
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
        KeyBinding::new("cmd-shift-w", CloseWindow, None),
        KeyBinding::new("cmd-`", NextWindow, None),
        KeyBinding::new("cmd-shift-`", PreviousWindow, None),
        KeyBinding::new("cmd-alt-shift-o", OpenRecent, None),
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
