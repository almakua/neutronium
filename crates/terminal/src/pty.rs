use std::{
    fs::File,
    io::{self, Read},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use alacritty_terminal::{
    event::{Event, EventListener, OnResize, WindowSize},
    tty::{ChildEvent, EventedPty, EventedReadWrite, Pty},
};
use futures::channel::mpsc::UnboundedSender;
use polling::{Event as PollEvent, PollMode, Poller};

use crate::osc7::Osc7Scanner;

// state written by the pty thread and read by the view
#[derive(Default)]
pub struct Shared {
    pub cwd: Mutex<Option<PathBuf>>,
    // a wakeup is already queued for the view
    wake_pending: AtomicBool,
}

impl Shared {
    pub fn wake_handled(&self) {
        self.wake_pending.store(false, Ordering::SeqCst);
    }
}

// forwards terminal events to the view, collapsing redraw requests into one
#[derive(Clone)]
pub struct Proxy {
    tx: UnboundedSender<Event>,
    shared: Arc<Shared>,
}

impl Proxy {
    pub fn new(tx: UnboundedSender<Event>, shared: Arc<Shared>) -> Self {
        Self { tx, shared }
    }
}

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        if matches!(event, Event::Wakeup) && self.shared.wake_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = self.tx.unbounded_send(event);
    }
}

// reads the pty through a scanner that picks OSC 7 out of the stream
pub struct ScanReader {
    file: File,
    scanner: Osc7Scanner,
    shared: Arc<Shared>,
}

impl Read for ScanReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.file.read(buf)?;
        if read > 0
            && let Some(cwd) = self.scanner.feed(&buf[..read]).pop()
        {
            *self.shared.cwd.lock().unwrap() = Some(cwd);
        }
        Ok(read)
    }
}

// the alacritty pty with our reader in front of it
pub struct ScanPty {
    pty: Pty,
    reader: ScanReader,
}

impl ScanPty {
    pub fn new(pty: Pty, shared: Arc<Shared>) -> io::Result<Self> {
        let reader = ScanReader {
            file: pty.file().try_clone()?,
            scanner: Osc7Scanner::default(),
            shared,
        };
        Ok(Self { pty, reader })
    }
}

impl EventedReadWrite for ScanPty {
    type Reader = ScanReader;
    type Writer = File;

    unsafe fn register(
        &mut self,
        poll: &Arc<Poller>,
        interest: PollEvent,
        mode: PollMode,
    ) -> io::Result<()> {
        unsafe { self.pty.register(poll, interest, mode) }
    }

    fn reregister(
        &mut self,
        poll: &Arc<Poller>,
        interest: PollEvent,
        mode: PollMode,
    ) -> io::Result<()> {
        self.pty.reregister(poll, interest, mode)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poll)
    }

    fn reader(&mut self) -> &mut ScanReader {
        &mut self.reader
    }

    fn writer(&mut self) -> &mut File {
        self.pty.writer()
    }
}

impl EventedPty for ScanPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

impl OnResize for ScanPty {
    fn on_resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size)
    }
}
