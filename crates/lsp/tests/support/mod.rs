//! A C project like a C course assignment, and ways to wait for the client.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use quarter_lsp::*;

pub const LIMIT: Duration = Duration::from_secs(30);

pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new(files: &[(&str, &str)]) -> Self {
        Self::new_in(&std::env::temp_dir(), files)
    }

    pub fn new_in(place: &Path, files: &[(&str, &str)]) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        // The space and the accent are on purpose: they must survive the trip through an address.
        let root = place.join(format!("quarter lsp \u{e9} {}-{count}", std::process::id()));
        let root = std::path::absolute(root).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        for (name, text) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        std::fs::create_dir_all(&root).unwrap();
        Folder(root)
    }

    /// Every file under the folder, to show that nobody wrote into it.
    pub fn listing(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut folders = vec![self.0.clone()];
        while let Some(folder) = folders.pop() {
            for item in std::fs::read_dir(folder).unwrap().flatten() {
                if item.path().is_dir() {
                    folders.push(item.path());
                }
                found.push(item.path());
            }
        }
        found.sort();
        found
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Where `needle` starts in `text`, plus `more` bytes.
pub fn at(text: &str, needle: &str, more: usize) -> LspPos {
    pos_at(text, text.find(needle).unwrap_or_else(|| panic!("no {needle:?}")) + more, Encoding::Utf16)
}

pub struct Events(Receiver<LspEvent>);

impl Events {
    pub fn new() -> (impl Fn(LspEvent) + Send + Sync + 'static, Events) {
        let (send, receive) = channel();
        (move |event| drop(send.send(event)), Events(receive))
    }

    /// The first event that `pick` wants. The ones before it are dropped.
    pub fn until<T>(&self, what: &str, mut pick: impl FnMut(LspEvent) -> Option<T>) -> T {
        let end = Instant::now() + LIMIT;
        let mut seen = Vec::new();
        loop {
            match self.0.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(event) => {
                    seen.push(format!("{event:.200?}"));
                    if let Some(found) = pick(event) {
                        return found;
                    }
                }
                Err(_) => panic!("never saw {what}; saw {seen:#?}"),
            }
        }
    }

    pub fn ready(&self) -> Capabilities {
        self.until("Ready", |event| match event {
            LspEvent::Ready(caps) => Some(caps),
            _ => None,
        })
    }

    pub fn diagnostics(&self, path: &Path, version: i32) -> Vec<Diagnostic> {
        self.until("diagnostics", |event| match event {
            LspEvent::Diagnostics { path: p, version: v, items } if p == path && v == Some(version) => Some(items),
            _ => None,
        })
    }
}

/// Runs a request and waits for its callback.
pub fn wait<T: Send + 'static>(run: impl FnOnce(Box<dyn FnOnce(Result<T, String>) + Send>) -> RequestId) -> Result<T, String> {
    let (send, receive) = channel();
    run(Box::new(move |answer| drop(send.send(answer))));
    receive.recv_timeout(LIMIT).expect("the callback never ran")
}
