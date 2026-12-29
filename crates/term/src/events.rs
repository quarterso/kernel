//! What the session tells its owner, and the thread that tells it.
//!
//! The reader thread holds the screen lock while it parses, so it must never call the owner's
//! function itself: the owner would ask for a snapshot and lock up. Events go into one small slot
//! here, and a second thread delivers them. The slot never grows, however fast the program writes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoopSender, Msg};
use alacritty_terminal::term::ClipboardType;
use alacritty_terminal::vte::ansi::Rgb;

/// 120 a second.
const EVENT_GAP: Duration = Duration::from_micros(8_333);
/// A title is one line in a tab. Anything longer is a mistake or an attack.
const MAX_TITLE: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    /// The screen is different: take a new snapshot. At most about 120 a second.
    Changed,
    /// The program set its title. Empty means it went back to the default.
    Title(String),
    Bell,
    /// The child ended and all its output is on the screen. None when a signal or `kill` ended it.
    Exited(Option<i32>),
    /// The program asked for this text to be put on the clipboard (OSC 52). Reading is never allowed.
    Clipboard(String),
}

/// The colours the window draws with. Programs such as vim ask for them to choose a light or dark theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermColors {
    pub foreground: (u8, u8, u8),
    pub background: (u8, u8, u8),
    pub cursor: (u8, u8, u8),
    pub ansi: [(u8, u8, u8); 16],
}

impl TermColors {
    /// The colour for an index as alacritty counts: 0 to 255, then foreground, background, cursor.
    fn get(&self, index: usize) -> Option<(u8, u8, u8)> {
        match index {
            0..=15 => Some(self.ansi[index]),
            16..=231 => {
                let level = |n: usize| if n == 0 { 0 } else { (55 + 40 * n) as u8 };
                let n = index - 16;
                Some((level(n / 36), level(n / 6 % 6), level(n % 6)))
            }
            232..=255 => {
                let grey = (8 + 10 * (index - 232)) as u8;
                Some((grey, grey, grey))
            }
            256 => Some(self.foreground),
            257 => Some(self.background),
            258 => Some(self.cursor),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Pending {
    changed: bool,
    bell: bool,
    title: Option<String>,
    clipboard: Option<String>,
    exited: Option<Option<i32>>,
}

pub(crate) struct Shared {
    pending: Mutex<Pending>,
    wake: Condvar,
    /// The owner dropped the terminal: deliver nothing more.
    stopped: AtomicBool,
    pub running: AtomicBool,
    /// Where replies to the program go. Set once the reader exists.
    pub to_child: OnceLock<EventLoopSender>,
    pub size: Mutex<WindowSize>,
    pub colors: Mutex<Option<TermColors>>,
    pub title: Mutex<String>,
    /// The exit code, kept until the last output is on the screen.
    pub status: Mutex<Option<i32>>,
}

/// A panic in the owner's function must not take the terminal down with it.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn new(size: WindowSize) -> Shared {
        Shared {
            pending: Mutex::default(),
            wake: Condvar::new(),
            stopped: AtomicBool::new(false),
            running: AtomicBool::new(true),
            to_child: OnceLock::new(),
            size: Mutex::new(size),
            colors: Mutex::new(None),
            title: Mutex::default(),
            status: Mutex::new(None),
        }
    }

    fn post(&self, put: impl FnOnce(&mut Pending)) {
        put(&mut lock(&self.pending));
        self.wake.notify_one();
    }

    pub fn changed(&self) {
        self.post(|p| p.changed = true);
    }

    pub fn exited(&self) {
        let status = lock(&self.status).take();
        self.running.store(false, Ordering::Release);
        self.post(|p| {
            p.changed = true;
            p.exited = Some(status);
        });
    }

    pub fn stop(&self) {
        // Taken so that the thread below cannot miss the wake between its check and its wait.
        let _guard = lock(&self.pending);
        self.stopped.store(true, Ordering::Release);
        self.wake.notify_one();
    }

    pub fn send(&self, bytes: Vec<u8>) {
        if let Some(sender) = self.to_child.get().filter(|_| !bytes.is_empty()) {
            // It fails only once the child is gone, and then there is nobody to tell.
            let _ = sender.send(Msg::Input(bytes.into()));
        }
    }

    fn set_title(&self, title: String) {
        let clean: String = title.chars().filter(|c| !c.is_control()).take(MAX_TITLE).collect();
        lock(&self.title).clone_from(&clean);
        self.post(|p| p.title = Some(clean));
    }

    /// Runs on its own thread until the terminal is dropped.
    pub fn deliver(&self, on_event: impl Fn(TermEvent)) {
        let mut last: Option<Instant> = None;
        let mut pending = lock(&self.pending);
        loop {
            if self.stopped.load(Ordering::Acquire) {
                return;
            }
            if pending.is_empty() {
                pending = self.wake.wait(pending).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            // Everything waits its turn, or a program that rings the bell for ever would flood the
            // owner. The exit goes out at once, with the last change in front of it.
            let wait = last.map_or(Duration::ZERO, |t| EVENT_GAP.saturating_sub(t.elapsed()));
            if !wait.is_zero() && pending.exited.is_none() {
                pending = self.wake.wait_timeout(pending, wait).unwrap_or_else(|e| e.into_inner()).0;
                continue;
            }
            let batch = std::mem::take(&mut *pending);
            drop(pending);
            last = Some(Instant::now());
            let events = [
                batch.title.map(TermEvent::Title),
                batch.clipboard.map(TermEvent::Clipboard),
                batch.bell.then_some(TermEvent::Bell),
                batch.changed.then_some(TermEvent::Changed),
                batch.exited.map(TermEvent::Exited),
            ];
            for event in events.into_iter().flatten() {
                if self.stopped.load(Ordering::Acquire) {
                    return;
                }
                on_event(event);
            }
            pending = lock(&self.pending);
        }
    }
}

impl Pending {
    fn is_empty(&self) -> bool {
        !self.changed && !self.bell && self.title.is_none() && self.clipboard.is_none() && self.exited.is_none()
    }
}

/// The listener the parser and the reader call. They may hold the screen lock, so nothing here takes it.
#[derive(Clone)]
pub(crate) struct Proxy(pub Arc<Shared>);

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let s = &self.0;
        match event {
            Event::Wakeup => s.changed(),
            Event::Bell => s.post(|p| p.bell = true),
            Event::Title(title) => s.set_title(title),
            Event::ResetTitle => s.set_title(String::new()),
            Event::ClipboardStore(ClipboardType::Clipboard, text) => s.post(|p| p.clipboard = Some(text)),
            Event::PtyWrite(text) => s.send(text.into_bytes()),
            Event::TextAreaSizeRequest(reply) => {
                let size = *lock(&s.size);
                s.send(reply(size).into_bytes());
            }
            Event::ColorRequest(index, reply) => {
                let color = lock(&s.colors).and_then(|c| c.get(index));
                if let Some((r, g, b)) = color {
                    s.send(reply(Rgb { r, g, b }).into_bytes());
                }
            }
            Event::ChildExit(status) => *lock(&s.status) = status.code(),
            // `Exit` comes before the reader has ended; the supervisor reports the end instead.
            // A program may not read the clipboard, and the rest is about drawing.
            _ => {}
        }
    }
}
