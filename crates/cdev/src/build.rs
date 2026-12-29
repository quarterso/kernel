//! Runs a build and reads what clang, gcc, ld, make and MSVC print, line by line, while it runs.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

use regex::Regex;

pub use crate::plain::Plain;
use crate::plain::{explain, straight};
use crate::proc;
use crate::source::tidy;
use crate::wsl::{Place, place_of};

/// What to run, as typed in a terminal: `make`, or `clang -Wall -o hello hello.c`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildRequest {
    pub command: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildResult {
    /// The command ended with 0 and nothing stopped it.
    pub ok: bool,
    /// The exit code. 128 plus the signal when a signal ended it, -1 when it never started.
    pub code: i32,
    /// Everything it printed, in order, up to 4 MB.
    pub output: String,
    pub diagnostics: Vec<Diagnostic>,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The full path when it can be known. Empty when the tool named no file.
    pub path: PathBuf,
    /// From 1. 0 when the tool named no line.
    pub line: u32,
    pub col: u32,
    pub severity: Severity,
    pub message: String,
    /// `-Wunused-variable`, or `C2065` from MSVC.
    pub flag: Option<String>,
    pub notes: Vec<Note>,
    pub plain: Option<Plain>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
    pub message: String,
}

/// Runs the command. `on_line` gets every line as it is printed. Set `cancel` to stop it and all it started.
pub fn run(
    request: &BuildRequest,
    cancel: &AtomicBool,
    mut on_line: impl FnMut(&str),
) -> BuildResult {
    let place = place_of(&request.cwd);
    let mut env = vec![];
    // The reader below knows English. The person's own setting still wins.
    for (name, value) in [("LC_ALL", "C.UTF-8"), ("VSLANG", "1033")] {
        if !request.env.iter().any(|(n, _)| n == name) {
            env.push((name.to_string(), value.to_string()));
        }
    }
    env.extend(request.env.iter().cloned());

    let mut reader = Reader::new(&request.cwd);
    let mut output = proc::Kept::default();
    let ended = proc::run(
        place.shell(&request.command, &request.cwd, &env),
        "",
        true,
        cancel,
        &mut |_, line| {
            on_line(line);
            output.push(line);
            reader.feed(line);
        },
    );
    match ended {
        Ok(end) => BuildResult {
            ok: end.code == 0 && !end.cancelled,
            code: end.code,
            output: output.text,
            diagnostics: reader.finish(),
            cancelled: end.cancelled,
        },
        Err(error) => {
            let message = if request.cwd.is_dir() {
                format!("The command could not start: {error}")
            } else {
                format!("The folder {} is not there.", request.cwd.display())
            };
            on_line(&message);
            let problem = Diagnostic::bare(Severity::Error, message.clone());
            BuildResult {
                ok: false,
                code: -1,
                output: message,
                diagnostics: vec![problem],
                cancelled: false,
            }
        }
    }
}

/// Reads output that was already captured.
pub fn read(output: &str, cwd: &Path) -> Vec<Diagnostic> {
    let mut reader = Reader::new(cwd);
    output.lines().for_each(|line| reader.feed(line));
    reader.finish()
}

impl Diagnostic {
    fn bare(severity: Severity, message: String) -> Diagnostic {
        Diagnostic {
            path: PathBuf::new(),
            line: 0,
            col: 0,
            severity,
            message,
            flag: None,
            notes: vec![],
            plain: None,
        }
    }
}

/// Turns output lines into diagnostics. Feed it lines as they come.
pub struct Reader {
    place: Place,
    /// Where make is working now. Paths in the output are relative to the last one.
    folders: Vec<PathBuf>,
    found: Vec<Diagnostic>,
    seen: HashSet<(PathBuf, u32, u32, String)>,
    /// "make: Error 1" and friends. They only matter when nothing better explains the failure.
    last_word: Option<Diagnostic>,
    /// The Mac linker names the symbol on one line and the place on a later one.
    mac_undefined: bool,
    /// The last line was a repeat, so its notes are repeats too.
    repeated: bool,
    /// The line before this one. Over a line with a ^ stands the person's own code.
    before: String,
    /// Which of the found ones are an else with no if. clang only says that it expected an expression.
    lone_else: Vec<usize>,
}

const FIRST: &str = ": first defined here";

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($text).expect("a fixed pattern"));
    };
}

pattern!(COLOR, "\x1b\\[[0-9;]*[A-Za-z]");
pattern!(
    PLACED,
    r"^((?:[A-Za-z]:[\\/])?[^:\s][^:]*):(\d+):(?:(\d+):)? *(fatal error|error|warning|note|remark): (.*)$"
);
pattern!(
    MSVC,
    r"^(.+?)\((\d+)(?:,(\d+))?\) ?: (fatal error|error|warning|note)(?: ([A-Z]+\d+))?: (.*)$"
);
pattern!(
    MSVC_LINK,
    r"^(.+?) : (fatal error|error|warning) (LNK\d+): (.*)$"
);
pattern!(
    TOOL,
    r"^(?:\S*[/\\])?([\w.+-]+?)(?:\.exe)?: (fatal error|error|warning): (.*)$"
);
pattern!(FLAG, r"^(.*?) \[(-W[^\]]*)\]$");
pattern!(
    LINKER,
    r"^(?:\S*\bld(?:\.\w+)?(?:\.exe)?: )?(.*?):? ?((?:undefined reference to|multiple definition of|cannot find -l).*)$"
);
pattern!(
    LINK_PLACE,
    r"((?:[A-Za-z]:[\\/])?[^:]+?)(?::(\d+))?(?::\([^)]*\))?$"
);
pattern!(
    LLD_PLACE,
    r"^>>> (referenced by|defined at) (?:.*\()?([^():\s]+):(\d+)\)?"
);
pattern!(MAC_SYMBOL, r#"^  "_?(.+)", referenced from:$"#);
pattern!(MAC_PLACE, r"^      _?(.+) in (.+)$");
pattern!(MAKE_PLACED, r"^([^:\s][^:]*):(\d+): \*\*\* (.*)$");
pattern!(
    MAKE_STOP,
    r"^(?:\S*/)?(?:g|mingw32-)?make(?:\[\d+\])?(?:\.exe)?: \*\*\* (.*)$"
);
pattern!(MAKE_FAILED, r"^\[(?:([^:\]]+):(\d+): )?([^\]]+)\] (.*)$");
pattern!(
    MAKE_CIRCULAR,
    r"^(?:\S*/)?make(?:\[\d+\])?: (Circular .* dependency dropped)\.?$"
);
pattern!(
    MAKE_FOLDER,
    r"^(?:\S*/)?(?:g|mingw32-)?make(?:\[\d+\])?(?:\.exe)?: (Entering|Leaving) directory '(.+)'$"
);
pattern!(
    NOT_FOUND,
    r"^(?:(?:/\S+/)?(?:ba|da|z)?sh: (?:\d+: |line \d+: )?(.+?): (?:command )?not found|(?:\S*/)?make(?:\[\d+\])?: (.+?): No such file or directory|'(.+?)' is not recognized as an internal or external command,?)$"
);

impl Reader {
    pub fn new(cwd: &Path) -> Reader {
        Reader {
            place: place_of(cwd),
            folders: vec![cwd.to_path_buf()],
            found: vec![],
            seen: HashSet::new(),
            last_word: None,
            mac_undefined: false,
            repeated: false,
            before: String::new(),
            lone_else: vec![],
        }
    }

    /// What has been found so far. The plain words come with [`Reader::finish`].
    pub fn found(&self) -> &[Diagnostic] {
        &self.found
    }

    pub fn feed(&mut self, raw: &str) {
        let line = straight(&COLOR.replace_all(raw.trim_end(), ""));
        let line = line.as_str();
        let before = std::mem::replace(&mut self.before, line.to_string());
        if !self.repeated
            && points_at_else(&before, line)
            && self.found.last().is_some_and(|d| d.message.starts_with("expected expression"))
        {
            self.lone_else.push(self.found.len() - 1);
        }
        if let Some(c) = MAKE_FOLDER.captures(line) {
            if &c[1] == "Entering" {
                let folder = self.place.back(&c[2]);
                self.folders.push(folder);
            } else if self.folders.len() > 1 {
                self.folders.pop();
            }
        } else if let Some(c) = PLACED.captures(line) {
            let (message, flag) = split_flag(&c[5]);
            let severity = severity(&c[4]);
            // "ignoring old recipe" only makes sense next to the line before it.
            let severity = if message.starts_with("ignoring old recipe") {
                Severity::Note
            } else {
                severity
            };
            self.add(
                &c[1],
                number(&c[2]),
                c.get(3).map_or(0, |m| number(m.as_str())),
                severity,
                message,
                flag,
            );
        } else if let Some(c) = MSVC.captures(line) {
            let flag = c.get(5).map(|m| m.as_str().to_string());
            self.add(
                &c[1],
                number(&c[2]),
                c.get(3).map_or(0, |m| number(m.as_str())),
                severity(&c[4]),
                c[6].into(),
                flag,
            );
        } else if let Some(c) = MSVC_LINK.captures(line) {
            let found = Diagnostic {
                flag: Some(c[3].into()),
                ..Diagnostic::bare(severity(&c[2]), c[4].into())
            };
            if &c[3] == "LNK1120" {
                self.last_word = Some(found)
            } else {
                self.push(found)
            }
        } else if let Some(c) = MAKE_PLACED.captures(line) {
            self.add(
                &c[1],
                number(&c[2]),
                0,
                Severity::Error,
                stop_words(&c[3]),
                None,
            );
        } else if let Some(c) = MAKE_STOP.captures(line) {
            self.make_stopped(&c[1]);
        } else if let Some(c) = MAKE_CIRCULAR.captures(line) {
            self.push(Diagnostic::bare(Severity::Warning, c[1].into()));
        } else if let Some(c) = NOT_FOUND.captures(line) {
            let name = c.iter().skip(1).flatten().next().map_or("", |m| m.as_str());
            self.push(Diagnostic::bare(
                Severity::Error,
                format!("command not found: {name}"),
            ));
        } else if let Some(c) = LINKER.captures(line) {
            self.linker(&c[1], &c[2]);
        } else if let Some(place) = line.strip_suffix(FIRST) {
            self.first_defined(place);
        } else if let Some(c) = LLD_PLACE.captures(line) {
            self.lld_place(&c[1], &c[2], number(&c[3]));
        } else if let Some(c) = TOOL.captures(line) {
            self.tool(&c[1], severity(&c[2]), &c[3]);
        } else {
            self.mac_linker(line);
        }
    }

    pub fn finish(mut self) -> Vec<Diagnostic> {
        if !self.found.iter().any(|d| d.severity == Severity::Error)
            && let Some(last) = self.last_word.take()
        {
            self.found.push(last);
        }
        for (i, d) in self.found.iter_mut().enumerate() {
            // gcc's words for the same mistake.
            let message = if self.lone_else.contains(&i) { "'else' without a previous 'if'" } else { &d.message };
            d.plain = explain(message).map(|mut plain| {
                if let Some(header) = d.notes.iter().find_map(|n| named_header(&n.message)) {
                    plain.try_this = format!(
                        "Add #include {header} at the top. The compiler names that header itself."
                    );
                }
                plain
            });
        }
        self.found
    }

    fn resolve(&self, path: &str) -> PathBuf {
        let path = self.place.back(path);
        match self.folders.last() {
            // An absolute path replaces the folder, which is how join works.
            Some(folder) => tidy(&folder.join(path)),
            None => path,
        }
    }

    fn add(
        &mut self,
        path: &str,
        line: u32,
        col: u32,
        severity: Severity,
        message: String,
        flag: Option<String>,
    ) {
        let path = self.resolve(path);
        if severity == Severity::Note
            && let Some(last) = self.found.last_mut()
        {
            // gcc says this after the first unknown name. It is about gcc, not about the code.
            if !self.repeated
                && !message.starts_with("each undeclared identifier is reported only once")
            {
                last.notes.push(Note {
                    path,
                    line,
                    col,
                    message,
                });
            }
            return;
        }
        self.push(Diagnostic {
            path,
            line,
            col,
            severity,
            message,
            flag,
            notes: vec![],
            plain: None,
        });
    }

    /// A header's warning comes again for every file that includes it. Once is enough.
    fn push(&mut self, found: Diagnostic) {
        self.repeated = !self.seen.insert((
            found.path.clone(),
            found.line,
            found.col,
            found.message.clone(),
        ));
        if !self.repeated {
            self.found.push(found);
        }
    }

    fn make_stopped(&mut self, words: &str) {
        let words = stop_words(words);
        let Some(c) = MAKE_FAILED.captures(&words) else {
            return self.push(Diagnostic::bare(Severity::Error, words));
        };
        // Each make in a chain says this. The first one is closest to the trouble.
        if self.last_word.is_none() {
            let path = c
                .get(1)
                .map(|m| self.resolve(m.as_str()))
                .unwrap_or_default();
            let line = c.get(2).map_or(0, |m| number(m.as_str()));
            let message = format!("The recipe for {} failed: {}", &c[3], &c[4]);
            self.last_word = Some(Diagnostic {
                path,
                line,
                ..Diagnostic::bare(Severity::Error, message)
            });
        }
    }

    fn linker(&mut self, before: &str, message: &str) {
        let (message, rest) = message.split_once("; ").unwrap_or((message, ""));
        let (path, line, inside) = self.link_place(before);
        self.push(Diagnostic {
            path,
            line,
            ..Diagnostic::bare(Severity::Error, message.into())
        });
        if let Some(object) = inside {
            self.link_note(PathBuf::new(), 0, format!("in {object}"));
        }
        if let Some(first) = rest.strip_suffix(FIRST) {
            self.first_defined(first);
        }
    }

    fn first_defined(&mut self, place: &str) {
        let (path, line, inside) = self.link_place(place);
        let object = inside.map(|o| format!(" in {o}")).unwrap_or_default();
        self.link_note(path, line, format!("first defined here{object}"));
    }

    fn link_note(&mut self, path: PathBuf, line: u32, message: String) {
        if let (false, Some(last)) = (self.repeated, self.found.last_mut()) {
            last.notes.push(Note {
                path,
                line,
                col: 0,
                message,
            });
        }
    }

    /// "main.o:main.c:(.text+0x5)", "/home/me/main.c:5" and "/home/me/main.c:5:(.text+0x1d)" all name main.c.
    /// Without debug info only the object file is known. That is not a file to open, so it comes back by name.
    fn link_place(&self, before: &str) -> (PathBuf, u32, Option<String>) {
        let source = before.split_once(".o:").map_or(before, |(_, rest)| {
            if rest.starts_with('(') { before } else { rest }
        });
        let Some(c) = LINK_PLACE.captures(source) else {
            return (PathBuf::new(), 0, None);
        };
        if [".o", ".obj", ".a", ".so"]
            .iter()
            .any(|e| c[1].ends_with(e))
        {
            return (PathBuf::new(), 0, Some(c[1].to_string()));
        }
        (
            self.resolve(&c[1]),
            c.get(2).map_or(0, |m| number(m.as_str())),
            None,
        )
    }

    fn lld_place(&mut self, role: &str, path: &str, line: u32) {
        let path = self.resolve(path);
        if let Some(last) = self.found.last_mut() {
            if last.line == 0 {
                (last.path, last.line) = (path, line);
            } else {
                last.notes.push(Note {
                    path,
                    line,
                    col: 0,
                    message: role.into(),
                });
            }
        }
    }

    fn tool(&mut self, tool: &str, severity: Severity, message: &str) {
        let (message, flag) = split_flag(message);
        let found = Diagnostic {
            flag,
            ..Diagnostic::bare(severity, message)
        };
        let summary = found.message.starts_with("linker command failed")
            || found.message.starts_with("ld returned");
        if summary || (tool == "ld" && found.message.starts_with("symbol(s) not found")) {
            self.last_word.get_or_insert(found);
        } else {
            self.push(found);
        }
    }

    fn mac_linker(&mut self, line: &str) {
        if line.starts_with("Undefined symbols for architecture") {
            self.mac_undefined = true;
        } else if let (true, Some(c)) = (self.mac_undefined, MAC_SYMBOL.captures(line)) {
            self.push(Diagnostic::bare(
                Severity::Error,
                format!("undefined symbol: {}", &c[1]),
            ));
        } else if let (true, false, Some(c)) =
            (self.mac_undefined, self.repeated, MAC_PLACE.captures(line))
        {
            let message = format!("used in {}, in {}", &c[1], &c[2]);
            if let Some(last) = self.found.last_mut() {
                last.notes.push(Note {
                    path: PathBuf::new(),
                    line: 0,
                    col: 0,
                    message,
                });
            }
        } else if let Some(name) = line
            .strip_prefix("duplicate symbol '")
            .and_then(|r| r.strip_suffix("' in:"))
        {
            self.mac_undefined = false;
            let name = name.strip_prefix('_').unwrap_or(name);
            self.push(Diagnostic::bare(
                Severity::Error,
                format!("duplicate symbol '{name}'"),
            ));
        } else if let Some(rest) = line.strip_prefix("ld: ") {
            self.mac_undefined = false;
            if rest.starts_with("library ") {
                self.push(Diagnostic::bare(Severity::Error, rest.into()));
            }
        }
    }
}

/// Does the ^ stand under the word else? `code` is the line above it.
fn points_at_else(code: &str, marks: &str) -> bool {
    let Some(at) = marks.chars().position(|c| c == '^') else {
        return false;
    };
    let rest: String = code.chars().skip(at).take(5).collect();
    marks.chars().take(at).all(|c| " |~".contains(c))
        && rest.strip_prefix("else").is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

fn severity(word: &str) -> Severity {
    match word {
        "warning" => Severity::Warning,
        "note" | "remark" => Severity::Note,
        _ => Severity::Error,
    }
}

fn number(digits: &str) -> u32 {
    digits.parse().unwrap_or(0)
}

/// `message [-Werror,-Wunused-variable]` is the message and `-Wunused-variable`.
fn split_flag(message: &str) -> (String, Option<String>) {
    let Some(c) = FLAG.captures(message) else {
        return (message.trim_end().to_string(), None);
    };
    let last = c[2].rsplit(',').next().unwrap_or_default();
    // gcc writes -Werror=unused-variable and -Wformat= for the same two.
    let name = last
        .strip_prefix("-Werror=")
        .map_or(last.to_string(), |n| format!("-W{n}"));
    (
        c[1].to_string(),
        Some(name.trim_end_matches('=').to_string()),
    )
}

fn stop_words(message: &str) -> String {
    let message = message.trim_end();
    message
        .strip_suffix("Stop.")
        .unwrap_or(message)
        .trim_end()
        .trim_end_matches('.')
        .to_string()
}

/// clang and gcc both add a note with the header when they know the function.
fn named_header(note: &str) -> Option<&str> {
    if !note.starts_with("include ") && !note.contains("did you forget to '#include") {
        return None;
    }
    let start = note.find('<')?;
    let end = note[start..].find('>')? + start;
    Some(&note[start..=end])
}
