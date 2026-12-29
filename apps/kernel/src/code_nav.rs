//! The editor's jobs from the command line, answered by clangd with the project's own `compile_commands.json`:
//! `definition`, `references`, `find-function`, `rename-symbol`, `quick-fix` and `include-check`.
//!
//! clangd asks the compiler the database names, so a folder must be trusted in the Kernel window first. Every C file of the
//! tree that spells the name is opened before the question is asked, so no answer depends on how far an index got. A source
//! file that is not in the database, and a place that spells the name in code but is not among the uses (`#if` branches that
//! are off, another thing with the same name), is said and ends with 5: it is not silently left out.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use quarter_lsp::{Client, Diagnostic, Encoding, Location, LspEvent, LspPos, Severity, StartOptions, WorkspaceEdit, apply_edits, servers_for};

use crate::field;

pub const USAGE: &str = "kernel-cli definition FILE:LINE:COLUMN [--repo FOLDER]\nkernel-cli references FILE:LINE:COLUMN [--repo FOLDER]\nkernel-cli find-function NAME [--repo FOLDER]\nkernel-cli rename-symbol FILE:LINE:COLUMN NEW [--apply] [--only-these] [--repo FOLDER]\nkernel-cli quick-fix FILE [--apply N] [--repo FOLDER]\nkernel-cli include-check FILE [--macro NAME] [--repo FOLDER]\n\nLine and column start at 1. FILE is from the project's top folder. The project needs compile_commands.json (top or build/). With a chosen CMake preset, only the one in the build folder of that preset counts.\nExit 0 done, 3 a fault was found, 5 not checked or not all seen, 2 bad input.";

pub fn definition_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(look(args, false))
}
pub fn references_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(look(args, true))
}
pub fn find_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(find(args))
}
pub fn rename_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(rename(args))
}
pub fn fix_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(fix(args))
}
pub fn include_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(includes(args))
}

const MOST_OPEN: usize = 200;

fn is_source(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()), Some("c" | "cc" | "cpp" | "cxx"))
}
fn is_c_like(p: &Path) -> bool {
    is_source(p) || matches!(p.extension().and_then(|e| e.to_str()), Some("h" | "hh" | "hpp" | "hxx" | "inc"))
}

/// Files that name symbols and that clangd cannot change: assembly and linker scripts.
fn is_linked(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()), Some("s" | "S" | "asm" | "ld" | "lds" | "ldscript" | "sx" | "icf" | "sct"))
}

const UNLISTED: &str = "is not in compile_commands.json";
const BY_HAND: &str = "is assembly, a linker script or inline assembly, which a rename cannot change";

/// Every C or C++ file of the tree. Links are not followed.
fn tree(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    if depth > 24 || out.len() > 20_000 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<_> = rd.flatten().collect();
    all.sort_by_key(std::fs::DirEntry::file_name);
    for e in all {
        let Ok(kind) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if kind.is_dir() && !name.starts_with('.') && name != "CMakeFiles" {
            tree(&e.path(), depth + 1, out);
        } else if kind.is_file() && (is_c_like(&e.path()) || is_linked(&e.path())) {
            out.push(e.path());
        }
    }
}

/// The text with comments and the inside of strings and characters blanked, byte for byte.
pub(crate) fn code_only(text: &str) -> String {
    blanked(text, false)
}

fn blanked(text: &str, keep_strings: bool) -> String {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for c in &mut out[from..to] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        let two = &b[i..(i + 2).min(b.len())];
        if two == b"//" {
            let mut j = i;
            while j < b.len() && !(b[j] == b'\n' && b[j - 1] != b'\\') {
                j += 1;
            }
            blank(&mut out, i, j);
            i = j;
        } else if two == b"/*" {
            let j = text[i + 2..].find("*/").map_or(b.len(), |k| i + 2 + k + 2);
            blank(&mut out, i, j);
            i = j;
        } else if b[i] == b'"' || (b[i] == b'\'' && !(i > 0 && b[i - 1].is_ascii_alphanumeric())) {
            let q = b[i];
            let mut j = i + 1;
            while j < b.len() && b[j] != q && b[j] != b'\n' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            if !keep_strings {
                blank(&mut out, i + 1, j.min(b.len()));
            }
            i = j.min(b.len()) + 1;
        } else {
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

/// (line from 0, byte column) of each place `name` stands as a whole word.
fn spellings(code: &str, name: &str) -> Vec<(u32, usize)> {
    let mut out = vec![];
    for (n, line) in code.lines().enumerate() {
        for (at, _) in line.match_indices(name) {
            let b = line.as_bytes();
            if (at == 0 || !word_byte(b[at - 1])) && b.get(at + name.len()).is_none_or(|c| !word_byte(*c)) {
                out.push((n as u32, at));
            }
        }
    }
    out
}

/// Words whose parentheses name symbols in strings: inline assembly and the alias attributes.
const ASM_WORDS: [&str; 11] = ["asm", "__asm", "__asm__", "__ASM", "alias", "__alias", "__alias__", "ifunc", "__ifunc__", "weakref", "__weakref__"];

/// What the macros of the whole tree make of them.
struct Asm {
    /// The words above, and the macros that stand for one or hand a parameter into one.
    words: BTreeSet<String>,
    /// Macros that turn a parameter into a string there, so a name given to them is not a use clangd changes.
    stringify: BTreeSet<String>,
    /// Every name written inside one of those parentheses, and what those macros stand for.
    used: BTreeSet<String>,
}

/// (name, parameters, body) of each macro, from a text whose comments are blanked.
fn macros(kept: &str) -> Vec<(String, Vec<String>, String)> {
    let joined = kept.replace("\\\r\n", " ").replace("\\\n", " ");
    joined
        .lines()
        .filter_map(|l| {
            let r = l.trim_start().strip_prefix('#')?.trim_start().strip_prefix("define")?.trim_start();
            let (name, rest) = r.split_at(r.bytes().position(|c| !word_byte(c)).unwrap_or(r.len()));
            let (params, body): (Vec<String>, &str) = match rest.strip_prefix('(').and_then(|x| x.split_once(')')) {
                Some((p, body)) => (p.split(',').map(|p| p.trim().to_string()).collect(), body),
                None => (vec![], rest),
            };
            (!name.is_empty()).then(|| (name.to_string(), params, body.to_string()))
        })
        .collect()
}

fn identifiers(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| !w.is_empty())
}

fn line_starts(code: &str) -> Vec<usize> {
    let mut at = 0;
    code.split_inclusive('\n')
        .map(|l| {
            let from = at;
            at += l.len();
            from
        })
        .collect()
}

/// From the opening to the closing parenthesis (or brace) after each of these words, in code without strings.
fn spans(code: &str, words: &BTreeSet<String>) -> Vec<(usize, usize)> {
    let (b, starts) = (code.as_bytes(), line_starts(code));
    let mut out = vec![];
    for word in words {
        for (line, col) in spellings(code, word) {
            let mut i = starts[line as usize] + col + word.len();
            loop {
                while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'\\') {
                    i += 1;
                }
                let n = b[i..].iter().take_while(|c| word_byte(**c)).count();
                if !matches!(&b[i..i + n], b"volatile" | b"__volatile__" | b"__volatile" | b"__VOLATILE" | b"goto" | b"inline" | b"__inline__") {
                    break;
                }
                i += n;
            }
            let (open, close) = match b.get(i) {
                Some(b'(') => (b'(', b')'),
                Some(b'{') => (b'{', b'}'),
                _ => continue,
            };
            let (mut depth, mut j) = (0u32, i);
            while j < b.len() {
                if b[j] == open {
                    depth += 1;
                } else if b[j] == close {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                j += 1;
            }
            out.push((i, j));
        }
    }
    out
}

/// Reads the macros of every C file of the tree: a name may be written in one file and reach assembly in another.
fn assembly(texts: &[&str]) -> Asm {
    let all: Vec<(String, Vec<String>, String)> = texts.iter().flat_map(|t| macros(&blanked(t, true))).map(|(n, p, body)| (n, p, code_only(&body))).collect();
    let mut a = Asm { words: ASM_WORDS.iter().map(|w| w.to_string()).collect(), stringify: BTreeSet::new(), used: BTreeSet::new() };
    loop {
        let before = a.words.len() + a.stringify.len();
        for (name, params, body) in &all {
            if params.is_empty() {
                if identifiers(body).any(|w| a.words.contains(w)) {
                    a.words.insert(name.clone());
                }
                continue;
            }
            for (from, to) in spans(body, &a.words) {
                let inside = &body[from..to];
                if identifiers(inside).any(|w| params.iter().any(|p| p == w)) {
                    a.words.insert(name.clone());
                    if params.iter().any(|p| inside.contains(&format!("#{p}"))) {
                        a.stringify.insert(name.clone());
                    }
                }
            }
        }
        if a.words.len() + a.stringify.len() == before {
            break;
        }
    }
    for text in texts {
        let code = code_only(text);
        for (from, to) in spans(&code, &a.words) {
            a.used.extend(identifiers(&code[from..to]).map(String::from));
        }
    }
    loop {
        let before = a.used.len();
        for (name, _, body) in &all {
            if a.used.contains(name) {
                a.used.extend(identifiers(body).map(String::from));
            }
        }
        if a.used.len() == before {
            return a;
        }
    }
}

/// Whether this file names `name` for assembly or an alias, which a rename cannot change. A string elsewhere is only text.
fn asm_names(text: &str, code: &str, name: &str, a: &Asm) -> bool {
    // `\n` and `\t` before a name would otherwise read as a part of it.
    let kept = blanked(text, true).replace("\\n", "  ").replace("\\t", "  ");
    let starts = line_starts(code);
    let within = |spans: &[(usize, usize)], (line, col): (u32, usize)| {
        let at = starts.get(line as usize).map_or(0, |s| s + col);
        spans.iter().any(|(from, to)| at > *from && at < *to)
    };
    let in_code = spellings(code, name);
    let words = spans(code, &a.words);
    if spellings(&kept, name).into_iter().any(|s| !in_code.contains(&s) && within(&words, s)) {
        return true;
    }
    let stringify = spans(code, &a.stringify);
    in_code.iter().any(|s| within(&stringify, *s))
        || macros(&kept).iter().any(|(m, _, body)| a.used.contains(m) && spellings(body, name).len() > spellings(&code_only(body), name).len())
}

fn column(line: &str, byte: usize, enc: Encoding) -> u32 {
    let head = &line[..byte.min(line.len())];
    match enc {
        Encoding::Utf8 => head.len() as u32,
        _ => head.encode_utf16().count() as u32,
    }
}

fn root_of(o: &field::Opts) -> Result<PathBuf, String> {
    let r = o.one("repo")?.unwrap_or(".");
    let root = crate::place::real(r).map_err(|e| format!("{r}: {e}"))?;
    if !root.is_dir() {
        return Err(format!("{r} is not a folder"));
    }
    Ok(root)
}

/// A file of the project: it must stand inside the top folder, also after links.
fn inside(root: &Path, file: &str) -> Result<PathBuf, String> {
    let p = crate::place::real(root.join(file)).map_err(|e| format!("{file}: {e}"))?;
    if !p.starts_with(root) || !p.is_file() {
        return Err(format!("{file} is not a file of this project"));
    }
    Ok(p)
}

fn shown(root: &Path, p: &Path) -> String {
    crate::place::below(root, p).unwrap_or_else(|| p.display().to_string())
}

/// The files the database lists, and the command of each.
fn database(root: &Path) -> Result<BTreeMap<PathBuf, (PathBuf, Vec<String>)>, String> {
    let look = crate::cmake_build::look(root);
    let of_preset = look.as_ref().and_then(|l| l.database.as_ref()).map(|d| d.join("compile_commands.json"));
    // Only the database of the chosen preset has its flags. The one of a different build would give wrong answers in silence.
    let plain = ["compile_commands.json", "build/compile_commands.json"];
    let places: Vec<PathBuf> = of_preset.map_or_else(|| plain.iter().map(|n| root.join(n)).collect(), |one| vec![one]);
    let at = places.into_iter().find(|p| p.is_file()).ok_or_else(|| match look.map(|l| l.chosen) {
        Some(Some(name)) => {
            let other = plain.iter().find(|n| root.join(n).is_file()).map_or_else(String::new, |n| format!(". {n} may be of a different build, so it is not used"));
            format!("the preset {name} has no compile_commands.json yet: build it once, with CMAKE_EXPORT_COMPILE_COMMANDS ON in the preset{other}")
        }
        Some(None) => "this project has CMake presets and none is chosen: choose one in the Kernel window".to_string(),
        None => "there is no compile_commands.json here or in build/ (CMake: -DCMAKE_EXPORT_COMPILE_COMMANDS=ON)".to_string(),
    })?;
    let text = field::read_text(&at.display().to_string())?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", at.display()))?;
    let mut out = BTreeMap::new();
    for e in v.as_array().ok_or("compile_commands.json is not a list")? {
        let Some(file) = e["file"].as_str() else { continue };
        // This is read before the folder is trusted: a name on another computer is not looked for.
        let Some(dir) = quarter_engine::reach::near(root, e["directory"].as_str().unwrap_or(".")) else { continue };
        let Some(at) = quarter_engine::reach::near(&dir, file) else { continue };
        let args: Vec<String> = match e["arguments"].as_array() {
            Some(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
            // On Windows a backslash in the command is a part of a path, and clangd splits it so too.
            None if cfg!(windows) => quarter_lsp::windows_words(e["command"].as_str().unwrap_or_default()),
            None => split(e["command"].as_str().unwrap_or_default()),
        };
        if let Ok(f) = crate::place::real(at) {
            out.insert(f, (dir, args));
        }
    }
    Ok(out)
}

fn split(s: &str) -> Vec<String> {
    let (mut out, mut word, mut quote, mut any) = (vec![], String::new(), None::<char>, false);
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', q) if q != Some('\'') => {
                word.extend(chars.next());
                any = true;
            }
            (c, Some(q)) if c == q => quote = None,
            ('"' | '\'', None) => (quote, any) = (Some(c), true),
            (c, None) if c.is_whitespace() => {
                if any {
                    out.push(std::mem::take(&mut word));
                }
                any = false;
            }
            (c, _) => {
                word.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(word);
    }
    out
}

struct Session {
    client: Client,
    rx: Receiver<LspEvent>,
    diagnostics: HashMap<PathBuf, (Option<i32>, Vec<Diagnostic>)>,
    encoding: Encoding,
    open: BTreeSet<PathBuf>,
}

impl Session {
    fn start(root: &Path) -> Result<Session, String> {
        crate::run_task::trusted(root)?;
        let spec = servers_for("c").into_iter().next().ok_or("no C server is known")?;
        let (tx, rx) = channel();
        let options = StartOptions { database: crate::cmake_build::look(root).and_then(|l| l.database), ..StartOptions::default() };
        let client = Client::start_with(spec, root, options, move |e| {
            let _ = tx.send(e);
        })?;
        let mut s = Session { client, rx, diagnostics: HashMap::new(), encoding: Encoding::default(), open: BTreeSet::new() };
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            match s.rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(LspEvent::Ready(c)) => {
                    s.encoding = c.encoding;
                    return Ok(s);
                }
                Ok(LspEvent::Exited(why)) => return Err(why),
                Ok(_) => {}
                Err(_) => return Err("clangd did not start in a minute".into()),
            }
        }
    }

    /// Waits for the problems of a file, those of this version of its text when the server says the version.
    fn wait_for(&mut self, path: &Path) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(60);
        while !self.diagnostics.contains_key(path) {
            match self.rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(LspEvent::Diagnostics { path, version, items }) => {
                    self.diagnostics.insert(path, (version, items));
                }
                Ok(LspEvent::Exited(why)) => return Err(why),
                Ok(_) => {}
                Err(_) => return Err(format!("clangd did not finish reading {} in a minute", path.display())),
            }
        }
        Ok(())
    }

    fn open(&mut self, path: &Path) -> Result<(), String> {
        if self.open.insert(path.to_path_buf()) {
            let text = field::read_text(&path.display().to_string())?;
            let language = if matches!(path.extension().and_then(|e| e.to_str()), Some("c" | "h")) { "c" } else { "cpp" };
            self.client.did_open(path, language, &text);
            self.wait_for(path)?;
        }
        Ok(())
    }

    /// Waits until the server has said for two seconds that it works on nothing.
    fn settle(&mut self) -> Result<(), String> {
        let until = Instant::now() + Duration::from_secs(120);
        let mut quiet = Instant::now();
        while quiet.elapsed() < Duration::from_secs(2) {
            if self.client.indexing().is_some() {
                quiet = Instant::now();
            }
            if Instant::now() > until {
                return Err("clangd was still indexing after two minutes".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    fn ask<T: Send + 'static>(&self, send: impl FnOnce(&Client, Box<dyn FnOnce(Result<T, String>) + Send>)) -> Result<T, String> {
        let (tx, rx) = channel();
        send(&self.client, Box::new(move |r| {
            let _ = tx.send(r);
        }));
        rx.recv_timeout(Duration::from_secs(30)).map_err(|_| "clangd did not answer".to_string())?
    }
}

struct Place {
    file: PathBuf,
    name: String,
    pos: (u32, usize),
}

fn place(root: &Path, spec: &str) -> Result<Place, String> {
    let bad = || format!("\"{spec}\" is not FILE:LINE:COLUMN");
    let mut parts = spec.rsplitn(3, ':');
    let col: usize = parts.next().and_then(|s| s.parse().ok()).filter(|n| *n > 0).ok_or_else(bad)?;
    let line: u32 = parts.next().and_then(|s| s.parse().ok()).filter(|n| *n > 0).ok_or_else(bad)?;
    let file = inside(root, parts.next().ok_or_else(bad)?)?;
    let text = field::read_text(&file.display().to_string())?;
    let l = text.lines().nth(line as usize - 1).ok_or_else(|| format!("{spec}: the file has no line {line}"))?;
    let at = l.char_indices().nth(col - 1).map(|c| c.0).ok_or_else(|| format!("{spec}: line {line} is shorter than that"))?;
    let b = l.as_bytes();
    if !word_byte(b[at]) {
        return Err(format!("{spec}: there is no name there"));
    }
    let from = (0..at).rev().take_while(|i| word_byte(b[*i])).last().unwrap_or(at);
    let to = (at..b.len()).take_while(|i| word_byte(b[*i])).last().unwrap_or(at) + 1;
    Ok(Place { file, name: l[from..to].to_string(), pos: (line - 1, from) })
}

/// The files of the tree that spell the name in code, with the places; and the source files among them that the database
/// does not list.
type Spelled = (BTreeMap<PathBuf, (String, Vec<(u32, usize)>)>, Vec<(PathBuf, &'static str)>);

fn spelled(root: &Path, name: &str, listed: &BTreeMap<PathBuf, (PathBuf, Vec<String>)>) -> Result<Spelled, String> {
    let mut files = vec![];
    tree(root, 0, &mut files);
    let (mut with, mut unlisted) = (BTreeMap::new(), vec![]);
    let read: Vec<(PathBuf, std::io::Result<String>)> = files.into_iter().map(|f| {
        let text = std::fs::read_to_string(&f);
        (f, text)
    }).collect();
    let asm = assembly(&read.iter().filter(|(f, _)| !is_linked(f)).filter_map(|(_, t)| t.as_deref().ok()).collect::<Vec<_>>());
    for (f, text) in read {
        let Ok(text) = text else {
            unlisted.push((f, UNLISTED));
            continue;
        };
        if !text.contains(name) {
            continue;
        }
        let code = code_only(&text);
        let at = spellings(&code, name);
        let in_asm = !is_linked(&f) && asm_names(&text, &code, name, &asm);
        if in_asm || (is_linked(&f) && !at.is_empty()) {
            unlisted.push((f.clone(), BY_HAND));
        }
        if at.is_empty() || is_linked(&f) {
            continue;
        }
        if is_source(&f) && !listed.contains_key(&f) {
            unlisted.push((f, UNLISTED));
        } else {
            with.insert(f, (text, at));
        }
    }
    if with.len() > MOST_OPEN {
        return Err(format!("{} files spell {name}: more than the {MOST_OPEN} this command opens", with.len()));
    }
    Ok((with, unlisted))
}

fn position(s: &Session, p: &Place) -> Result<LspPos, String> {
    let text = field::read_text(&p.file.display().to_string())?;
    let line = text.lines().nth(p.pos.0 as usize).unwrap_or_default();
    Ok(LspPos::new(p.pos.0, column(line, p.pos.1, s.encoding)))
}

fn prepare(root: &Path, p: &Place) -> Result<(Session, Spelled), String> {
    let listed = database(root)?;
    if is_source(&p.file) && !listed.contains_key(&p.file) {
        return Err(format!("{} is not in compile_commands.json, so its flags are not known", shown(root, &p.file)));
    }
    let found = spelled(root, &p.name, &listed)?;
    let mut s = Session::start(root)?;
    // Sources first: a header is then read with the flags of a file that includes it.
    for f in found.0.keys().filter(|f| is_source(f)).chain(found.0.keys().filter(|f| !is_source(f))) {
        s.open(f)?;
    }
    s.open(&p.file)?;
    s.settle()?;
    Ok((s, found))
}

fn line_of(root: &Path, l: &Location) -> String {
    let text = std::fs::read_to_string(&l.path).unwrap_or_default();
    let line = text.lines().nth(l.range.start.line as usize).unwrap_or_default();
    format!("  {}:{}  {}\n", shown(root, &l.path), l.range.start.line + 1, line.trim())
}

fn look(args: &[String], uses: bool) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo"], &[], USAGE)?;
    let root = root_of(&o)?;
    let p = place(&root, &o.files(1, USAGE)?[0])?;
    let (s, (files, unlisted)) = prepare(&root, &p)?;
    let pos = position(&s, &p)?;
    let file = p.file.clone();
    let mut found: Vec<Location> = s.ask(|c, done| {
        if uses {
            c.references(&file, pos, true, done);
        } else {
            c.definition(&file, pos, done);
        }
    })?;
    found.sort_by(|a, b| (&a.path, a.range.start).cmp(&(&b.path, b.range.start)));
    found.dedup();
    if found.is_empty() {
        return Ok((format!("Not checked: clangd knows no {} of {}.\n", if uses { "use" } else { "definition" }, p.name), 5));
    }
    let mut t = format!("{} of {} ({}):\n", if uses { "Declaration and uses" } else { "Definition" }, p.name, found.len());
    for l in &found {
        t += &line_of(&root, l);
    }
    let mut code = 0;
    if uses {
        let mut other = vec![];
        for (f, (text, at)) in &files {
            for (line, byte) in at {
                let col = column(text.lines().nth(*line as usize).unwrap_or_default(), *byte, s.encoding);
                if !found.iter().any(|l| &l.path == f && l.range.start == LspPos::new(*line, col)) {
                    other.push(format!("  {}:{}  {}\n", shown(&root, f), line + 1, text.lines().nth(*line as usize).unwrap_or_default().trim()));
                }
            }
        }
        if !other.is_empty() {
            code = 5;
            t += &format!("Not counted, but the name is spelled here ({}): another thing of that name, or code that is switched off by #if:\n{}", other.len(), other.concat());
        }
        for (f, why) in &unlisted {
            code = 5;
            t += &format!("Not checked: {} spells {} and {why}\n", shown(&root, f), p.name);
        }
    }
    Ok((t, code))
}

fn find(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo"], &[], USAGE)?;
    let root = root_of(&o)?;
    let name = o.files(1, USAGE)?[0].clone();
    if name.is_empty() || !name.bytes().all(word_byte) {
        return Err(format!("\"{name}\" is not a name"));
    }
    let listed = database(&root)?;
    let (files, unlisted) = spelled(&root, &name, &listed)?;
    let mut s = Session::start(&root)?;
    let mut t = String::new();
    let mut count = 0;
    // Each file's outline says which function of that name has its body there.
    for f in files.keys() {
        s.open(f)?;
        let file = f.clone();
        let symbols: Vec<quarter_lsp::Symbol> = s.ask(|c, done| {
            c.document_symbols(&file, done);
        })?;
        let mut queue = symbols;
        while let Some(sym) = queue.pop() {
            let last = sym.name.rsplit("::").next().unwrap_or_default();
            // A declaration has no brace in its range; a definition has its body there.
            let body = files[f].0.lines().skip(sym.range.start.line as usize).take((sym.range.end.line - sym.range.start.line) as usize + 1).any(|l| l.contains('{'));
            if last == name && body {
                count += 1;
                t += &format!("  {}:{}  {}\n", shown(&root, f), sym.selection.start.line + 1, files[f].0.lines().nth(sym.selection.start.line as usize).unwrap_or_default().trim());
            }
            queue.extend(sym.children);
        }
    }
    let mut code = if count == 0 { 5 } else { 0 };
    let mut t = if count == 0 { format!("Not checked: no body of {name} was found in the files of this project.\n") } else { format!("{name} is defined here ({count}):\n{t}") };
    for (f, why) in &unlisted {
        code = 5;
        t += &format!("Not checked: {} spells {name} and {why}\n", shown(&root, f));
    }
    Ok((t, code))
}

/// Writes the edits, all or none: every new text is made before the first file is changed.
fn write(root: &Path, edit: &WorkspaceEdit, enc: Encoding) -> Result<Vec<PathBuf>, String> {
    let mut new: BTreeMap<PathBuf, (String, String)> = BTreeMap::new();
    for f in &edit.files {
        let real = crate::place::real(&f.path).map_err(|e| format!("{}: {e}", f.path.display()))?;
        if !real.starts_with(root) {
            return Err(format!("{} is outside the project: nothing was changed", real.display()));
        }
        let text = field::read_text(&real.display().to_string())?;
        if new.contains_key(&real) {
            return Err(format!("{} is named twice: nothing was changed", real.display()));
        }
        let after = apply_edits(&text, &f.edits, enc)?;
        new.insert(real, (text, after));
    }
    for (path, (_, after)) in &new {
        std::fs::write(path, after).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(new.into_keys().collect())
}

const WORDS: &str = " auto break case char const continue default do double else enum extern float for goto if inline int long register restrict return short signed sizeof static struct switch typedef union unsigned void volatile while class new delete this template namespace public private protected bool true false nullptr ";

fn rename(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo"], &["apply", "only-these"], USAGE)?;
    let root = root_of(&o)?;
    let [at, new] = o.files(2, USAGE)? else { unreachable!() };
    let p = place(&root, at)?;
    if new.is_empty() || !new.bytes().all(word_byte) || new.starts_with(|c: char| c.is_ascii_digit()) || WORDS.contains(&format!(" {new} ")) {
        return Err(format!("\"{new}\" cannot be a name"));
    }
    let (s, (files, unlisted)) = prepare(&root, &p)?;
    let pos = position(&s, &p)?;
    let (file, to) = (p.file.clone(), new.clone());
    let edit: WorkspaceEdit = s.ask(|c, done| {
        c.rename(&file, pos, &to, done);
    })?;
    if edit.files.is_empty() {
        return Ok((format!("Not checked: clangd would change nothing for {}.\n", p.name), 5));
    }
    let mut t = format!("Rename {} to {new}:\n", p.name);
    let mut changed = BTreeSet::new();
    let mut clash = vec![];
    for f in &edit.files {
        let real = crate::place::real(&f.path).map_err(|e| e.to_string())?;
        let text = field::read_text(&real.display().to_string())?;
        for e in &f.edits {
            changed.insert((real.clone(), e.range.start.line));
            t += &format!("  {}:{}  {}\n", shown(&root, &real), e.range.start.line + 1, text.lines().nth(e.range.start.line as usize).unwrap_or_default().trim());
        }
        if !spellings(&code_only(&text), new).is_empty() {
            clash.push(shown(&root, &real));
        }
    }
    let mut left = vec![];
    for (f, (text, at)) in &files {
        for (line, byte) in at {
            let col = column(text.lines().nth(*line as usize).unwrap_or_default(), *byte, s.encoding);
            let covered = edit.files.iter().any(|e| crate::place::real(&e.path).is_ok_and(|x| &x == f) && e.edits.iter().any(|x| x.range.start.line == *line && x.range.start.character <= col && (x.range.end.character >= col || x.range.end.line > *line)));
            if !covered {
                left.push(format!("  {}:{}  {}\n", shown(&root, f), line + 1, text.lines().nth(*line as usize).unwrap_or_default().trim()));
            }
        }
    }
    for (f, why) in &unlisted {
        left.push(format!("  {} ({why})\n", shown(&root, f)));
    }
    if !left.is_empty() {
        t += &format!("Would NOT be changed, although the old name is spelled there:\n{}", left.concat());
    }
    let mut code = if left.is_empty() { 0 } else { 5 };
    if !o.flag("apply") {
        t += "Nothing was written. --apply writes it.\n";
    } else if !clash.is_empty() {
        t += &format!("Nothing was written: {new} is already a name in {}.\n", clash.join(", "));
        code = 3;
    } else if unlisted.iter().any(|u| u.1 == BY_HAND) {
        t += "Nothing was written: the old name stands in assembly or a linker script, so the program would no longer link. Change those by hand first.\n";
    } else if !left.is_empty() && !o.flag("only-these") {
        t += "Nothing was written. Look at the places above; --only-these writes the others anyway.\n";
    } else {
        let done = write(&root, &edit, s.encoding)?;
        t += &format!("Written: {} file(s).\n", done.len());
    }
    Ok((t, code))
}

fn errors(items: &[Diagnostic]) -> Vec<&Diagnostic> {
    items.iter().filter(|d| d.severity == Severity::Error).collect()
}

fn fix(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "apply"], &[], USAGE)?;
    let root = root_of(&o)?;
    let file = inside(&root, &o.files(1, USAGE)?[0])?;
    let pick = o.one("apply")?.map(|n| n.parse::<usize>().ok().filter(|n| *n > 0).ok_or("--apply takes the number of a fix")).transpose()?;
    if !database(&root)?.contains_key(&file) {
        return Err(format!("{} is not in compile_commands.json, so its flags are not known", shown(&root, &file)));
    }
    let mut s = Session::start(&root)?;
    s.open(&file)?;
    let problems = s.diagnostics.get(&file).map(|d| d.1.clone()).unwrap_or_default();
    let mut t = String::new();
    let mut fixes = vec![];
    for d in &problems {
        t += &format!("{}:{} {:?}: {}\n", shown(&root, &file), d.range.start.line + 1, d.severity, d.message);
        let (path, range) = (file.clone(), d.range.clone());
        let actions: Vec<quarter_lsp::Action> = s.ask(|c, done| {
            c.code_actions(&path, range, done);
        })?;
        for a in actions.into_iter().filter(|a| a.disabled.is_none() && a.kind.as_deref().is_none_or(|k| k.starts_with("quickfix"))) {
            if fixes.iter().all(|f: &quarter_lsp::Action| f.title != a.title || f.edit != a.edit) {
                t += &format!("    fix {}: {}\n", fixes.len() + 1, a.title);
                fixes.push(a);
            }
        }
    }
    if problems.is_empty() {
        return Ok((format!("clangd reports no problem in {}.\n", shown(&root, &file)), 0));
    }
    let code = if errors(&problems).is_empty() { 0 } else { 3 };
    let Some(n) = pick else { return Ok((t, code)) };
    let action = fixes.get(n - 1).ok_or_else(|| format!("there is no fix {n}"))?.clone();
    let edit: WorkspaceEdit = s.ask(|c, done| {
        c.apply(&action, done);
    })?;
    if edit.files.is_empty() {
        return Ok((format!("{t}Not checked: fix {n} gives no change.\n"), 5));
    }
    let done = write(&root, &edit, s.encoding)?;
    Ok((format!("{t}Applied fix {n}: {} ({} file(s) written). Run again to see what is left.\n", action.title, done.len()), 0))
}

/// The compiler's own flags of one database entry, without what names the input and the output.
fn flags_of(args: &[String], file: &Path, dir: &Path) -> Vec<String> {
    let mut out = vec![];
    let mut words = args.iter().skip(1);
    while let Some(a) = words.next() {
        if a == "-o" || a == "-MF" || a == "-MT" || a == "-MQ" {
            words.next();
        } else if a != "-c" && !a.starts_with("-M") && crate::place::real(dir.join(a)).ok().as_deref() != Some(file) {
            out.push(a.clone());
        }
    }
    out
}

/// Whether the file `driver` is the program that a command names. On Windows the command may leave the `.exe` out.
fn same_program(driver: &Path, named: &Path) -> bool {
    let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let bare = |p: &Path| {
        let n = name(p).to_lowercase();
        n.strip_suffix(".exe").map(str::to_string).unwrap_or(n)
    };
    if cfg!(windows) { bare(driver) == bare(named) } else { driver.ends_with(name(named)) }
}

fn includes(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "macro"], &[], USAGE)?;
    let root = root_of(&o)?;
    let file = inside(&root, &o.files(1, USAGE)?[0])?;
    let listed = database(&root)?;
    let Some((dir, argv)) = listed.get(&file) else {
        return Ok((format!("Not checked: {} is not in compile_commands.json, so its include paths and macros are guesses.\n", shown(&root, &file)), 5));
    };
    crate::run_task::trusted(&root)?;
    let drivers = quarter_lsp::query_drivers_with(&root, crate::cmake_build::look(&root).and_then(|l| l.database).as_deref());
    let named = argv.first().ok_or("the database entry has no command")?;
    let compiler = drivers.iter().find(|d| same_program(d, Path::new(named))).ok_or_else(|| format!("{named} is not a compiler Kernel will run (it must be installed, a compiler by name, and outside the project)"))?;
    let flags = flags_of(argv, &file, dir);
    let lang = if matches!(file.extension().and_then(|e| e.to_str()), Some("c")) { "c" } else { "c++" };
    let run = |extra: &[&str]| -> Result<std::process::Output, String> {
        std::process::Command::new(compiler).current_dir(dir).args(&flags).args(extra).stdin(std::process::Stdio::null()).output().map_err(|e| format!("{}: {e}", compiler.display()))
    };
    let dumped = run(&["-E", "-v", "-dM", "-x", lang, "-"])?;
    if !dumped.status.success() {
        return Ok((format!("FAIL: the compiler refuses these flags:\n{}\n", String::from_utf8_lossy(&dumped.stderr).trim()), 3));
    }
    let said = String::from_utf8_lossy(&dumped.stderr);
    let paths: Vec<&str> = said.lines().skip_while(|l| !l.starts_with("#include <...>")).skip(1).take_while(|l| !l.starts_with("End of search")).map(str::trim).collect();
    let macros: BTreeMap<String, String> = String::from_utf8_lossy(&dumped.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("#define "))
        .map(|l| l.split_once(' ').unwrap_or((l, "")))
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    let mut ask: BTreeSet<String> = ["__arm__", "__thumb__", "__ARM_ARCH", "__ARM_FP", "__XTENSA__", "__riscv", "__SIZEOF_POINTER__", "__SIZEOF_LONG__"].iter().map(|s| s.to_string()).collect();
    ask.extend(flags.iter().filter_map(|f| f.strip_prefix("-D")).map(|d| d.split('=').next().unwrap_or(d).to_string()));
    for m in o.many("macro") {
        if m.is_empty() || !m.bytes().all(word_byte) {
            return Err(format!("\"{m}\" is not a macro name"));
        }
        ask.insert(m.to_string());
    }
    let compiles = run(&["-fsyntax-only", &file.display().to_string()])?;
    let mut s = Session::start(&root)?;
    s.open(&file)?;
    let mut editor = s.diagnostics.get(&file).map(|d| d.1.clone()).unwrap_or_default();
    // The editor is asked to hold each macro against the compiler's value, at the end of an unsaved copy of the file.
    let mut probe = field::read_text(&file.display().to_string())?;
    let mut t = format!("{}: compiler {}\nInclude search paths ({}):\n", shown(&root, &file), compiler.display(), paths.len());
    for p in &paths {
        t += &format!("  {p}\n");
    }
    t += "Macros:\n";
    for name in ask.iter().filter(|n| !n.contains('(')) {
        let value = macros.get(name);
        // The preprocessor compares whole numbers only: of any other value it can say that there is one.
        let text = value.is_some_and(|v| v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()));
        t += &format!("  {name} = {}{}\n", value.map_or("(not defined)", String::as_str), if text { " (only that it is defined is held against the editor)" } else { "" });
        match value {
            None => probe += &format!("\n#ifdef {name}\n#error KMACRO {name}\n#endif"),
            Some(v) => {
                probe += &format!("\n#ifndef {name}\n#error KMACRO {name}\n#endif");
                if name == "__ARM_FP" && v.bytes().all(|b| b.is_ascii_digit()) && !v.is_empty() {
                    // clang also sets the half precision bit (2) where gcc does not: only the other bits are held.
                    probe += &format!("\n#if ({name} | 2) != ({v} | 2)\n#error KMACRO {name}\n#endif");
                } else if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
                    probe += &format!("\n#if {name} != {v}\n#error KMACRO {name}\n#endif");
                }
            }
        }
    }
    probe += "\n#error KMACRO-END\n";
    s.diagnostics.remove(&file);
    s.client.did_change(&file, &probe);
    let until = Instant::now() + Duration::from_secs(60);
    let disagree = loop {
        s.wait_for(&file)?;
        let found = &s.diagnostics[&file].1;
        if found.iter().any(|d| d.message.contains("KMACRO-END")) {
            break found.iter().filter(|d| d.message.contains("KMACRO ")).map(|d| d.message.clone()).collect::<Vec<_>>();
        }
        if Instant::now() > until {
            return Err("clangd did not answer about the macros".into());
        }
        s.diagnostics.remove(&file);
    };
    editor.retain(|d| d.severity == Severity::Error);
    let mut code = 0;
    for d in &editor {
        code = 3;
        t += &format!("FAIL: the editor reports line {}: {}\n", d.range.start.line + 1, d.message);
    }
    for d in &disagree {
        code = 3;
        t += &format!("FAIL: the editor and the compiler differ on a macro: {d}\n");
    }
    if !compiles.status.success() {
        code = 3;
        t += &format!("FAIL: the compiler does not accept the file:\n{}\n", String::from_utf8_lossy(&compiles.stderr).trim());
    }
    if code == 0 {
        t += "PASS: the compiler accepts the file, the editor reports no error, and both agree on the macros above, as far as each could be held.\n";
    }
    Ok((t, code))
}
