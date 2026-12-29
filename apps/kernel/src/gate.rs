//! A release gate for firmware: `release-gate.txt` in the project, one rule on each line, held against the image that is
//! about to ship (the ELF of the final build).
//!
//! ```text
//! # Release gate
//! build-id present
//! build-id == 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c
//! sha256 == f584a01165f007051595bf7f1f4645d040ebb9eb9eb7ec56f460cd1960cb9e7e
//! symbol Fault_Handler present
//! symbol *test_key* absent
//! section .debug_info absent
//! string "DEBUG BUILD" absent
//! string "fw 1.4.2" present
//! commit checked-out
//! ```
//!
//! Each line gives PASS, FAIL (what was found, or what is missing) or Not checked, in the words of every Quarter report
//! (`quarter_report`). A line is Not checked when the file cannot say: a stripped ELF has no names, so a name can be
//! neither shown to be there nor shown to be gone; an ELF with no section table cannot be asked for a section; a loaded
//! section that is cut off cannot be searched for a text. What cannot be seen is never taken for absent.
//!
//! `symbol` and `section` take `*` (any run of characters) and `?` (one character). A symbol is matched by the name the
//! linker has, and by the name as it stands in the source: C++ and Rust names without their mangling, and without the
//! endings a compiler adds to a copy of a function, such as `.constprop.0`. A name in a class or a module has it in
//! front (`Uart::send`); `*send` matches it in any. A mangled name that is not read here, such as a C++ template,
//! stays as the linker has it: when it holds the wanted name and nothing else matches, the line is Not checked. `string` looks only in what the chip
//! is loaded with (the sections that take room in memory and hold bytes in the file), not in the names of the ELF, and
//! not in the debug information. A text with spaces goes in quotes.
//!
//! Every gate also asks which commit the build names, and holds it against the one that is checked out in the project. Many
//! builds write it into the image: `git describe`, `git rev-parse`, the version of an ESP-IDF application. What the chip is
//! loaded with is searched for names of commits of this very repository, so a name that a library brought along is not
//! taken for the project's. When the build names a different commit, or says that it was made with changes that were not
//! committed, a line is Not checked with both. When it names none, that is said, and no other line changes: `commit
//! checked-out` is the rule for who wants that Not checked as well. The same goes for a version of ESP-IDF that was cut off
//! where the word for such changes would stand, and for a shallow clone, which does not have the older commits. Changes in the
//! project now, also in a submodule, are a line that is Not checked too.

use std::ops::Range;
use std::path::Path;

use quarter_engine::git::{Answers, reads};
use quarter_report::{Answer, Report, Verdict};
use serde_json::{Value, json};

/// The gate of a project is the file with this name, in its top folder.
pub const FILE: &str = "release-gate.txt";

/// What the window says when a project has no gate.
pub const HOW: &str = "No release gate yet. To add one, write a file release-gate.txt in the project, one rule on each line, such as build-id present, symbol *test_key* absent, section .debug_info absent or string \"DEBUG BUILD\" absent.";

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// `build-id present` (true) or `build-id absent` (false).
    BuildPresent(bool),
    /// `build-id == HEX`, in lower case.
    BuildIs(String),
    /// `sha256 == HEX` of the whole file, in lower case.
    Sha256Is(String),
    /// `symbol PATTERN present|absent`.
    Symbol(String, bool),
    /// `section PATTERN present|absent`.
    Section(String, bool),
    /// `string TEXT present|absent`.
    Text(String, bool),
    /// `field SECTION@OFFSET u8|u16le|u16be|u32le|u32be == VALUE`: a number in the header of the image, such as its version.
    Field(Place, u32),
    /// `crc32 SECTION == VALUE` or `crc32 SECTION == stored SECTION@OFFSET u32le`: the CRC-32 of the bytes of a section.
    Crc(String, CrcWant),
    /// `readout-protection enabled`: set in the option bytes of the chip, which are not in an ELF.
    Readout,
    /// `readout-protection byte ADDRESS ==|!= VALUE`: one byte of the option bytes, at the address and with the value that
    /// the person takes from the chip's manual. True is `==`.
    ReadoutByte(u64, bool, u8),
    /// `commit checked-out`: the build names the commit that the project has checked out.
    Commit,
}

/// Which commit the build says it was made from, held against the one that is checked out.
#[derive(Debug, Clone, PartialEq)]
pub enum Built {
    /// It names the commit that is checked out, and nothing speaks against it.
    Same(String),
    /// It names something else: what it names, and why that is no pass, with both.
    Different(String, String),
    /// It cannot be known, and why.
    Unknown(String),
}

impl Built {
    /// One sentence under the lines of the gate.
    pub fn words(&self) -> String {
        match self {
            Built::Same(id) => format!("Commit: the build names {}, which is checked out.", short(id)),
            Built::Different(_, why) => format!("Commit: {why}."),
            Built::Unknown(why) => format!("Commit: not known which one the build was made from. {}.", capital(why)),
        }
    }
}

/// Where a number lies: in a section, at a byte offset, as a type.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub section: String,
    pub offset: usize,
    pub ty: Ty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    U8,
    U16Le,
    U16Be,
    U32Le,
    U32Be,
}

impl Ty {
    fn size(self) -> usize {
        match self {
            Ty::U8 => 1,
            Ty::U16Le | Ty::U16Be => 2,
            Ty::U32Le | Ty::U32Be => 4,
        }
    }
    fn max(self) -> u64 {
        (1u64 << (8 * self.size())) - 1
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CrcWant {
    Value(u32),
    /// The CRC that the header says it has, read from the image itself.
    Stored(Place),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub line: usize,
    /// The line as it was written.
    pub text: String,
    pub kind: Kind,
}

/// The words of a line. A text in quotes is one word, without its quotes.
fn words(t: &str) -> Result<Vec<String>, String> {
    let (mut out, mut word, mut quoted, mut any) = (vec![], String::new(), false, false);
    for ch in t.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut word));
                    any = false;
                }
            }
            c => {
                word.push(c);
                any = true;
            }
        }
    }
    if quoted {
        return Err("a quote is not closed".into());
    }
    if any {
        out.push(word);
    }
    Ok(out)
}

fn want(w: &str) -> Result<bool, String> {
    match w.to_ascii_lowercase().as_str() {
        "present" => Ok(true),
        "absent" => Ok(false),
        _ => Err(format!("\"{w}\" must be present or absent")),
    }
}

/// Hex as people paste it: capitals, colons and spaces are allowed, and are taken out.
fn hex(w: &str, bytes: Option<usize>) -> Result<String, String> {
    let h: String = w.chars().filter(|c| *c != ':').collect::<String>().to_ascii_lowercase();
    if h.is_empty() || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("\"{w}\" is not hexadecimal"));
    }
    match bytes {
        Some(n) if h.len() != n * 2 => Err(format!("\"{w}\" has {} hex digits, and a SHA-256 has {}", h.len(), n * 2)),
        None if h.len() % 2 != 0 || h.len() > 128 => Err(format!("\"{w}\" must be whole bytes (an even number of hex digits, at most 128)")),
        _ => Ok(h),
    }
}

/// A whole number as people write it: 1234 or 0x4d2. At most `max`.
fn number(w: &str, max: u64) -> Result<u64, String> {
    let n = match w.strip_prefix("0x").or_else(|| w.strip_prefix("0X")) {
        Some(h) => u64::from_str_radix(h, 16),
        None => w.parse::<u64>(),
    }
    .map_err(|_| format!("\"{w}\" is not a whole number (write 1234 or 0x4d2)"))?;
    if n > max {
        return Err(format!("\"{w}\" does not fit: the most is {max}"));
    }
    Ok(n)
}

fn place(at: &str, ty: &str) -> Result<Place, String> {
    let (section, offset) = at.rsplit_once('@').ok_or_else(|| format!("\"{at}\" must be SECTION@OFFSET, such as .fw_header@4"))?;
    if section.is_empty() {
        return Err("the section name is empty".into());
    }
    let ty = match ty.to_ascii_lowercase().as_str() {
        "u8" => Ty::U8,
        "u16le" => Ty::U16Le,
        "u16be" => Ty::U16Be,
        "u32le" => Ty::U32Le,
        "u32be" => Ty::U32Be,
        _ => return Err(format!("\"{ty}\" is not a type: write u8, u16le, u16be, u32le or u32be")),
    };
    let offset = usize::try_from(number(offset, u32::MAX.into())?).map_err(|_| "the offset is too large".to_string())?;
    Ok(Place { section: section.to_string(), offset, ty })
}

fn rule(line: usize, t: &str) -> Result<Rule, String> {
    let w = words(t)?;
    let bad = || "write one of: build-id present, build-id == HEX, sha256 == HEX, symbol NAME present, section NAME absent, string \"TEXT\" absent, field .fw_header@4 u16le == 0x0102, crc32 .text == 0xCBF43926, crc32 .text == stored .fw_header@8 u32le, readout-protection enabled, readout-protection byte 0x1FFFC001 != 0xAA (address and value from the manual of the chip), commit checked-out".to_string();
    let head = w.first().map(|h| h.to_ascii_lowercase()).ok_or_else(bad)?;
    let kind = match (head.as_str(), w.len()) {
        ("build-id", 2) => Kind::BuildPresent(want(&w[1])?),
        ("build-id", 3) if w[1] == "==" => Kind::BuildIs(hex(&w[2], None)?),
        ("sha256", 3) if w[1] == "==" => Kind::Sha256Is(hex(&w[2], Some(32))?),
        ("symbol" | "section" | "string", 3) => {
            if w[1].is_empty() {
                return Err("the name or text is empty".into());
            }
            let wanted = want(&w[2])?;
            match head.as_str() {
                "symbol" => Kind::Symbol(w[1].clone(), wanted),
                "section" => Kind::Section(w[1].clone(), wanted),
                _ => Kind::Text(w[1].clone(), wanted),
            }
        }
        ("field", 5) if w[3] == "==" => {
            let p = place(&w[1], &w[2])?;
            let v = number(&w[4], p.ty.max())? as u32;
            Kind::Field(p, v)
        }
        ("crc32", 4) if w[2] == "==" => Kind::Crc(w[1].clone(), CrcWant::Value(number(&w[3], u32::MAX.into())? as u32)),
        ("crc32", 6) if w[2] == "==" && w[3].eq_ignore_ascii_case("stored") => {
            let p = place(&w[4], &w[5])?;
            if p.ty.size() != 4 {
                return Err("a CRC-32 is stored as u32le or u32be".into());
            }
            Kind::Crc(w[1].clone(), CrcWant::Stored(p))
        }
        ("readout-protection", 2) if matches!(w[1].to_ascii_lowercase().as_str(), "enabled" | "on") => Kind::Readout,
        ("readout-protection", 5) if w[1].eq_ignore_ascii_case("byte") && (w[3] == "==" || w[3] == "!=") => {
            Kind::ReadoutByte(number(&w[2], u64::MAX)?, w[3] == "==", number(&w[4], 0xff)? as u8)
        }
        ("commit", 2) if w[1].eq_ignore_ascii_case("checked-out") => Kind::Commit,
        _ => return Err(bad()),
    };
    Ok(Rule { line, text: t.to_string(), kind })
}

/// Reads the gate. A line that cannot be read refuses all of them, with its number: a rule must never be lost.
pub fn parse(text: &str) -> Result<Vec<Rule>, String> {
    let (mut rules, mut bad) = (vec![], vec![]);
    for (i, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        match rule(i + 1, t) {
            Ok(r) => rules.push(r),
            Err(e) => bad.push(format!("line {}, \"{t}\": {e}", i + 1)),
        }
    }
    if !bad.is_empty() {
        return Err(bad.join("\n"));
    }
    if rules.is_empty() {
        return Err(format!("{FILE} has no rules. Write one on a line, such as build-id present"));
    }
    Ok(rules)
}

/// `*` is any run of characters (also none), `?` is one character.
pub fn glob(pattern: &str, name: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut pi, mut si, mut star, mut back) = (0, 0, None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) && p[pi] != '*' {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            back = si;
            pi += 1;
        } else if let Some(at) = star {
            back += 1;
            si = back;
            pi = at + 1;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// The endings a compiler puts on the name of a copy of a function, and of a value of its own in a function.
const COPIES: [&str; 8] = ["constprop", "isra", "part", "cold", "clone", "localalias", "lto_priv", "llvm"];

/// Short forms in a mangled C++ name, with the words of the source that each of them stands for. The last four are the
/// `basic_` templates behind `std::string` and the streams.
const SHORT: [(&str, &[&str]); 11] = [
    ("St", &["std"]),
    ("Sa", &["std", "allocator"]),
    ("Sb", &["std", "basic_string"]),
    ("Ss", &["std", "string", "basic_string"]),
    ("Si", &["std", "istream", "basic_istream"]),
    ("So", &["std", "ostream", "basic_ostream"]),
    ("Sd", &["std", "iostream", "basic_iostream"]),
    ("12basic_string", &["string"]),
    ("13basic_istream", &["istream"]),
    ("13basic_ostream", &["ostream"]),
    ("14basic_iostream", &["iostream"]),
];

fn mangled(name: &str) -> bool {
    name.starts_with("_Z") || name.starts_with("_R")
}

/// The name without the endings of a compiler's copies and their numbers.
fn without_copies(raw: &str) -> &str {
    let mut n = raw;
    while let Some((head, end)) = n.rsplit_once('.') {
        let number = !end.is_empty() && end.bytes().all(|b| b.is_ascii_digit());
        if head.is_empty() || !(number || COPIES.contains(&end)) {
            break;
        }
        n = head;
    }
    n
}

/// The name of a symbol as it stands in the source: without those endings, and without the mangling of C++ and Rust.
/// A mangled name that is not read here stays as the linker has it.
fn source_name(raw: &str) -> String {
    crate::crash::program::plain_name(without_copies(raw))
}

/// Whether a mangled name that is not read here, such as a C++ template, may be the one that `pattern` asks for. Every
/// part of the pattern stands in it, as it is or in a short form. A part without `*` or `?` stands as a whole name, with
/// its length in front.
///
/// Destructors, operators, template arguments and signatures are written in another way in a mangled name. A destructor
/// stands as its class and a `D` code. The rest of such a pattern is read up to that place only.
fn may_be(pattern: &str, raw: &str) -> bool {
    let name = without_copies(raw);
    let operator = pattern.find("operator");
    let odd = pattern.find(['<', '(', '[', '{', ' ']);
    // A name that is read here has no template arguments or signature left, so a pattern with them is not held against it.
    let signature = odd.is_some_and(|o| operator.is_none_or(|p| o < p));
    if !mangled(name) || (!signature && source_name(raw) != name) {
        return false;
    }
    let end = [odd, operator].into_iter().flatten().min();
    let core = match end {
        // Words such as `vtable for Uart` share nothing with the mangled name.
        Some(e) if pattern[e..].starts_with(' ') => "",
        Some(e) => &pattern[..e],
        None => pattern,
    };
    let whole = !core.contains(['*', '?']);
    let mut parts = core.split([':', '*', '?']).filter(|p| !p.is_empty()).peekable();
    let short = |p: &str| SHORT.iter().any(|(code, words)| name.contains(code) && words.iter().any(|w| if whole { *w == p } else { w.contains(p) }));
    let has = |p: &str| name.contains(&if whole { format!("{}{p}", p.len()) } else { p.to_string() }) || short(p);
    (end.is_some() || parts.peek().is_some())
        && parts.all(|p| match p.strip_prefix('~') {
            Some(class) => has(class) && ["D0", "D1", "D2", "D4", "D5"].iter().any(|d| name.contains(d)),
            None => has(p),
        })
}

/// Whether the symbol `raw` is one that `pattern` asks for. For `present`, a `*` or `?` that fits only the mangled form
/// does not count, since it may fit the type of an argument. A pattern that is itself a mangled name does. For `absent`
/// every fit counts.
fn fits(pattern: &str, raw: &str, wanted: bool) -> bool {
    let counts = |name: &str| glob(pattern, name) && (!wanted || mangled(pattern) || !mangled(name));
    counts(raw) || counts(&source_name(raw))
}

/// The image that is about to ship, read once.
#[derive(Debug, Clone)]
pub struct Image {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    /// In lower case hex. None when the ELF has none.
    pub build_id: Option<String>,
    /// Set when the note that holds the build ID is damaged: then it is not known whether there is one.
    pub build_id_error: Option<String>,
    /// None when the ELF has no section table.
    pub sections: Option<Vec<String>>,
    /// None when the ELF has no symbol table (it was stripped) or the table is empty.
    pub symbols: Option<Vec<String>>,
    /// Whether the name of a section, or of a symbol, could not be read: then a name that is not found may still be there.
    unnamed: (bool, bool),
    /// The sections the chip is loaded with, and where their bytes lie in the file.
    loaded: Vec<(String, Range<usize>)>,
    /// Loaded sections whose bytes are not all in the file.
    cut: Vec<String>,
    /// Every section, with where its bytes lie in the file, or why none can be read.
    parts: Vec<(String, Result<Range<usize>, String>)>,
    /// Loaded sections by their address, with where their bytes lie in the file.
    placed: Vec<(u64, Range<usize>)>,
    /// The option bytes as read from a chip, with the address of the first, when they were given.
    option_bytes: Option<(u64, Vec<u8>)>,
    /// Which commit the build names, once a project was given to hold it against.
    built: Option<Built>,
    all: Vec<u8>,
}

/// A name of a commit in the image: hexadecimal digits that stand by themselves, and whether a word for changes that were not
/// committed stands behind them, see [`dirty_behind`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Named {
    id: String,
    dirty: bool,
}

/// `git describe --dirty` adds "-dirty" for changes that were not committed. The git-version crate of Rust has "-modified", and
/// a "+" alone is common too. In `1a2b3c4+build5` the "+" begins something else.
fn dirty_behind(rest: &[u8]) -> bool {
    let word = rest.strip_prefix(b"-").or(rest.strip_prefix(b"+")).or(rest.strip_prefix(b".")).or(rest.strip_prefix(b"_")).unwrap_or(rest);
    let plus = rest.starts_with(b"+") && word.first().is_none_or(|b| !b.is_ascii_alphanumeric());
    word.starts_with(b"dirty") || word.starts_with(b"modified") || plus
}

/// Every run of 7 to 64 small hexadecimal digits with no letter or digit beside it. `git describe` puts a "-g" in front, and
/// Git itself never writes less than 7 when nobody asks for less.
fn named(bytes: &[u8]) -> Vec<Named> {
    let hex = |b: &u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    let (mut out, mut i) = (vec![], 0);
    while i < bytes.len() {
        let n = bytes[i..].iter().take_while(|b| hex(b)).count();
        if n == 0 {
            i += 1;
            continue;
        }
        let before = &bytes[..i];
        let alone = before.last().is_none_or(|b| !b.is_ascii_alphanumeric()) || before.ends_with(b"-g");
        let rest = &bytes[i + n..];
        if (7..=64).contains(&n) && alone && rest.first().is_none_or(|b| !b.is_ascii_alphanumeric()) {
            out.push(Named { id: String::from_utf8_lossy(&bytes[i..i + n]).into_owned(), dirty: dirty_behind(rest) });
        }
        i += n;
    }
    out
}

fn short(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

/// The most characters of a version that ESP-IDF keeps (esp_app_desc_t has 32 bytes, with a zero at the end). It cuts the rest.
const ESP_VERSION: usize = 31;

/// The first submodule with changes that were not committed, also of a submodule in a submodule. The status of the project
/// leaves these out, because Git does not go into a submodule here: that one has settings of its own. So each is asked as a
/// project of its own, and then Git's door looks at its settings first.
fn changed_submodule(top: &Path) -> Result<Option<String>, String> {
    let mut next = vec![(top.to_path_buf(), String::new(), 0)];
    while let Some((at, name, deep)) = next.pop() {
        let failed = |e: String| format!("whether files in the submodules were changed cannot be determined: {e}");
        let git = reads(&at);
        if deep > 0 && !git.text(&["status", "--porcelain", "--untracked-files=no"]).map_err(failed)?.trim().is_empty() {
            return Ok(Some(name));
        }
        // The mode 160000 is a commit of a different repository.
        for entry in git.text(&["ls-files", "--stage", "-z"]).map_err(failed)?.split('\0').filter(|e| e.starts_with("160000 ")) {
            let Some((_, path)) = entry.split_once('\t') else { continue };
            let sub = quarter_engine::reach::near(&at, path).filter(|_| deep < 20).ok_or_else(|| failed(format!("{path} is not a folder that can be asked")))?;
            // Without a .git nothing was checked out there.
            if sub.join(".git").exists() {
                next.push((sub, if name.is_empty() { path.to_string() } else { format!("{name}/{path}") }, deep + 1));
            }
        }
    }
    Ok(None)
}

impl Image {
    pub fn open(path: &Path) -> Result<Image, String> {
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        let meta = std::fs::metadata(path).map_err(|e| format!("{} does not open: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("{} is not a file.", path.display()));
        }
        if meta.len() > quarter_elf_size::MAX_ELF {
            return Err(format!("{name} is larger than {} MiB, the most that is read.", quarter_elf_size::MAX_ELF >> 20));
        }
        let all = std::fs::read(path).map_err(|e| format!("{} does not open: {e}", path.display()))?;
        Image::read(&name, all)
    }

    pub fn read(name: &str, all: Vec<u8>) -> Result<Image, String> {
        use object::{Object, ObjectSection, ObjectSymbol, SectionFlags, SymbolKind};
        if !all.starts_with(b"\x7fELF") {
            return Err(format!("{name} is not an ELF file. A .hex, .bin or .uf2 has no names or sections to check: give the .elf it was made from."));
        }
        let f = object::File::parse(&*all).map_err(|e| format!("{name} could not be read as an ELF: {e}."))?;
        let (mut names, mut loaded, mut cut, mut parts) = (vec![], vec![], vec![], vec![]);
        let mut placed = vec![];
        let mut unnamed = (false, false);
        for s in f.sections() {
            unnamed.0 |= s.name().is_err();
            let n = s.name().unwrap_or_default().to_string();
            parts.push((
                n.clone(),
                match s.file_range() {
                    None => Err(format!("{n} has no bytes in the file (like .bss, it is made when the chip starts)")),
                    Some((o, len)) => match (usize::try_from(o), usize::try_from(o.saturating_add(len))) {
                        (Ok(from), Ok(to)) if to <= all.len() => Ok(from..to),
                        _ => Err(format!("the bytes of {n} are not all in the file (it is cut off)")),
                    },
                },
            ));
            let alloc = matches!(s.flags(), SectionFlags::Elf { sh_flags, .. } if sh_flags.0 & object::elf::SHF_ALLOC.0 != 0);
            if alloc {
                if let Some((o, len)) = s.file_range() {
                    match (usize::try_from(o), usize::try_from(o.saturating_add(len))) {
                        (Ok(from), Ok(to)) if to <= all.len() => {
                            placed.push((s.address(), from..to));
                            loaded.push((n.clone(), from..to));
                        }
                        _ => cut.push(n.clone()),
                    }
                }
            }
            names.push(n);
        }
        let has_symtab = f.section_by_name(".symtab").is_some();
        let mut symbols: Vec<String> = f
            .symbols()
            .filter(|s| !s.is_undefined() && !matches!(s.kind(), SymbolKind::Section | SymbolKind::File))
            .filter_map(|s| {
                unnamed.1 |= s.name().is_err();
                s.name().ok().map(str::to_string)
            })
            // $t, $d, $x: the marks of the Arm and RISC-V tools, not names.
            .filter(|n| !n.is_empty() && !n.starts_with('$'))
            .collect();
        symbols.sort();
        symbols.dedup();
        let (build_id, build_id_error) = match f.build_id() {
            Ok(b) => (b.map(|b| b.iter().map(|b| format!("{b:02x}")).collect::<String>()), None),
            Err(e) => (None, Some(format!("the note that holds the build ID is damaged ({e}), so it is not known whether this ELF has one"))),
        };
        Ok(Image {
            name: name.to_string(),
            size: all.len() as u64,
            sha256: quarter_report::sha256(&all),
            build_id,
            build_id_error,
            sections: (!names.is_empty()).then_some(names),
            symbols: (has_symtab && !symbols.is_empty()).then_some(symbols),
            unnamed,
            loaded,
            cut,
            parts,
            placed,
            option_bytes: None,
            built: None,
            all,
        })
    }

    /// The version in the descriptor of an ESP-IDF application (esp_app_desc_t: the magic word 0xABCD5432, and 16 bytes
    /// behind its beginning a text of 32). It is the application's own, and by default what `git describe` said.
    fn esp_version(&self) -> Option<String> {
        let Bytes::Got(b) = self.section_bytes(".flash.appdesc") else { return None };
        if b.get(..4)? != 0xABCD_5432u32.to_le_bytes().as_slice() {
            return None;
        }
        let text: Vec<u8> = b.get(16..48)?.iter().copied().take_while(|c| *c != 0).collect();
        String::from_utf8(text).ok().filter(|t| !t.is_empty())
    }

    /// Holds the commit that the build names against the one that is checked out in this project. Git only reads here.
    pub fn against(&mut self, project: &Path) -> Built {
        let built = self.compare_commit(project).unwrap_or_else(Built::Unknown);
        self.built = Some(built.clone());
        built
    }

    fn compare_commit(&self, project: &Path) -> Result<Built, String> {
        let git = reads(project);
        let head = git.text(&["rev-parse", "HEAD"]).map_err(|_| "no commit is checked out here to compare the build with, or Git cannot read it".to_string())?.trim().to_string();
        let mut names: Vec<Named> = self.loaded.iter().flat_map(|(_, at)| named(&self.all[at.clone()])).collect();
        names.sort();
        names.dedup();
        // Also what a branch was before it was rewritten: a build from then names a commit that no branch has any more.
        let commits = if names.is_empty() { String::new() } else { git.text(&["log", "--all", "--reflog", "--format=%H"]).map_err(|e| format!("the commits of the repository cannot be listed: {e}"))? };
        let (mut same, mut other) = (false, vec![]);
        let mut dirty = false;
        for n in &names {
            let mut fits = commits.lines().chain([head.as_str()]).filter(|c| c.starts_with(&n.id)).collect::<Vec<_>>();
            fits.sort_unstable();
            fits.dedup();
            // None: of a library, or no commit at all. More than one: too short to say which.
            let [one] = fits.as_slice() else { continue };
            if *one == head { same = true } else { other.push((*one).to_string()) }
            dirty |= n.dirty;
        }
        // The version of an ESP-IDF application is the project's own, so it counts too when it names a commit that is not here,
        // and when it is only the name of a tag.
        let version = self.esp_version();
        let mut cut_version = false;
        if let Some(v) = &version {
            let full = v.len() >= ESP_VERSION;
            // In a version that was cut, the beginning of "-dirty" at the end is what was left of it.
            let marked = ["-dirty", "-modified", "+"].iter().find_map(|m| v.strip_suffix(*m)).or_else(|| (1.."-dirty".len()).rev().filter(|_| full).find_map(|n| v.strip_suffix(&"-dirty"[..n])));
            let clean = marked.unwrap_or(v);
            let (id, described) = clean.rsplit_once("-g").map_or((clean, false), |x| (x.1, true));
            // Digits alone can be a date, such as 20261225. Without the "-g" they are a name only when a commit here has it.
            let is_name = || described || id.bytes().any(|b| b.is_ascii_alphabetic()) || commits.lines().chain([head.as_str()]).any(|c| c.starts_with(id));
            let is_id = (7..=64).contains(&id.len()) && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) && is_name();
            let tag = || git.text(&["rev-parse", "--verify", "--quiet", &format!("refs/tags/{clean}^{{commit}}")]).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
            let stated = if is_id { Some(id.to_string()) } else { tag() };
            cut_version = full && marked.is_none() && (stated.is_some() || named(v.as_bytes()).iter().any(|n| head.starts_with(&n.id)));
            if let Some(id) = stated {
                if head.starts_with(&id) { same = true } else if !other.iter().any(|o| o.starts_with(&id)) { other.push(id) }
                dirty |= marked.is_some();
            }
        }
        other.sort();
        other.dedup();
        let here = short(&head);
        if !other.is_empty() {
            let all = other.iter().map(|o| short(o)).collect::<Vec<_>>().join(", ");
            let too = if same { " It names the checked-out one as well." } else { "" };
            return Ok(Built::Different(all.clone(), format!("the build names commit {all}, and commit {here} is checked out.{too} Build the checked-out commit, or check out the one of the build")));
        }
        if !same && !self.cut.is_empty() {
            return Err(format!("the bytes of {} are not all in the file (it is cut off), so what it names may be missing", self.cut.join(", ")));
        }
        // A clone that begins late does not have the older commits, so a name that fits none here can be one of them.
        if !same && (!names.is_empty() || version.is_some()) && git.text(&["rev-parse", "--is-shallow-repository"]).is_ok_and(|t| t.trim() == "true") {
            return Err("it names no commit that this clone has, and the clone is shallow: older commits are missing in it. Run git fetch --unshallow --tags, or have the CI job fetch all commits, and check again".into());
        }
        if !same {
            return Err("it names no commit of this repository. To have it named, put the output of git describe --always --dirty --long into the firmware as a text".into());
        }
        if dirty {
            return Ok(Built::Different(format!("{here} with uncommitted changes"), format!("the build says that it was made from commit {here} with uncommitted changes (dirty), and commit {here} is checked out. What was changed cannot be determined")));
        }
        let changed = git.text(&["status", "--porcelain", "--untracked-files=no"]).map_err(|e| format!("whether files were changed cannot be determined: {e}"))?;
        if !changed.trim().is_empty() {
            return Ok(Built::Different(here.to_string(), format!("the build names commit {here}, and that commit is checked out with uncommitted changes. Whether the build has them cannot be determined")));
        }
        let top = Answers::project(project).ok_or("the folder of the project cannot be found")?;
        if let Some(sub) = changed_submodule(&top)? {
            return Ok(Built::Different(here.to_string(), format!("the build names commit {here}, and that commit is checked out with uncommitted changes in the submodule {sub}. Whether the build has them cannot be determined")));
        }
        if cut_version {
            return Err(format!("its version has {ESP_VERSION} characters, the most that ESP-IDF keeps, so a -dirty for uncommitted changes may be cut off. Use a shorter tag, and build again"));
        }
        Ok(Built::Same(head))
    }

    /// Takes the option bytes that the chip's programmer tool saved as a raw binary file, first byte at `base`.
    pub fn set_option_bytes(&mut self, path: &Path, base: u64) -> Result<(), String> {
        let meta = std::fs::metadata(path).map_err(|e| format!("{} does not open: {e}", path.display()))?;
        if !meta.is_file() || meta.len() > 1 << 20 {
            return Err(format!("{} is not a file of option bytes (at most 1 MiB)", path.display()));
        }
        let b = std::fs::read(path).map_err(|e| format!("{} does not open: {e}", path.display()))?;
        if b.is_empty() {
            return Err(format!("{} is empty", path.display()));
        }
        if b.iter().all(|c| c.is_ascii_graphic() || c.is_ascii_whitespace()) {
            return Err(format!("{} is text, not raw bytes. Save the option bytes as a binary file", path.display()));
        }
        self.option_bytes = Some((base, b));
        Ok(())
    }

    /// One byte at an address, and where it was read. The option bytes, when given, are the only source.
    fn byte_at(&self, at: u64) -> Result<(u8, &'static str), String> {
        let offset = |from: u64| at.checked_sub(from).and_then(|o| usize::try_from(o).ok());
        if let Some((base, bytes)) = &self.option_bytes {
            return offset(*base)
                .and_then(|o| bytes.get(o))
                .map(|b| (*b, "the option bytes given"))
                .ok_or_else(|| format!("{at:#010x} is not in the option bytes given ({} bytes from {base:#010x})", bytes.len()));
        }
        let hits: Vec<u8> = self.placed.iter().filter_map(|(a, r)| offset(*a).and_then(|o| self.all[r.clone()].get(o)).copied()).collect();
        match hits.as_slice() {
            [b] => Ok((*b, "the image")),
            [] => Err(format!("the image holds no byte at {at:#010x}. Read the option bytes from the board and give them with --option-bytes FILE --option-base ADDRESS")),
            _ => Err(format!("more than one section of the image is at {at:#010x}, so the byte is not known")),
        }
    }

    /// The bytes of the one section of this name.
    fn section_bytes(&self, name: &str) -> Bytes<'_> {
        if self.sections.is_none() {
            return Bytes::Open("this ELF has no section table, so a header cannot be found".into());
        }
        let hits: Vec<_> = self.parts.iter().filter(|(n, _)| n == name).collect();
        match hits.as_slice() {
            [] => Bytes::Missing,
            [(_, Ok(r))] => Bytes::Got(&self.all[r.clone()]),
            [(_, Err(why))] => Bytes::Open(why.clone()),
            more => Bytes::Open(format!("{} sections are named {name}, so it is not known which one is meant", more.len())),
        }
    }

    /// The lines that pin this image in a gate, to paste into release-gate.txt.
    pub fn record(&self) -> Vec<String> {
        let mut v = vec![];
        match &self.build_id {
            Some(b) => v.push(format!("build-id == {b}")),
            None => v.push("# this ELF has no build ID: link with -Wl,--build-id".to_string()),
        }
        v.push(format!("sha256 == {}", self.sha256));
        v
    }
}

enum Bytes<'a> {
    Got(&'a [u8]),
    Missing,
    Open(String),
}

/// The number at a place in a section: Err(Ok(why)) when it is not checked, Err(Err(why)) when the image is short.
fn read_at(img: &Image, p: &Place) -> Result<u32, Result<String, String>> {
    match img.section_bytes(&p.section) {
        Bytes::Open(why) => Err(Ok(why)),
        Bytes::Missing => Err(Err(format!("this ELF has no section {}", p.section))),
        Bytes::Got(b) => {
            let end = p.offset.checked_add(p.ty.size()).filter(|e| *e <= b.len());
            let Some(end) = end else {
                return Err(Err(format!("{} is {} bytes, and the {} bytes at {} are not in it", p.section, b.len(), p.ty.size(), p.offset)));
            };
            let x = &b[p.offset..end];
            Ok(match p.ty {
                Ty::U8 => x[0] as u32,
                Ty::U16Le => u16::from_le_bytes([x[0], x[1]]) as u32,
                Ty::U16Be => u16::from_be_bytes([x[0], x[1]]) as u32,
                Ty::U32Le => u32::from_le_bytes([x[0], x[1], x[2], x[3]]),
                Ty::U32Be => u32::from_be_bytes([x[0], x[1], x[2], x[3]]),
            })
        }
    }
}

/// One line of the gate, held against the image.
#[derive(Debug, Clone)]
pub struct Row {
    pub rule: Rule,
    pub verdict: Verdict,
    /// What was found or what is missing, or why nothing was checked.
    pub note: String,
}

impl Row {
    pub fn word(&self) -> &'static str {
        self.verdict.answer.word()
    }
}

/// Up to five names, and how many more there are.
fn some(v: &[String]) -> String {
    let n = v.len();
    let mut t = v.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    if n > 5 {
        t += &format!(" and {} more", n - 5);
    }
    t
}

fn open(why: impl Into<String>) -> Answer {
    Answer::NotChecked(why.into())
}

/// A line about things that are there or are not: the value is how many there are.
fn count(hits: &[String], wanted: bool, of: &str, how_many: usize) -> (Option<f64>, String, Answer, String, Option<f64>, Option<f64>) {
    let n = hits.len();
    let found = if n == 0 { "none".to_string() } else { some(hits) };
    let (held, note) = match (wanted, n) {
        (true, 0) => (false, format!("missing: not among the {how_many} {of}")),
        (true, _) => (true, "found".to_string()),
        (false, 0) => (true, format!("none among the {how_many} {of}")),
        (false, _) => (false, format!("{n} found, none allowed")),
    };
    let (least, most) = if wanted { (Some(1.), None) } else { (None, Some(0.)) };
    (Some(n as f64), found, if held { Answer::Held } else { Answer::Crossed }, note, least, most)
}

fn one(r: &Rule, img: &Image) -> Row {
    let (mut value, mut found, mut least, mut most, mut unit) = (None, String::new(), None, None, "found");
    let (answer, note) = match &r.kind {
        Kind::BuildPresent(_) | Kind::BuildIs(_) if img.build_id_error.is_some() => (open(img.build_id_error.clone().unwrap_or_default()), String::new()),
        Kind::BuildPresent(w) => {
            let hits: Vec<String> = img.build_id.iter().cloned().collect();
            let (v, f, a, _, l, m) = count(&hits, *w, "build IDs", 1);
            let note = match (*w, hits.is_empty()) {
                (true, true) => "this ELF has no build ID. Link with -Wl,--build-id".to_string(),
                (true, false) => "found".to_string(),
                (false, true) => "this ELF has no build ID".to_string(),
                (false, false) => "this ELF has a build ID, none allowed".to_string(),
            };
            (value, found, least, most) = (v, f, l, m);
            (a, note)
        }
        Kind::BuildIs(x) | Kind::Sha256Is(x) => {
            let (what, got) = match &r.kind {
                Kind::BuildIs(_) => ("build ID", img.build_id.clone()),
                _ => ("SHA-256", Some(img.sha256.clone())),
            };
            unit = "match";
            least = Some(1.);
            match got {
                Some(g) if &g == x => {
                    (value, found) = (Some(1.), g);
                    (Answer::Held, format!("the {what} is the one in the gate"))
                }
                Some(g) => {
                    (value, found) = (Some(0.), g.clone());
                    (Answer::Crossed, format!("the {what} is {g}, not {x}"))
                }
                None => {
                    (value, found) = (Some(0.), "none".into());
                    (Answer::Crossed, format!("this ELF has no {what}, so it cannot be the one in the gate"))
                }
            }
        }
        Kind::Symbol(p, w) => match &img.symbols {
            None => (open("this ELF has no symbol table (it was stripped), so a name can be neither shown to be there nor shown to be gone"), String::new()),
            Some(all) => {
                let hits: Vec<String> = all.iter().filter(|s| fits(p, s, *w)).cloned().collect();
                let unread = all.iter().find(|s| may_be(p, s)).filter(|_| hits.is_empty());
                if let Some(u) = unread {
                    (open(&format!("{u} is a name that is not read here, and it may be {p}: neither shown to be there nor shown to be gone. To settle it, write a rule with the linker's name")), String::new())
                } else if hits.is_empty() && img.unnamed.1 {
                    (open("the name of a symbol of this ELF is damaged and could not be read, so a name can be neither shown to be there nor shown to be gone"), String::new())
                } else {
                    let (v, f, a, note, l, m) = count(&hits, *w, "symbols", all.len());
                    (value, found, least, most) = (v, f, l, m);
                    (a, note)
                }
            }
        },
        Kind::Section(p, w) => match &img.sections {
            None => (open("this ELF has no section table, so a section can be neither shown to be there nor shown to be gone"), String::new()),
            Some(all) => {
                let hits: Vec<String> = all.iter().filter(|s| glob(p, s)).cloned().collect();
                if hits.is_empty() && img.unnamed.0 {
                    (open("the name of a section of this ELF is damaged and could not be read, so a section can be neither shown to be there nor shown to be gone"), String::new())
                } else {
                    let (v, f, a, note, l, m) = count(&hits, *w, "sections", all.len());
                    (value, found, least, most) = (v, f, l, m);
                    (a, note)
                }
            }
        },
        Kind::Field(p, want) => {
            unit = "match";
            least = Some(1.);
            match read_at(img, p) {
                Err(Ok(why)) => (open(why), String::new()),
                Err(Err(why)) => {
                    (value, found) = (Some(0.), "none".into());
                    (Answer::Crossed, why)
                }
                Ok(got) if got == *want => {
                    (value, found) = (Some(1.), format!("{got:#x}"));
                    (Answer::Held, format!("{} at {} is {got:#x}, as the gate says", p.section, p.offset))
                }
                Ok(got) => {
                    (value, found) = (Some(0.), format!("{got:#x}"));
                    (Answer::Crossed, format!("{} at {} is {got:#x}, not {want:#x}", p.section, p.offset))
                }
            }
        }
        Kind::Crc(sec, want) => {
            unit = "match";
            least = Some(1.);
            let stored = match want {
                CrcWant::Value(v) => Ok(*v),
                CrcWant::Stored(p) => read_at(img, p),
            };
            match (img.section_bytes(sec), stored) {
                (Bytes::Open(why), _) | (_, Err(Ok(why))) => (open(why), String::new()),
                (Bytes::Missing, _) => {
                    (value, found) = (Some(0.), "none".into());
                    (Answer::Crossed, format!("this ELF has no section {sec}"))
                }
                (_, Err(Err(why))) => {
                    (value, found) = (Some(0.), "none".into());
                    (Answer::Crossed, why)
                }
                (Bytes::Got(b), _) if b.is_empty() => (open(format!("{sec} has no bytes, so there is nothing to take a CRC of (the CRC of nothing is 0, and that must not pass for a match)")), String::new()),
                (Bytes::Got(b), Ok(w)) => {
                    let mut c = flate2::Crc::new();
                    c.update(b);
                    let got = c.sum();
                    found = format!("{got:#010x}");
                    if got == w {
                        value = Some(1.);
                        (Answer::Held, format!("the CRC-32 of {sec} ({} bytes) is {got:#010x}, as the gate says", b.len()))
                    } else {
                        value = Some(0.);
                        let inside = matches!(want, CrcWant::Stored(p) if p.section == *sec);
                        let why = if inside { ". The stored CRC lies inside the section it covers, so the CRC was taken over its own bytes. By the usual rule the field is left out or zeroed when the CRC is made, so this can never match. Put the CRC in another section, or check the payload with crc32 SECTION == VALUE" } else { "" };
                        (Answer::Crossed, format!("the CRC-32 of {sec} ({} bytes) is {got:#010x}, not {w:#010x}{why}", b.len()))
                    }
                }
            }
        }
        Kind::Commit => {
            unit = "match";
            least = Some(1.);
            match &img.built {
                Some(Built::Same(id)) => {
                    (value, found) = (Some(1.), short(id).to_string());
                    (Answer::Held, "the build names the commit that is checked out".to_string())
                }
                Some(Built::Different(names, why)) => {
                    found.clone_from(names);
                    (open(why.clone()), String::new())
                }
                Some(Built::Unknown(why)) => (open(format!("it is not known which commit the build was made from: {why}")), String::new()),
                None => (open("no project was given to compare the build with"), String::new()),
            }
        }
        Kind::Readout => (open("readout protection is set in the option bytes of the chip, which are not in an ELF. Read it from the board (the chip's programmer tool says it) and sign it off by hand"), String::new()),
        Kind::ReadoutByte(at, equal, want) => {
            unit = "match";
            least = Some(1.);
            match img.byte_at(*at) {
                Err(why) => (open(why), String::new()),
                Ok((got, from)) => {
                    let ok = (got == *want) == *equal;
                    (value, found) = (Some(if ok { 1. } else { 0. }), format!("{got:#04x}"));
                    let must = if *equal { "be" } else { "not be" };
                    let scope = if img.option_bytes.is_none() { ". This is about the image, what it would write: the chip was not read" } else { "" };
                    let note = format!("the byte at {at:#010x} in {from} is {got:#04x}; the gate says it must {must} {want:#04x}{scope}");
                    (if ok { Answer::Held } else { Answer::Crossed }, note)
                }
            }
        }
        Kind::Text(t, w) => {
            let finder = memchr::memmem::Finder::new(t.as_bytes());
            let mut hits: Vec<String> = vec![];
            for (name, at) in &img.loaded {
                for _ in finder.find_iter(&img.all[at.clone()]) {
                    hits.push(format!("in {name}"));
                }
            }
            if hits.is_empty() && !img.cut.is_empty() {
                (open(format!("the bytes of {} are not all in the file (it is cut off), so the text can be shown neither to be there nor to be gone", img.cut.join(", "))), String::new())
            } else if img.loaded.is_empty() && img.cut.is_empty() {
                (open("this ELF has no loaded section with bytes in it, so there is nothing to search"), String::new())
            } else {
                let how_many: usize = img.loaded.iter().map(|(_, r)| r.len()).sum();
                let (v, f, a, note, l, m) = count(&hits, *w, "loaded bytes", how_many);
                // The place of each is enough: the same text twice in one section says "in .rodata, in .rodata".
                let f = if hits.is_empty() { f } else { some(&{ let mut d = hits.clone(); d.dedup(); d }) };
                (value, found, least, most) = (v, f, l, m);
                (a, note)
            }
        }
    };
    let unit = unit.to_string();
    let note = if matches!(answer, Answer::NotChecked(_)) { answer.why().to_string() } else { note };
    Row { rule: r.clone(), verdict: Verdict { place: vec![], what: r.text.clone(), value, found, least, most, unit, answer }, note }
}

/// Worst first: what failed, then what was not checked, then what passed, each in the order of the file.
fn key(r: &Row) -> (u8, usize) {
    let class = match r.verdict.answer {
        Answer::Crossed => 0,
        Answer::NotChecked(_) => 1,
        Answer::Held => 2,
    };
    (class, r.rule.line)
}

/// Holds each line against the image.
pub fn check(rules: &[Rule], img: &Image) -> Vec<Row> {
    let mut rows: Vec<Row> = rules.iter().map(|r| one(r, img)).collect();
    // A build of a different commit is said in every gate, also in one that has no line for it.
    if matches!(img.built, Some(Built::Different(..))) && !rules.iter().any(|r| r.kind == Kind::Commit) {
        rows.push(one(&Rule { line: 0, text: "commit checked-out".into(), kind: Kind::Commit }, img));
    }
    rows.sort_by_key(key);
    rows
}

/// The same rows when the image may not be the build that is wanted, such as one that is older than a source: each is Not
/// checked, with the reason. Neither a PASS nor a FAIL of a different build says anything about this one.
pub fn in_doubt(rows: Vec<Row>, why: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = rows.into_iter().map(|r| Row { note: why.to_string(), verdict: not_checked(r.verdict, why), rule: r.rule }).collect();
    rows.sort_by_key(key);
    rows
}

/// A verdict without its value, for an image that may be a different build.
pub fn not_checked(v: Verdict, why: &str) -> Verdict {
    Verdict { value: None, found: String::new(), answer: open(why), ..v }
}

/// The rows as a report of the shared kind: its `result()` and `exit_code()` are the words and the numbers of every app.
pub fn report(rows: &[Row]) -> Report {
    Report { title: "Release gate".into(), verdicts: rows.iter().map(|r| r.verdict.clone()).collect(), ..Report::default() }
}

/// The gate of a project, held against its image: None when the project has no gate file.
pub fn of_project(root: &Path, elf: &Path) -> Option<Result<Vec<Row>, String>> {
    held(root, elf).map(|r| r.map(|(rows, _)| rows))
}

/// The same, with which commit the build names.
pub fn held(root: &Path, elf: &Path) -> Option<Result<(Vec<Row>, Built), String>> {
    // A file that is there and cannot be read is an error to show, not "no gate": nothing was held, and that is said.
    let text = match std::fs::read_to_string(root.join(FILE)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(format!("{FILE} cannot be read: {e}"))),
    };
    Some(parse(&text).and_then(|rules| {
        let mut img = Image::open(elf)?;
        let built = img.against(root);
        let rows = check(&rules, &img);
        Ok((match crate::cmake_build::doubt(root, elf) { Some(why) => in_doubt(rows, &why), None => rows }, built))
    }))
}

pub const USAGE: &str = "kernel-cli gate ELF [--gate FILE] [--option-bytes FILE --option-base ADDRESS] [--json]\nkernel-cli gate ELF --record [--keep FOLDER]\n\n  ELF       the image that is about to ship\n  --gate    the rules, one on each line (default: release-gate.txt in this folder). A symbol is matched by the linker's name and by the name in the source (Uart::send, not mangled, no .constprop.0); *send matches any class or module. A mangled name that is not read, such as a template, that holds the wanted name makes the line Not checked\n  --record  print the build-id and sha256 lines of this image, to paste into the gate, and check nothing\n  --keep    with --record: copy the ELF into FOLDER as NAME-SHA12.elf, and add its line to FOLDER/releases.txt (the SHA-256, the build ID, the size, the name). The copy is read back and checked\n  --option-bytes  the option bytes read from the chip, a raw binary file, first byte at --option-base: for readout-protection byte rules. Without it they are read from the image\n  --json    the answer as JSON\n\nThe commit that the build names is compared with the one checked out in the folder of the gate, or else in this folder. A different one is Not checked. When the build names none, that is said and changes nothing: add the line commit checked-out to the gate to have it Not checked.\n\nIn a CMake project with presets every line is Not checked when a source, a header or a CMake file is newer than the ELF, by the time of the files, or when the ELF is of a different preset than the one chosen in the Kernel window, or of a build folder that is not the folder of that preset. The same applies when the compile_commands.json of the build lists a source that no longer exists, or when CMake was run after the build and the debug information of the ELF names a source that no longer exists. A copy of an ELF counts as the build that has the same bytes. When there is none, the answer says that the preset is not known, or for an ELF outside the project that it was not compared with it and can be an older build.\n\nExit 0 when every rule passes, 3 when one fails, 5 when one was not checked, 2 when the input is wrong.";

/// `kernel-cli gate ...`: what to print, what to print on the error line, and the exit code.
pub fn cli(args: &[String]) -> (String, String, i32) {
    match run(args) {
        Ok((out, code)) => (out, String::new(), code),
        Err(e) => (String::new(), e, 2),
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let (mut elf, mut gate, mut record, mut json, mut keep) = (None, None, false, false, None);
    let (mut dump, mut base) = (None, None);
    let mut words = args.iter();
    while let Some(w) = words.next() {
        match w.as_str() {
            "--gate" => gate = Some(words.next().filter(|v| !v.starts_with("--")).cloned().ok_or("--gate needs a file")?),
            "--record" => record = true,
            "--option-bytes" => dump = Some(words.next().filter(|v| !v.starts_with("--")).cloned().ok_or("--option-bytes needs a file")?),
            "--option-base" => base = Some(words.next().filter(|v| !v.starts_with("--")).cloned().ok_or("--option-base needs an address")?),
            "--keep" => keep = Some(words.next().filter(|v| !v.starts_with("--")).cloned().ok_or("--keep needs a folder")?),
            "--json" => json = true,
            f if f.starts_with("--") => return Err(format!("gate has no {f}\n\n{USAGE}")),
            file if elf.is_none() => elf = Some(file.to_string()),
            other => return Err(format!("{other} is a second ELF: gate takes one")),
        }
    }
    let elf = elf.ok_or_else(|| USAGE.to_string())?;
    let mut img = Image::open(Path::new(&elf))?;
    match (dump, base) {
        (None, None) => {}
        (Some(f), Some(a)) => img.set_option_bytes(Path::new(&f), number(&a, u64::MAX)?)?,
        _ => return Err("--option-bytes and --option-base go together".into()),
    }
    if keep.is_some() && !record {
        return Err("--keep goes with --record: kernel-cli gate ELF --record --keep FOLDER".into());
    }
    if record {
        let mut out = format!("# {} ({} bytes)\n{}\n", img.name, img.size, img.record().join("\n"));
        if let Some(dir) = keep {
            out += &keep_image(&img, Path::new(&elf), Path::new(&dir))?;
        }
        return Ok((out, 0));
    }
    let gate = gate.unwrap_or_else(|| FILE.to_string());
    let text = std::fs::read_to_string(&gate).map_err(|e| format!("the gate {gate} cannot be read: {e}. Give --gate FILE, or write {FILE} in this folder"))?;
    let rules = parse(&text).map_err(|e| format!("{gate}:\n{e}"))?;
    // The gate stands in the top folder of its project. One that is kept elsewhere is used from the project's folder.
    let beside = Path::new(&gate).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    // The real place, so that Git's door finds the top of the project also when this folder is one below it, and so that
    // `../gates` or a link is not taken for a folder of the project that it is written from.
    let project = quarter_engine::place::real(beside).ok().filter(|p| p.ancestors().any(|a| a.join(".git").exists())).or_else(|| std::env::current_dir().ok());
    let project = project.unwrap_or_else(|| std::path::PathBuf::from("."));
    let built = img.against(&project);
    let mut rows = check(&rules, &img);
    let places: Vec<std::path::PathBuf> = quarter_engine::place::real(beside).ok().into_iter().chain([project]).chain(std::env::current_dir().ok()).collect();
    let fit = crate::cmake_build::fit_of(Path::new(&elf), &places);
    if let Some(why) = &fit.doubt {
        rows = in_doubt(rows, why);
    }
    let rep = report(&rows);
    let (result, code) = (rep.result(), rep.exit_code());
    if json {
        let rows: Vec<Value> = rows.iter().map(|r| json!({
            "line": r.rule.line,
            "rule": r.rule.text,
            "answer": r.word(),
            "found": r.verdict.found,
            "value": r.verdict.value,
            "note": r.note,
        })).collect();
        let mut v = json!({"elf": img.name, "gate": gate, "result": result, "exit": code, "rows": rows, "commit": built.words()});
        if let Some(n) = fit.open {
            v["preset"] = n.into();
        }
        return Ok((format!("{v:#}\n"), code));
    }
    let mut out = format!("Release gate {gate} on {}\n", img.name);
    for r in &rows {
        let found = if r.verdict.found.is_empty() { String::new() } else { format!(": {}", r.verdict.found) };
        out += &format!("{:<12}{}{found}. {}\n", r.word(), r.rule.text, capital(&r.note));
    }
    // A different one stands in a line of its own above.
    if !matches!(built, Built::Different(..)) {
        out += &format!("{}\n", built.words());
    }
    if let Some(n) = fit.open {
        out += &format!("{n}\n");
    }
    out += &format!("{result}\n");
    Ok((out, code))
}

/// Where the ELF of a released image is kept, and the list of them.
pub const RELEASES: &str = "releases.txt";

/// Copies the image into `dir` under a name that holds its hash, checks the copy by reading it back, and adds its line to
/// the list. The same image kept again changes nothing. A file of that name with other bytes is never written over.
fn keep_image(img: &Image, from: &Path, dir: &Path) -> Result<String, String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| format!("{} cannot be made: {e}", dir.display()))?;
    let stem = Path::new(&img.name).file_stem().map_or_else(|| "image".to_string(), |s| s.to_string_lossy().into_owned());
    let kept = format!("{stem}-{}.elf", &img.sha256[..12]);
    let to = dir.join(&kept);
    let same = |p: &Path| std::fs::read(p).map(|b| quarter_report::sha256(&b) == img.sha256).unwrap_or(false);
    let mut said = String::new();
    if to.exists() {
        if !same(&to) {
            return Err(format!("{} is there with other bytes than this image. It is not written over", to.display()));
        }
        said += &format!("Kept already: {}\n", to.display());
    } else {
        std::fs::copy(from, &to).map_err(|e| format!("the image cannot be copied to {}: {e}", to.display()))?;
        if !same(&to) {
            let _ = std::fs::remove_file(&to);
            return Err(format!("the copy {} does not have the SHA-256 of the image, so it was taken away", to.display()));
        }
        said += &format!("Kept: {}\n", to.display());
    }
    let list = dir.join(RELEASES);
    let line = format!("{}  {}  {}  {}\n", img.sha256, img.build_id.as_deref().unwrap_or("no-build-id"), img.size, kept);
    let before = match std::fs::read_to_string(&list) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{} cannot be read: {e}", list.display())),
    };
    if before.lines().any(|l| l.starts_with(&img.sha256)) {
        said += &format!("{RELEASES} has it already.\n");
    } else {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&list).map_err(|e| format!("{} cannot be written: {e}", list.display()))?;
        let lead = if before.is_empty() || before.ends_with('\n') { "" } else { "\n" };
        f.write_all(format!("{lead}{line}").as_bytes()).map_err(|e| format!("{} cannot be written: {e}", list.display()))?;
        said += &format!("Added to {RELEASES}: {}", line);
    }
    Ok(said)
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}
