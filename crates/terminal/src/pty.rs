use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::Instant,
};

use alacritty_terminal::{
    event::{Event, EventListener, OnResize, WindowSize},
    tty::{ChildEvent, EventedPty, EventedReadWrite, Pty},
};
use futures::channel::mpsc::UnboundedSender;
use polling::{Event as PollEvent, PollMode, Poller};

use crate::{
    blocks::{MarkInfo, MarkKind},
    osc::{Event as OscEvent, OscFilter},
};

// commands whose marks stay in the table, older ones are pruned
const KEEP_MARKS: u32 = 4096;

// state written by the pty thread and read by the view
pub struct Shared {
    pub cwd: Mutex<Option<PathBuf>>,
    // what the shell integration told about every command, by mark id
    pub marks: Mutex<HashMap<u32, MarkInfo>>,
    // a prompt mark was seen, the shell has the integration
    pub integrated: AtomicBool,
    // grows with every mark, tells the view to look at the grid again
    pub mark_seq: AtomicU64,
    // commands started so far
    ran: AtomicU32,
    epoch: Instant,
    // a wakeup is already queued for the view
    wake_pending: AtomicBool,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            cwd: Mutex::new(None),
            marks: Mutex::new(HashMap::new()),
            integrated: AtomicBool::new(false),
            mark_seq: AtomicU64::new(0),
            ran: AtomicU32::new(0),
            epoch: Instant::now(),
            wake_pending: AtomicBool::new(false),
        }
    }
}

impl Shared {
    pub fn wake_handled(&self) {
        self.wake_pending.store(false, Ordering::SeqCst);
    }

    pub fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    pub fn mark_info(&self, id: u32) -> Option<MarkInfo> {
        self.marks.lock().unwrap().get(&id).cloned()
    }

    // the command that runs now: its mark id and its sequence number
    pub fn running_block(&self) -> Option<(u32, u32)> {
        let marks = self.marks.lock().unwrap();
        marks
            .iter()
            .filter(|(_, m)| m.started_ms.is_some() && m.ended_ms.is_none())
            .filter_map(|(id, m)| Some((*id, m.seq?)))
            .max_by_key(|(_, seq)| *seq)
    }

    fn apply(&self, event: OscEvent, last_cwd: &mut Option<PathBuf>) {
        let now = self.now_ms();
        match event {
            OscEvent::Cwd(path) => {
                *last_cwd = Some(path.clone());
                *self.cwd.lock().unwrap() = Some(path);
            }
            OscEvent::Mark(MarkKind::Prompt, id) => {
                let mut marks = self.marks.lock().unwrap();
                marks.insert(
                    id,
                    MarkInfo {
                        cwd: last_cwd.clone(),
                        ..Default::default()
                    },
                );
                if marks.len() > 2 * KEEP_MARKS as usize {
                    marks.retain(|k, _| id.wrapping_sub(*k) < KEEP_MARKS);
                }
                drop(marks);
                self.integrated.store(true, Ordering::SeqCst);
                self.mark_seq.fetch_add(1, Ordering::SeqCst);
            }
            OscEvent::Mark(MarkKind::Command, id) => {
                if let Some(info) = self.marks.lock().unwrap().get_mut(&id) {
                    info.started_ms = Some(now);
                    info.seq = Some(self.ran.fetch_add(1, Ordering::SeqCst) + 1);
                }
                self.mark_seq.fetch_add(1, Ordering::SeqCst);
            }
            OscEvent::Mark(MarkKind::Input, _) => {}
            OscEvent::End { id, exit } => {
                if let Some(info) = self.marks.lock().unwrap().get_mut(&id) {
                    info.ended_ms = Some(now);
                    info.exit = exit;
                }
                self.mark_seq.fetch_add(1, Ordering::SeqCst);
            }
        }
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

// reads the pty through a filter that picks OSC 7 and OSC 133 out of the stream
pub struct ScanReader {
    file: File,
    filter: OscFilter,
    shared: Arc<Shared>,
    last_cwd: Option<PathBuf>,
    // filtered bytes that did not fit the caller's buffer yet
    pending: Vec<u8>,
    pending_at: usize,
    scratch: Vec<u8>,
    // raw pty bytes appended here when `NEUTRONIUM_PTY_LOG` is set, for debugging
    log: Option<File>,
}

impl Read for ScanReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pending_at < self.pending.len() {
            let rest = &self.pending[self.pending_at..];
            let n = rest.len().min(buf.len());
            buf[..n].copy_from_slice(&rest[..n]);
            self.pending_at += n;
            return Ok(n);
        }
        // marks grow when rewritten, leave room for that
        let room = (buf.len() / 8).max(1);
        let read = self.file.read(&mut buf[..room])?;
        if let Some(log) = &mut self.log {
            let _ = log.write_all(&buf[..read]);
        }
        if read == 0 || (self.filter.idle() && !buf[..read].contains(&0x1b)) {
            return Ok(read);
        }
        self.scratch.clear();
        for event in self.filter.feed(&buf[..read], &mut self.scratch) {
            self.shared.apply(event, &mut self.last_cwd);
        }
        if self.scratch.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let n = self.scratch.len().min(buf.len());
        buf[..n].copy_from_slice(&self.scratch[..n]);
        self.pending.clear();
        self.pending.extend_from_slice(&self.scratch[n..]);
        self.pending_at = 0;
        Ok(n)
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
            filter: OscFilter::default(),
            shared,
            last_cwd: None,
            pending: Vec::new(),
            pending_at: 0,
            scratch: Vec::new(),
            log: std::env::var_os("NEUTRONIUM_PTY_LOG").and_then(|path| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .ok()
            }),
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
        if let Some(log) = &mut self.reader.log {
            let _ = write!(log, "<<resize {}x{}>>", size.num_cols, size.num_lines);
        }
        self.pty.on_resize(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_block_is_the_command_between_c_and_d() {
        let shared = Shared::default();
        let mut cwd = None;
        assert_eq!(shared.running_block(), None);
        shared.apply(OscEvent::Mark(MarkKind::Prompt, 0), &mut cwd);
        assert_eq!(shared.running_block(), None);
        shared.apply(OscEvent::Mark(MarkKind::Command, 0), &mut cwd);
        assert_eq!(shared.running_block(), Some((0, 1)));
        shared.apply(
            OscEvent::End {
                id: 0,
                exit: Some(0),
            },
            &mut cwd,
        );
        assert_eq!(shared.running_block(), None);
        // the next command gets the next sequence number
        shared.apply(OscEvent::Mark(MarkKind::Prompt, 1), &mut cwd);
        shared.apply(OscEvent::Mark(MarkKind::Command, 1), &mut cwd);
        assert_eq!(shared.running_block(), Some((1, 2)));
    }
}
