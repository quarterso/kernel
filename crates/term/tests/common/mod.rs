//! A terminal with a real child, and the events it gave.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use quarter_term::{Screen, TermConfig, TermEvent, Terminal};

pub struct Session {
    pub term: Terminal,
    pub events: Arc<Mutex<Vec<TermEvent>>>,
}

pub fn config(program: &str, args: &[&str]) -> TermConfig {
    TermConfig {
        program: Some(program.into()),
        args: args.iter().map(|a| a.to_string()).collect(),
        scrollback: 1000,
        ..TermConfig::default()
    }
}

pub fn start(config: TermConfig) -> Session {
    let events = Arc::new(Mutex::new(Vec::new()));
    let seen = events.clone();
    let term = Terminal::spawn(config, move |e| seen.lock().unwrap().push(e)).unwrap();
    Session { term, events }
}

/// A shell script in an 80 by 24 terminal.
pub fn sh(script: &str) -> Session {
    start(config("sh", &["-c", script]))
}

impl Session {
    #[track_caller]
    pub fn until(&self, what: &str, done: impl Fn(&Screen) -> bool) -> Screen {
        let begun = Instant::now();
        loop {
            let screen = self.term.snapshot();
            if done(&screen) {
                return screen;
            }
            let late = begun.elapsed() > Duration::from_secs(20);
            assert!(!late, "never came: {what}\nscreen:\n{}\nevents: {:?}", screen.text(), self.events.lock().unwrap());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    pub fn until_text(&self, text: &str) -> Screen {
        self.until(text, |s| s.text().contains(text))
    }

    /// Waits for the end. The screen then holds all the output.
    #[track_caller]
    pub fn finish(&self) -> (Option<i32>, Screen) {
        let code = |s: &Session| s.events.lock().unwrap().iter().find_map(|e| match e {
            TermEvent::Exited(code) => Some(*code),
            _ => None,
        });
        self.until("the exit", |_| code(self).is_some());
        // Looked at again: the screen above was taken before the exit was seen, and the last output can have come in between.
        (code(self).unwrap(), self.term.snapshot())
    }

    pub fn saw(&self, event: &TermEvent) -> bool {
        self.events.lock().unwrap().contains(event)
    }
}
