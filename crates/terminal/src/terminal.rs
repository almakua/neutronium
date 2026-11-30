use std::{
    collections::HashMap,
    io,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use alacritty_terminal::{
    event::{Event, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{Config as TermConfig, Term, TermMode, cell::Flags, test::TermSize},
    tty,
    vte::ansi::Rgb,
};
use editor::{LineInput, LineInputEvent, SearchOptions};
use futures::{StreamExt, channel::mpsc};
use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point as GpuiPoint, ScrollWheelEvent, SharedString, Subscription, Task, Window,
    actions, px,
};
use regex::Regex;
use theme::{Config, Theme};
use workspace::{Item, ItemStatus};

use crate::{
    blockview::BlockView,
    color::indexed_rgb,
    keys::{Mods, encode_key, paste_bytes},
    links::{LinkKind, link_at},
    mouse::{self, Button, Encoding, Kind, Report},
    pty::{Proxy, ScanPty, Shared},
    search::match_ranges,
    shell,
};

actions!(terminal, [Copy, Paste, Clear, SelectAll]);

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

const MAX_MATCHES: usize = 10_000;
const FIND_REFRESH: Duration = Duration::from_millis(250);

// emitted when a file link is activated, the workspace decides where to show it
pub struct OpenPath {
    pub path: PathBuf,
    pub line: Option<usize>,
    pub col: Option<usize>,
}

impl EventEmitter<OpenPath> for Terminal {}

// a task the terminal runs in place of an interactive shell
#[derive(Clone, Debug)]
pub struct TaskSpec {
    pub label: String,
    // handed to the login shell with `-c`
    pub line: String,
    pub cwd: PathBuf,
    pub root: PathBuf,
    pub env: Vec<(String, String)>,
    pub matcher: tasks::Matcher,
}

// emitted once the process of a task is over and its output is complete
pub struct TaskFinished {
    pub spec: TaskSpec,
    pub code: i32,
    pub output: String,
}

impl EventEmitter<TaskFinished> for Terminal {}

struct TaskInfo {
    spec: TaskSpec,
    status: ItemStatus,
    // exit code seen before the output was drained
    code: Option<i32>,
}

// the pty side of a terminal: the grid, the thread feeding it and the shell process
struct Backend {
    term: Arc<FairMutex<Term<Proxy>>>,
    sender: EventLoopSender,
    shared: Arc<Shared>,
    pid: i32,
    master_fd: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Url(String),
    File {
        path: PathBuf,
        line: Option<usize>,
        col: Option<usize>,
    },
}

// the link under the pointer while cmd is held
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Hover {
    pub line: i32,
    pub cols: Range<usize>,
    pub target: Target,
}

enum Drag {
    Select,
    Report(Button),
}

pub(crate) struct FindState {
    pub query: Entity<LineInput>,
    pub options: SearchOptions,
    regex: Option<Regex>,
    // inclusive grid points of every match
    pub matches: Vec<(Point, Point)>,
    pub current: Option<usize>,
    refresh: Option<Task<()>>,
    _subscription: Subscription,
}

pub struct Terminal {
    id: u64,
    pub(crate) term: Arc<FairMutex<Term<Proxy>>>,
    sender: EventLoopSender,
    pub(crate) shared: Arc<Shared>,
    pid: i32,
    master_fd: i32,
    // program name of the shell, shown in the pane header
    pub(crate) shell_name: String,
    pub(crate) focus_handle: FocusHandle,
    title: Option<String>,
    cwd: PathBuf,
    exited: bool,
    task: Option<TaskInfo>,
    // layout, refreshed by the view every frame
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) grid_size: (usize, usize),
    pub(crate) cell_w: Pixels,
    pub(crate) line_h: Pixels,
    pub(crate) font_family: SharedString,
    pub(crate) font_size: Pixels,
    pub(crate) focused: bool,
    pub(crate) window_active: bool,
    pub(crate) hooked: bool,
    drag: Option<Drag>,
    // last cell a motion report was sent for
    last_cell: Option<(usize, usize)>,
    wheel_remainder: Pixels,
    pointer: Option<GpuiPoint<Pixels>>,
    cmd_held: bool,
    pub(crate) hover: Option<Hover>,
    // composition text of the input method
    pub(crate) marked: Option<String>,
    pub(crate) find: Option<FindState>,
    pub(crate) subscriptions: Vec<Subscription>,
    // command blocks drawn from the shell integration marks
    pub(crate) bv: BlockView,
    // bumped whenever the grid may have changed
    pub(crate) grid_version: u64,
    // name of the command a block is running, for the tile
    pub(crate) running_command: Option<String>,
    // cards of the blocks that opened an editor
    pub(crate) tethers: Vec<crate::tether::TetherCard>,
    // window position of the cursor cell, for the input method
    pub(crate) caret_px: Option<GpuiPoint<Pixels>>,
    _events: Task<()>,
}

// `zsh` for `/bin/zsh`, from the configured shell, $SHELL or the default
fn shell_program_name(config: &Config) -> String {
    let path = config
        .terminal_shell
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "/bin/zsh".into());
    Path::new(&path)
        .file_name()
        .map_or(path.clone(), |n| n.to_string_lossy().into_owned())
}

// the view key of the terminal running a task, so a rerun finds it again
pub fn task_key(label: &str) -> String {
    format!("task:{label}")
}

// quotes a path for the shell unless it only has safe characters
pub fn shell_quote(text: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "/._-+@%:,=~".contains(c);
    if !text.is_empty() && text.chars().all(safe) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub fn init(cx: &mut App) {
    use gpui::KeyBinding;
    let ctx = Some("Terminal");
    cx.bind_keys([
        KeyBinding::new("cmd-c", Copy, ctx),
        KeyBinding::new("cmd-v", Paste, ctx),
        KeyBinding::new("cmd-k", Clear, ctx),
        KeyBinding::new("cmd-a", SelectAll, ctx),
        KeyBinding::new("cmd-f", editor::Find, ctx),
        KeyBinding::new("cmd-g", editor::FindNext, ctx),
        KeyBinding::new("cmd-shift-g", editor::FindPrev, ctx),
    ]);
}

fn file_name_of(path: &Path) -> SharedString {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".into())
        .into()
}

fn rgb_of(color: gpui::Hsla) -> Rgb {
    let rgba: gpui::Rgba = color.into();
    let byte = |v: f32| (v * 255.0).round() as u8;
    Rgb {
        r: byte(rgba.r),
        g: byte(rgba.g),
        b: byte(rgba.b),
    }
}

// environment for the shell: terminal type, ipc endpoints and `neu` on the PATH
fn shell_env(id: u64) -> HashMap<String, String> {
    let mut env = HashMap::new();
    env.insert("TERM".into(), "xterm-256color".into());
    env.insert("COLORTERM".into(), "truecolor".into());
    env.insert("TERM_PROGRAM".into(), "Neutronium".into());
    env.insert(
        "NEUTRONIUM_SOCKET".into(),
        ipc::socket_path().to_string_lossy().into_owned(),
    );
    env.insert("NEUTRONIUM_TERMINAL_ID".into(), id.to_string());
    let neu_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    if let Some(dir) = neu_dir {
        let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into());
        env.insert("PATH".into(), format!("{}:{path}", dir.display()));
    }
    env
}

impl Terminal {
    // starts a login shell in `cwd`, falling back to the home directory
    pub fn spawn(cwd: Option<PathBuf>, cx: &mut App) -> io::Result<Entity<Self>> {
        Self::create(cwd, None, cx)
    }

    // runs a task through the login shell, the terminal stays open after it ends
    pub fn spawn_task(spec: TaskSpec, cx: &mut App) -> io::Result<Entity<Self>> {
        Self::create(Some(spec.cwd.clone()), Some(spec), cx)
    }

    fn options(id: u64, cwd: &Path, task: Option<&TaskSpec>, config: &Config) -> tty::Options {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let shell_path = config
            .terminal_shell
            .clone()
            .filter(|s| !s.is_empty())
            .or_else(|| std::env::var("SHELL").ok().filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "/bin/zsh".into());
        let mut env = shell_env(id);
        let shell = match task {
            Some(spec) => {
                env.extend(spec.env.iter().cloned());
                tty::Shell::new(
                    shell_path,
                    vec!["-l".into(), "-c".into(), spec.line.clone()],
                )
            }
            None => {
                let integration =
                    shell::integration_dir().filter(|dir| shell::install_scripts(dir).is_ok());
                let user_zdotdir = std::env::var("ZDOTDIR").ok();
                let spec = shell::shell_spec(
                    &shell_path,
                    integration.as_deref(),
                    user_zdotdir.as_deref(),
                    &home,
                );
                env.extend(spec.env);
                tty::Shell::new(spec.program, spec.args)
            }
        };
        tty::Options {
            shell: Some(shell),
            working_directory: Some(cwd.to_path_buf()),
            drain_on_exit: true,
            env,
        }
    }

    // a pty with its grid and the channel its events arrive on
    fn start(
        options: &tty::Options,
        id: u64,
        window_size: WindowSize,
        scrollback: usize,
    ) -> io::Result<(Backend, mpsc::UnboundedReceiver<Event>)> {
        let (cols, rows) = (
            window_size.num_cols as usize,
            window_size.num_lines as usize,
        );
        let (tx, rx) = mpsc::unbounded();
        let shared = Arc::new(Shared::default());
        // marks will come, so the first pty size already leaves room for the block track
        if options.env.contains_key("NEUTRONIUM_SHELL_INTEGRATION") {
            shared.integrated.store(true, Ordering::SeqCst);
        }
        let proxy = Proxy::new(tx, shared.clone());
        let term_config = TermConfig {
            scrolling_history: scrollback,
            ..Default::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(
            term_config,
            &TermSize::new(cols, rows),
            proxy.clone(),
        )));
        let pty = tty::new(options, window_size, id)?;
        let pid = pty.child().id() as i32;
        let master_fd = std::os::fd::AsRawFd::as_raw_fd(pty.file());
        let pty = ScanPty::new(pty, shared.clone())?;
        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let sender = event_loop.channel();
        // the thread ends on shutdown or when the shell exits
        drop(event_loop.spawn());
        let backend = Backend {
            term,
            sender,
            shared,
            pid,
            master_fd,
        };
        Ok((backend, rx))
    }

    // handles the events of the pty thread, batched
    fn listen(rx: mpsc::UnboundedReceiver<Event>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this: gpui::WeakEntity<Terminal>, cx| {
            let mut rx = rx;
            while let Some(first) = rx.next().await {
                let mut batch = vec![first];
                while let Ok(event) = rx.try_recv() {
                    batch.push(event);
                }
                if this
                    .update(cx, |this, cx| this.handle_events(batch, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    fn create(
        cwd: Option<PathBuf>,
        task: Option<TaskSpec>,
        cx: &mut App,
    ) -> io::Result<Entity<Self>> {
        let config = cx.try_global::<Config>().cloned().unwrap_or_default();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let cwd = cwd
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| PathBuf::from(&home));
        let options = Self::options(id, &cwd, task.as_ref(), &config);
        let shell_name = shell_program_name(&config);
        let (cols, rows) = (80usize, 24usize);
        let window_size = WindowSize {
            num_lines: rows as u16,
            num_cols: cols as u16,
            cell_width: 8,
            cell_height: 16,
        };
        let (backend, rx) = Self::start(&options, id, window_size, config.terminal_scrollback)?;

        Ok(cx.new(|cx| {
            let events = Self::listen(rx, cx);
            Self {
                id,
                term: backend.term,
                sender: backend.sender,
                shared: backend.shared,
                pid: backend.pid,
                master_fd: backend.master_fd,
                shell_name,
                focus_handle: cx.focus_handle(),
                title: None,
                cwd,
                exited: false,
                task: task.map(|spec| TaskInfo {
                    spec,
                    status: ItemStatus::Running,
                    code: None,
                }),
                bounds: Bounds::default(),
                grid_size: (cols, rows),
                cell_w: px(8.),
                line_h: px(16.),
                font_family: SharedString::default(),
                font_size: px(13.),
                focused: false,
                window_active: true,
                hooked: false,
                drag: None,
                last_cell: None,
                wheel_remainder: px(0.),
                pointer: None,
                cmd_held: false,
                hover: None,
                marked: None,
                find: None,
                subscriptions: Vec::new(),
                bv: BlockView::default(),
                grid_version: 0,
                running_command: None,
                tethers: Vec::new(),
                caret_px: None,
                _events: events,
            }
        }))
    }

    // runs a task again in this terminal with a clean screen, a running one is stopped first
    pub fn rerun(&mut self, spec: TaskSpec, cx: &mut Context<Self>) -> io::Result<()> {
        self.stop_task();
        let config = cx.try_global::<Config>().cloned().unwrap_or_default();
        let options = Self::options(self.id, &spec.cwd, Some(&spec), &config);
        let (backend, rx) = Self::start(
            &options,
            self.id,
            self.window_size(),
            config.terminal_scrollback,
        )?;
        let _ = self.sender.send(Msg::Shutdown);
        self.term = backend.term;
        self.sender = backend.sender;
        self.shared = backend.shared;
        self.pid = backend.pid;
        self.master_fd = backend.master_fd;
        self._events = Self::listen(rx, cx);
        self.cwd = spec.cwd.clone();
        self.title = None;
        self.exited = false;
        self.find = None;
        self.hover = None;
        self.bv = BlockView::default();
        self.running_command = None;
        self.mark_grid_dirty();
        self.task = Some(TaskInfo {
            spec,
            status: ItemStatus::Running,
            code: None,
        });
        cx.notify();
        Ok(())
    }

    // asks a running task to stop
    pub fn stop_task(&self) {
        if self
            .task
            .as_ref()
            .is_some_and(|t| t.status == ItemStatus::Running)
        {
            unsafe { libc::killpg(self.pid, libc::SIGTERM) };
        }
    }

    pub fn task_spec(&self) -> Option<&TaskSpec> {
        self.task.as_ref().map(|t| &t.spec)
    }

    pub fn task_status(&self) -> Option<ItemStatus> {
        self.task.as_ref().map(|t| t.status)
    }

    // everything the terminal shows or has scrolled away, wrapped rows joined
    pub fn output_text(&self) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let columns = term.columns();
        let mut out = String::new();
        for line in (grid.topmost_line().0..=grid.bottommost_line().0).map(Line) {
            let row = &grid[line];
            let mut text = String::new();
            for c in 0..columns {
                let cell = &row[Column(c)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                text.push(cell.c);
            }
            if row[Column(columns - 1)].flags.contains(Flags::WRAPLINE) {
                out.push_str(&text);
            } else {
                out.push_str(text.trim_end());
                out.push('\n');
            }
        }
        out
    }

    // the process is over and the output drained: settle the status and tell the owner
    fn finish_task(&mut self, cx: &mut Context<Self>) {
        let output = self.output_text();
        let Some(task) = self.task.as_mut() else {
            return;
        };
        let code = task.code.unwrap_or(-1);
        task.status = if code == 0 {
            ItemStatus::Success
        } else {
            ItemStatus::Failed(code)
        };
        let spec = task.spec.clone();
        cx.emit(TaskFinished { spec, code, output });
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub(crate) fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub(crate) fn write(&self, bytes: impl Into<std::borrow::Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if let Some(path) = std::env::var_os("NEUTRONIUM_PTY_LOG") {
            use std::io::Write;
            if let Ok(mut log) = std::fs::OpenOptions::new().append(true).open(path) {
                let _ = write!(log, "<<write {:?}>>", String::from_utf8_lossy(&bytes));
            }
        }
        let _ = self.sender.send(Msg::Input(bytes));
    }

    // keyboard input: leave scrollback, drop the selection, send to the program
    fn send_input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        {
            let mut term = self.term.lock();
            if term.grid().display_offset() > 0 {
                term.scroll_display(Scroll::Bottom);
            }
            term.selection = None;
        }
        self.bv.scroll = 0;
        self.bv.last_key = std::time::Instant::now();
        self.write(bytes);
        cx.notify();
    }

    fn window_size(&self) -> WindowSize {
        WindowSize {
            num_lines: self.grid_size.1 as u16,
            num_cols: self.grid_size.0 as u16,
            cell_width: f32::from(self.cell_w) as u16,
            cell_height: f32::from(self.line_h) as u16,
        }
    }

    // resizes the grid and the pty when the view changed size
    pub(crate) fn resize_to(&mut self, bounds: Bounds<Pixels>) {
        self.bounds = bounds;
        let (cols, rows) = if self.blocks_sizing() {
            self.block_grid(bounds)
        } else {
            (
                ((bounds.size.width / self.cell_w) as usize).max(2),
                ((bounds.size.height / self.line_h) as usize).max(1),
            )
        };
        if (cols, rows) == self.grid_size {
            return;
        }
        self.mark_grid_dirty();
        self.grid_size = (cols, rows);
        self.term.lock().resize(TermSize::new(cols, rows));
        let _ = self.sender.send(Msg::Resize(self.window_size()));
    }

    // events from the pty thread, already coalesced
    fn handle_events(&mut self, events: Vec<Event>, cx: &mut Context<Self>) {
        let mut redraw = false;
        for event in events {
            match event {
                Event::Wakeup => {
                    self.shared.wake_handled();
                    redraw = true;
                    self.mark_grid_dirty();
                    self.refresh_blocks();
                    self.announce_finished(cx);
                    if let Some(cwd) = self.shared.cwd.lock().unwrap().take() {
                        self.cwd = cwd;
                    }
                    self.schedule_find_refresh(cx);
                }
                Event::Title(title) => {
                    self.title = Some(title);
                    redraw = true;
                }
                Event::ResetTitle => {
                    self.title = None;
                    redraw = true;
                }
                Event::PtyWrite(text) => self.write(text.into_bytes()),
                Event::ClipboardStore(_, text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text))
                }
                Event::ColorRequest(index, format) => {
                    let rgb = self.color_for_index(index, cx);
                    self.write(format(rgb).into_bytes());
                }
                Event::TextAreaSizeRequest(format) => {
                    self.write(format(self.window_size()).into_bytes())
                }
                Event::ChildExit(status) if self.task.is_some() => {
                    use std::os::unix::process::ExitStatusExt;
                    let code = status.code().or(status.signal().map(|s| 128 + s));
                    if let Some(task) = self.task.as_mut() {
                        task.code = code;
                    }
                }
                // the output is complete once the pty thread reports the exit
                Event::Exit if self.task.is_some() => {
                    self.finish_task(cx);
                    redraw = true;
                }
                Event::Exit | Event::ChildExit(_) => {
                    self.exited = true;
                    redraw = true;
                }
                _ => {}
            }
        }
        if redraw {
            cx.notify();
        }
    }

    fn color_for_index(&self, index: usize, cx: &App) -> Rgb {
        if let Some(rgb) = self.term.lock().colors()[index] {
            return rgb;
        }
        let theme = cx.global::<Theme>();
        let color = match index {
            0..=15 => theme.ansi[index],
            16..=255 => {
                let (r, g, b) = indexed_rgb(index as u8);
                return Rgb { r, g, b };
            }
            257 => theme.crust,
            258 => theme.cursor,
            _ => theme.fg,
        };
        rgb_of(color)
    }

    pub(crate) fn set_focus_state(&mut self, focused: bool, active: bool, cx: &mut Context<Self>) {
        if focused != self.focused && self.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.write(if focused {
                &b"\x1b[I"[..]
            } else {
                &b"\x1b[O"[..]
            });
        }
        self.focused = focused;
        self.window_active = active;
        cx.notify();
    }

    // scrolling and clipboard

    fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        if self.bv.drawn {
            self.block_scroll(scroll);
        } else {
            self.term.lock().scroll_display(scroll);
        }
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = if self.bv.drawn {
            self.block_selection_text()
        } else {
            self.term.lock().selection_to_string()
        };
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        self.send_input(paste_bytes(&text, bracketed), cx);
    }

    // clears the scrollback and asks the shell to redraw its prompt
    fn clear(&mut self, cx: &mut Context<Self>) {
        {
            let mut term = self.term.lock();
            term.grid_mut().clear_history();
            term.selection = None;
            if self.bv.drawn {
                let rows = term.screen_lines() as i32;
                term.grid_mut().reset_region(Line(0)..Line(rows));
            }
        }
        self.bv.scroll = 0;
        self.mark_grid_dirty();
        self.write(&b"\x0c"[..]);
        cx.notify();
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        {
            let mut term = self.term.lock();
            let start = Point::new(term.topmost_line(), Column(0));
            let end = Point::new(term.bottommost_line(), term.last_column());
            let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
            selection.update(end, Side::Right);
            term.selection = Some(selection);
        }
        cx.notify();
    }

    // keyboard

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let mods = Mods {
            ctrl: ks.modifiers.control,
            alt: ks.modifiers.alt,
            shift: ks.modifiers.shift,
            cmd: ks.modifiers.platform,
        };
        let mode = self.mode();
        if mods.shift
            && !mods.ctrl
            && !mods.alt
            && !mods.cmd
            && !mode.contains(TermMode::ALT_SCREEN)
        {
            let scroll = match ks.key.as_str() {
                "pageup" => Some(Scroll::PageUp),
                "pagedown" => Some(Scroll::PageDown),
                "home" => Some(Scroll::Top),
                "end" => Some(Scroll::Bottom),
                _ => None,
            };
            if let Some(scroll) = scroll {
                self.scroll(scroll, cx);
                cx.stop_propagation();
                return;
            }
        }
        if self.bv.drawn && mods.ctrl && !mods.alt && !mods.cmd && !mods.shift {
            let editor_line = self
                .prompt_text()
                .is_some_and(|t| t.starts_with("nv ") || t.starts_with("neu "));
            if editor_line && (ks.key == "t" || ks.key == "enter") {
                // open as a tile appends the flag, bonding is the default
                let bytes: &'static [u8] = if ks.key == "t" { b" -t\r" } else { b"\r" };
                self.send_input(bytes.to_vec(), cx);
                cx.stop_propagation();
                return;
            }
        }
        if let Some(bytes) = encode_key(&ks.key, mods, mode.contains(TermMode::APP_CURSOR)) {
            self.send_input(bytes, cx);
            cx.stop_propagation();
        }
    }

    // mouse

    // cell under a window position, clamped to the grid, plus the side of the cell
    pub(crate) fn cell_at(&self, position: GpuiPoint<Pixels>) -> (usize, usize, Side) {
        let rel = position - self.bounds.origin;
        let x = (rel.x / self.cell_w).max(0.0);
        let y = (rel.y / self.line_h).max(0.0);
        let col = (x as usize).min(self.grid_size.0 - 1);
        let row = (y as usize).min(self.grid_size.1 - 1);
        let side = if x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (col, row, side)
    }

    fn reporting(&self, shift: bool) -> bool {
        !shift && self.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn encoding(mode: TermMode) -> Encoding {
        if mode.contains(TermMode::SGR_MOUSE) {
            Encoding::Sgr
        } else if mode.contains(TermMode::UTF8_MOUSE) {
            Encoding::Utf8
        } else {
            Encoding::Legacy
        }
    }

    fn report(&self, button: Button, kind: Kind, cell: (usize, usize), mods: gpui::Modifiers) {
        let report = Report {
            button,
            kind,
            col: cell.0,
            row: cell.1,
            shift: mods.shift,
            alt: mods.alt,
            ctrl: mods.control,
        };
        if let Some(bytes) = mouse::encode(report, Self::encoding(self.mode())) {
            self.write(bytes);
        }
    }

    fn button_of(button: MouseButton) -> Option<Button> {
        match button {
            MouseButton::Left => Some(Button::Left),
            MouseButton::Middle => Some(Button::Middle),
            MouseButton::Right => Some(Button::Right),
            _ => None,
        }
    }

    pub(crate) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        let cell = self.cell_at(event.position);
        if self.reporting(event.modifiers.shift)
            && let Some(button) = Self::button_of(event.button)
        {
            self.report(button, Kind::Press, (cell.0, cell.1), event.modifiers);
            self.drag = Some(Drag::Report(button));
            self.last_cell = Some((cell.0, cell.1));
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        if self.bv.drawn
            && let Some(&(_, block)) = self
                .bv
                .hits
                .iter()
                .find(|(button, _)| button.contains(&event.position))
        {
            cx.emit(crate::tether::TetherFocus { block });
            return;
        }
        if event.modifiers.platform {
            if let Some(hover) = self.link_under(event.position) {
                self.activate(hover.target, cx);
            }
            return;
        }
        let Some((point, side)) = self.grid_point_at(event.position) else {
            return;
        };
        let mut term = self.term.lock();
        match term.selection.as_mut() {
            Some(selection) if event.modifiers.shift => selection.update(point, side),
            _ => {
                let ty = match event.click_count {
                    1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                term.selection = Some(Selection::new(ty, point, side));
            }
        }
        drop(term);
        self.drag = Some(Drag::Select);
        cx.notify();
    }

    pub(crate) fn on_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.pointer = Some(event.position);
        self.cmd_held = event.modifiers.platform;
        let cell = self.cell_at(event.position);
        match (&self.drag, event.pressed_button) {
            (Some(Drag::Report(button)), _) => {
                let mode = self.mode();
                let wanted = mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION);
                if wanted && self.last_cell != Some((cell.0, cell.1)) {
                    self.last_cell = Some((cell.0, cell.1));
                    self.report(*button, Kind::Motion, (cell.0, cell.1), event.modifiers);
                }
            }
            (Some(Drag::Select), Some(MouseButton::Left)) => self.extend_selection(event, cx),
            (None, _) => {
                if self.reporting(event.modifiers.shift) {
                    if self.mode().contains(TermMode::MOUSE_MOTION)
                        && self.last_cell != Some((cell.0, cell.1))
                    {
                        self.last_cell = Some((cell.0, cell.1));
                        self.report(
                            Button::None,
                            Kind::Motion,
                            (cell.0, cell.1),
                            event.modifiers,
                        );
                    }
                } else {
                    self.update_hover(cx);
                }
            }
            _ => {}
        }
    }

    // grows the selection to the pointer, scrolling when it is above or below the view
    fn extend_selection(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pos = event.position;
        let top = self.bounds.origin.y;
        let bottom = top + self.bounds.size.height;
        let delta = if pos.y < top {
            1 + ((top - pos.y) / self.line_h) as i32
        } else if pos.y > bottom {
            -(1 + ((pos.y - bottom) / self.line_h) as i32)
        } else {
            0
        };
        if delta != 0 {
            if self.bv.drawn {
                self.block_scroll(Scroll::Delta(delta));
            } else {
                self.term.lock().scroll_display(Scroll::Delta(delta));
            }
        }
        let Some((point, side)) = self.grid_point_at(pos) else {
            return;
        };
        let mut term = self.term.lock();
        if let Some(selection) = term.selection.as_mut() {
            selection.update(point, side);
        }
        drop(term);
        cx.notify();
    }

    pub(crate) fn on_mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Report(button)) => {
                let cell = self.cell_at(event.position);
                self.report(button, Kind::Release, (cell.0, cell.1), event.modifiers);
            }
            Some(Drag::Select) => {
                let mut term = self.term.lock();
                if term.selection.as_ref().is_some_and(|s| s.is_empty()) {
                    term.selection = None;
                }
                drop(term);
                cx.notify();
            }
            None => {}
        }
        self.last_cell = None;
    }

    pub(crate) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        self.wheel_remainder += event.delta.pixel_delta(self.line_h).y;
        let lines = (self.wheel_remainder / self.line_h).trunc();
        if lines == 0.0 {
            return;
        }
        self.wheel_remainder -= self.line_h * lines;
        let lines = lines as i32;
        let mode = self.mode();
        let shift = event.modifiers.shift;
        if !shift && mode.intersects(TermMode::MOUSE_MODE) {
            let (col, row, _) = self.cell_at(event.position);
            let button = if lines > 0 {
                Button::WheelUp
            } else {
                Button::WheelDown
            };
            for _ in 0..lines.unsigned_abs() {
                self.report(button, Kind::Press, (col, row), event.modifiers);
            }
        } else if !shift && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = if lines > 0 { "up" } else { "down" };
            let bytes = encode_key(key, Mods::default(), mode.contains(TermMode::APP_CURSOR));
            for _ in 0..lines.unsigned_abs() {
                self.write(bytes.clone().unwrap_or_default());
            }
        } else {
            self.scroll(Scroll::Delta(lines), cx);
        }
    }

    // links

    // text of a viewport row and the grid column of every char in it
    fn row_text(&self, line: Line) -> (String, Vec<usize>) {
        row_text_of(&self.term.lock(), line)
    }

    // grid columns of the task links on the visible rows, by row
    pub(crate) fn task_underlines(
        &self,
        term: &Term<Proxy>,
        offset: i32,
        rows: usize,
    ) -> Vec<(i32, Range<usize>)> {
        let Some(task) = self
            .task
            .as_ref()
            .filter(|t| t.spec.matcher != tasks::Matcher::None)
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for line in -offset..rows as i32 - offset {
            let (text, cols) = row_text_of(term, Line(line));
            if text.trim().is_empty() {
                continue;
            }
            for link in tasks::line_links(task.spec.matcher, &text) {
                out.push((line, cols[link.range.start]..cols[link.range.end - 1] + 1));
            }
        }
        out
    }

    // the task specific link covering a char of the row, if the terminal runs a task
    fn task_link(&self, text: &str, at: usize) -> Option<Target> {
        let task = self.task.as_ref()?;
        let link = tasks::line_links(task.spec.matcher, text)
            .into_iter()
            .find(|l| l.range.contains(&at))?;
        let path = tasks::resolve(&link.path, &task.spec.cwd, &task.spec.root)?;
        Some(Target::File {
            path,
            line: Some(link.line),
            col: link.col,
        })
    }

    // resolves a path link against the cwd, only existing files count
    fn resolve_path(&self, path: &str, line: Option<usize>, col: Option<usize>) -> Option<Target> {
        let expanded = match path.strip_prefix('~') {
            Some(rest) => {
                PathBuf::from(std::env::var_os("HOME")?).join(rest.trim_start_matches('/'))
            }
            None => PathBuf::from(path),
        };
        let absolute = if expanded.is_absolute() {
            expanded
        } else {
            self.cwd.join(expanded)
        };
        absolute.is_file().then_some(Target::File {
            path: absolute,
            line,
            col,
        })
    }

    fn link_under(&self, position: GpuiPoint<Pixels>) -> Option<Hover> {
        let (point, _) = self.grid_point_at(position)?;
        let (line, col) = (point.line.0, point.column.0);
        let (text, cols) = self.row_text(Line(line));
        let at = cols.partition_point(|&c| c <= col).checked_sub(1)?;
        let task = self.task.as_ref().and_then(|t| {
            let links = tasks::line_links(t.spec.matcher, &text);
            let link = links.into_iter().find(|l| l.range.contains(&at))?;
            Some((self.task_link(&text, at)?, link.range))
        });
        let (target, range) = match task {
            Some(found) => found,
            None => {
                let link = link_at(&text, at)?;
                let target = match link.kind {
                    LinkKind::Url(url) => Target::Url(url),
                    LinkKind::Path { path, line, col } => self.resolve_path(&path, line, col)?,
                };
                (target, link.range)
            }
        };
        // end column covers the last char, wide chars take two cells
        let first = cols[range.start];
        let last = cols[range.end - 1];
        Some(Hover {
            line,
            cols: first..last + 1,
            target,
        })
    }

    pub(crate) fn update_hover(&mut self, cx: &mut Context<Self>) {
        let hover = match self.pointer {
            Some(position) if self.cmd_held && self.drag.is_none() => {
                let inside = self.bounds.contains(&position);
                inside.then(|| self.link_under(position)).flatten()
            }
            _ => None,
        };
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn on_modifiers_changed(&mut self, event: &ModifiersChangedEvent, cx: &mut Context<Self>) {
        let cmd = event.modifiers.platform;
        if cmd != self.cmd_held {
            self.cmd_held = cmd;
            self.update_hover(cx);
        }
    }

    fn activate(&mut self, target: Target, cx: &mut Context<Self>) {
        match target {
            Target::Url(url) => cx.open_url(&url),
            Target::File { path, line, col } => cx.emit(OpenPath { path, line, col }),
        }
    }

    // find in scrollback

    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let query = cx.new(|cx| LineInput::new("LineInput FindQuery", "Find", cx));
            let subscription = cx.subscribe(&query, |this, _, _: &LineInputEvent, cx| {
                this.find_changed(cx)
            });
            self.find = Some(FindState {
                query,
                options: SearchOptions::default(),
                regex: None,
                matches: Vec::new(),
                current: None,
                refresh: None,
                _subscription: subscription,
            });
        }
        let selected = self
            .term
            .lock()
            .selection_to_string()
            .filter(|s| !s.is_empty() && !s.contains('\n'));
        let query = self.find.as_ref().unwrap().query.clone();
        match selected {
            Some(text) => query.update(cx, |q, cx| q.set_text(&text, cx)),
            None => query.update(cx, |q, cx| q.select_all(cx)),
        }
        window.focus(&Focusable::focus_handle(&query, cx));
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    // all matches of the regex, wrapped lines are searched as one
    fn collect_matches(&self, re: &Regex) -> Vec<(Point, Point)> {
        let term = self.term.lock();
        let cols = term.columns();
        let bottom = term.bottommost_line().0;
        let mut line = term.topmost_line().0;
        let mut out = Vec::new();
        while line <= bottom && out.len() < MAX_MATCHES {
            let mut text = String::new();
            let mut points: Vec<Point> = Vec::new();
            loop {
                let row = &term.grid()[Line(line)];
                let mut wrapped = false;
                for c in 0..cols {
                    let cell = &row[Column(c)];
                    if cell
                        .flags
                        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                    {
                        continue;
                    }
                    let at = Point::new(Line(line), Column(c));
                    text.push(cell.c);
                    points.push(at);
                    for &z in cell.zerowidth().unwrap_or_default() {
                        text.push(z);
                        points.push(at);
                    }
                    wrapped = c == cols - 1 && cell.flags.contains(Flags::WRAPLINE);
                }
                line += 1;
                if !wrapped || line > bottom {
                    break;
                }
            }
            while text.ends_with(' ') {
                text.pop();
                points.pop();
            }
            for range in match_ranges(&text, re, MAX_MATCHES - out.len()) {
                out.push((points[range.start], points[range.end - 1]));
            }
        }
        out
    }

    // searches again, keeping the current match when it still exists
    fn recompute_matches(&mut self, cx: &App) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let query = find.query.read(cx).text();
        let regex = editor::build_search(&query, find.options);
        let matches = regex
            .as_ref()
            .map(|re| self.collect_matches(re))
            .unwrap_or_default();
        let find = self.find.as_mut().unwrap();
        let previous = find.current.and_then(|c| find.matches.get(c).copied());
        find.current = previous.and_then(|p| matches.iter().position(|m| *m == p));
        find.regex = regex;
        find.matches = matches;
    }

    // the query or an option changed: search again and jump to the last match
    fn find_changed(&mut self, cx: &mut Context<Self>) {
        self.recompute_matches(cx);
        let last = self
            .find
            .as_ref()
            .and_then(|f| f.matches.len().checked_sub(1));
        self.select_match(last, cx);
    }

    fn select_match(&mut self, ix: Option<usize>, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        find.current = ix;
        if let Some((start, _)) = ix.map(|i| find.matches[i]) {
            if self.bv.drawn {
                self.block_scroll_to_line(start.line.0);
            } else {
                self.term.lock().scroll_to_point(start);
            }
        }
        cx.notify();
    }

    fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.recompute_matches(cx);
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let len = find.matches.len();
        let ix = match (find.current, len) {
            (_, 0) => None,
            (None, _) => Some(if forward { 0 } else { len - 1 }),
            (Some(c), _) if forward => Some((c + 1) % len),
            (Some(c), _) => Some((c + len - 1) % len),
        };
        self.select_match(ix, cx);
    }

    fn toggle_option(&mut self, change: impl FnOnce(&mut SearchOptions), cx: &mut Context<Self>) {
        if let Some(find) = self.find.as_mut() {
            change(&mut find.options);
            self.find_changed(cx);
        }
    }

    // output keeps arriving while the bar is open: refresh the matches now and then
    fn schedule_find_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if find.refresh.is_some() {
            return;
        }
        find.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIND_REFRESH).await;
            this.update(cx, |this, cx| {
                if let Some(find) = this.find.as_mut() {
                    find.refresh = None;
                }
                this.recompute_matches(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    pub(crate) fn register_actions<E: gpui::InteractiveElement>(
        el: E,
        cx: &mut Context<Self>,
    ) -> E {
        el.on_action(cx.listener(|this, _: &Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &Clear, _, cx| this.clear(cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
    }

    pub(crate) fn register_find_actions<E: gpui::InteractiveElement>(
        el: E,
        cx: &mut Context<Self>,
    ) -> E {
        el.on_action(cx.listener(|this, _: &editor::Find, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &editor::FindNext, _, cx| this.find_step(true, cx)))
            .on_action(cx.listener(|this, _: &editor::FindPrev, _, cx| this.find_step(false, cx)))
            .on_action(
                cx.listener(|this, _: &editor::CloseFind, window, cx| this.close_find(window, cx)),
            )
            .on_action(cx.listener(|this, _: &editor::ToggleCaseSensitive, _, cx| {
                this.toggle_option(|o| o.case_sensitive = !o.case_sensitive, cx)
            }))
            .on_action(cx.listener(|this, _: &editor::ToggleRegex, _, cx| {
                this.toggle_option(|o| o.regex = !o.regex, cx)
            }))
    }

    // typed or composed text from the input method
    pub(crate) fn input_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.send_input(text.as_bytes().to_vec(), cx);
    }

    pub(crate) fn find_step_button(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.find_step(forward, cx);
    }

    pub(crate) fn close_find_button(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_find(window, cx);
    }

    pub(crate) fn toggle_case(&mut self, cx: &mut Context<Self>) {
        self.toggle_option(|o| o.case_sensitive = !o.case_sensitive, cx);
    }

    pub(crate) fn toggle_regex(&mut self, cx: &mut Context<Self>) {
        self.toggle_option(|o| o.regex = !o.regex, cx);
    }

    pub(crate) fn key_listener(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_key_down(event, window, cx);
    }

    pub(crate) fn scroll_listener(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        self.on_scroll(event, cx);
    }

    pub(crate) fn modifiers_listener(
        &mut self,
        event: &ModifiersChangedEvent,
        cx: &mut Context<Self>,
    ) {
        self.on_modifiers_changed(event, cx);
    }

    // viewport cell of the cursor, for positioning the input method
    pub(crate) fn cursor_cell(&self) -> (usize, usize) {
        let term = self.term.lock();
        let cursor = term.grid().cursor.point;
        let row = (cursor.line.0 + term.grid().display_offset() as i32).max(0) as usize;
        (cursor.column.0, row)
    }
}

// text of a row of the grid and the column of every char in it
fn row_text_of(term: &Term<Proxy>, line: Line) -> (String, Vec<usize>) {
    let row = &term.grid()[line];
    let mut text = String::new();
    let mut cols = Vec::new();
    for c in 0..term.columns() {
        let cell = &row[Column(c)];
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        text.push(cell.c);
        cols.push(c);
        for &z in cell.zerowidth().unwrap_or_default() {
            text.push(z);
            cols.push(c);
        }
    }
    (text, cols)
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}

impl Focusable for Terminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Item for Terminal {
    fn title(&self, _: &App) -> SharedString {
        if let Some(task) = &self.task {
            return task.spec.label.clone().into();
        }
        match self.title.as_deref().filter(|t| !t.is_empty()) {
            Some(title) => title.to_string().into(),
            None => file_name_of(&self.cwd),
        }
    }

    fn working_dir(&self, _: &App) -> Option<PathBuf> {
        Some(self.cwd.clone())
    }

    fn pty_info(&self, _: &App) -> Option<workspace::PtyInfo> {
        Some(workspace::PtyInfo {
            shell: self.shell_name.clone(),
            pid: self.pid,
            cols: self.grid_size.0,
            rows: self.grid_size.1,
            command: self.running_command.clone(),
        })
    }

    fn saved(&self, _: &App) -> Option<workspace::SavedItem> {
        // a task is started on demand, not brought back
        if self.task.is_some() {
            return None;
        }
        Some(workspace::SavedItem::Terminal {
            cwd: self.cwd.clone(),
        })
    }

    // dropped files become quoted paths typed at the prompt
    fn drop_paths(&mut self, paths: &[PathBuf], _: &mut Window, cx: &mut Context<Self>) -> bool {
        let text: Vec<String> = paths
            .iter()
            .map(|p| shell_quote(&p.to_string_lossy()))
            .collect();
        if text.is_empty() {
            return false;
        }
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        self.send_input(paste_bytes(&format!("{} ", text.join(" ")), bracketed), cx);
        true
    }

    fn origin_id(&self) -> Option<u64> {
        Some(self.id)
    }

    fn view_key(&self) -> Option<String> {
        self.task.as_ref().map(|t| task_key(&t.spec.label))
    }

    fn status(&self, _: &App) -> Option<ItemStatus> {
        self.task_status()
    }

    fn is_terminal(&self) -> bool {
        true
    }

    fn is_finished(&self, _: &App) -> bool {
        self.exited
    }

    // something other than the idle shell owns the terminal
    fn busy_reason(&self, _: &App) -> Option<String> {
        if self.exited {
            return None;
        }
        if let Some(task) = &self.task {
            return (task.status == ItemStatus::Running)
                .then(|| format!("task {} is running", task.spec.label));
        }
        let foreground = unsafe { libc::tcgetpgrp(self.master_fd) };
        (foreground > 0 && foreground != self.pid).then(|| "a process is running".to_string())
    }
}

#[cfg(test)]
mod quote_tests {
    use super::shell_quote;

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(shell_quote("/a/b-c_d.rs"), "/a/b-c_d.rs");
        assert_eq!(shell_quote("/a/my file"), "'/a/my file'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("$HOME"), "'$HOME'");
    }
}
