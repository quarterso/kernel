//! Crashes of an ESP32, as ESP-IDF's panic handler prints them on the serial line: the reason ("Guru Meditation Error:
//! Core 0 panic'ed (LoadProhibited)"), the register dump, and on Xtensa chips the backtrace of PC:SP pairs. Each code
//! address gets its function and its file and line from the project's ELF, as `idf.py monitor` gives them
//! (https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-guides/fatal-errors.html).
//!
//! The ELF is proven the build that crashed when the "ELF file SHA256" the chip printed is the start of the SHA-256 of
//! the file: ESP-IDF keeps that hash of the ELF in the app. RISC-V chips (ESP32-C3, C6, H2) print no backtrace: only the
//! pc (MEPC) and the return address (RA) are named. No dump from a real board has passed yet: [`crate::unproven`] says so.

use std::collections::BTreeMap;

use addr2line::gimli::{self, EndianSlice, LittleEndian};
use object::{Object, ObjectSection, ObjectSymbol, SymbolKind};

/// Lines of a log before the panic that are looked through for it.
const MOST_LINES: usize = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isa {
    Xtensa,
    RiscV,
}

impl Isa {
    pub fn name(self) -> &'static str {
        match self {
            Isa::Xtensa => "Xtensa (ESP32, S2, S3)",
            Isa::RiscV => "RISC-V (ESP32-C3, C6, H2)",
        }
    }
}

/// What the panic handler printed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Panic {
    /// "LoadProhibited", "abort() was called", "Stack overflow in task main".
    pub reason: String,
    pub core: Option<u32>,
    pub isa: Option<Isa>,
    /// By the names the chip printed: "PC", "EXCVADDR", "MEPC", "MTVAL".
    pub regs: BTreeMap<String, u32>,
    /// The pcs of the backtrace, the crashed one first.
    pub backtrace: Vec<u32>,
    /// The backtrace ends in "|<-CORRUPTED": the stack was damaged there.
    pub corrupted: bool,
    /// A Backtrace line was read. Without one only the pc and the return address are known.
    pub calls: bool,
    /// What stands in the Backtrace line and is no whole pair of PC:SP, such as the mark that it goes on.
    pub unread: Vec<String>,
    /// Backtraces of the other core behind the first one, which are not read.
    pub others: usize,
    /// The start of the SHA-256 of the ELF that the chip runs, as it printed it.
    pub elf_sha: Option<String>,
    /// The chip printed the registers of its other core too. They are not of the crash, and are not kept.
    pub other_core: bool,
    /// Crashes that stand before this one in the text. The last one is read.
    pub before: usize,
}

/// The first line of a failed assert, or of a stack overflow that FreeRTOS found. No "Guru Meditation" and no register
/// dump come with these.
fn abort_line(line: &str) -> bool {
    line.starts_with("assert failed:") || line.starts_with("***ERROR***")
}

/// The line in which an Xtensa chip gives the calls that led to a crash, as pairs of PC:SP.
fn backtrace_line(line: &str) -> bool {
    line.trim().strip_prefix("Backtrace:").and_then(|r| r.split_whitespace().next()).and_then(|w| w.split_once(':')).is_some_and(|(pc, sp)| pc.starts_with("0x") && sp.starts_with("0x"))
}

/// `0x400d1234:0x3ffb0000`, both with all their digits.
fn pair(w: &str) -> bool {
    let whole = |a: &str| a.strip_prefix("0x").is_some_and(|d| d.len() == 8 && d.bytes().all(|b| b.is_ascii_hexdigit()));
    w.split_once(':').is_some_and(|(pc, sp)| whole(pc) && whole(sp))
}

/// Whether a text holds a crash of ESP-IDF.
pub fn is_panic(text: &str) -> bool {
    text.contains("Guru Meditation Error")
        || text.contains("abort() was called at PC")
        || (text.contains("register dump:") && (text.contains("MEPC") || text.contains("EXCVADDR")))
        || (text.lines().any(|l| abort_line(l.trim())) && text.lines().any(backtrace_line))
}

fn hex(s: &str) -> Option<u32> {
    u32::from_str_radix(s.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok()
}

/// Reads the panic. None when the text holds no crash of ESP-IDF.
pub fn read(text: &str) -> Option<Panic> {
    if !is_panic(text) {
        return None;
    }
    let mut p = Panic::default();
    // `whole`: this crash has its registers or its backtrace, so the next first line begins another one. `other`: these lines
    // are of the core that did not crash; ESP-IDF prints the one that did first.
    let (mut whole, mut dumped, mut other) = (false, false, false);
    for line in text.lines().map(str::trim) {
        // Another panic begins: nothing of the one before belongs to it.
        if begins(line) && (whole || !p.regs.is_empty()) {
            p = Panic { before: p.before + 1, ..Panic::default() };
            (whole, dumped, other) = (false, false, false);
        }
        if line.ends_with("register dump:") {
            other = dumped;
            p.other_core |= other;
            (whole, dumped) = (true, true);
            continue;
        }
        if let Some(rest) = line.split("Guru Meditation Error:").nth(1) {
            p.core = rest.split("Core").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse().ok());
            p.reason = rest.split_once('(').and_then(|(_, r)| r.split_once(')')).map_or_else(|| rest.trim().to_string(), |(r, _)| r.to_string());
        } else if let Some(rest) = line.split("abort() was called at PC").nth(1) {
            // A stack overflow that FreeRTOS found says so first, and then calls abort().
            if p.reason.is_empty() {
                p.reason = "abort() was called".into();
            }
            if let Some(pc) = rest.split_whitespace().next().and_then(hex) {
                p.regs.entry("PC".into()).or_insert(pc);
                p.backtrace.push(pc);
            }
            p.core = rest.split("core").nth(1).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse().ok());
        } else if line.starts_with("***ERROR***") && p.reason.is_empty() {
            p.reason = line.trim_start_matches("***ERROR***").trim().trim_end_matches('.').to_string();
        } else if line.starts_with("assert failed:") && p.reason.is_empty() {
            p.reason = line.to_string();
        } else if let Some(rest) = line.strip_prefix("Backtrace:") {
            whole = true;
            // A watchdog prints the core that hangs first, and the other one behind it.
            if other || p.calls {
                p.others += 1;
                continue;
            }
            p.corrupted |= rest.contains("CORRUPTED");
            // The first one is where it stopped, also when that is 0: a call through a null pointer.
            let pcs: Vec<u32> = rest.split_whitespace().filter_map(|w| w.split(':').next().filter(|a| a.starts_with("0x")).and_then(hex)).enumerate().filter(|(i, a)| *i == 0 || *a != 0).map(|(_, a)| a).collect();
            // abort() named its pc already: it is the first of the backtrace too.
            if !pcs.is_empty() {
                p.calls = true;
                p.unread = rest.split_whitespace().filter(|w| !w.contains("CORRUPTED") && !pair(w)).map(String::from).collect();
                p.backtrace = pcs;
            }
        } else if let Some(rest) = line.strip_prefix("ELF file SHA256:") {
            p.elf_sha = rest.split_whitespace().next().map(|s| s.to_ascii_lowercase()).filter(|s| s.len() >= 8 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        } else if !other && line.contains(':') && line.contains("0x") {
            // "PC      : 0x400d1234  PS      : 0x00060730", and "MEPC    : 0x42000a3e  RA      : 0x42000a2a".
            let mut words = line.split_whitespace().peekable();
            while let Some(w) = words.next() {
                let name = w.trim_end_matches(':');
                if !name.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '/') {
                    continue;
                }
                if words.peek() == Some(&":") {
                    words.next();
                }
                if let Some(v) = words.peek().filter(|v| v.starts_with("0x")).and_then(|v| hex(v)) {
                    words.next();
                    // The first dump is that of the core that crashed.
                    p.regs.entry(name.to_ascii_uppercase()).or_insert(v);
                }
            }
        }
    }
    p.isa = if p.regs.contains_key("MEPC") { Some(Isa::RiscV) } else if p.regs.contains_key("PC") || p.regs.contains_key("EXCVADDR") || !p.backtrace.is_empty() { Some(Isa::Xtensa) } else { None };
    if p.backtrace.is_empty() {
        // RISC-V prints no backtrace: where it was, and where it would have gone back to. A pc of 0 stays: without it the
        // caller would stand there as the place of the crash.
        p.backtrace = ["MEPC", "PC", "RA"].iter().filter_map(|r| p.regs.get(*r).copied().filter(|a| *r != "RA" || *a != 0)).collect();
        p.backtrace.dedup();
    }
    if p.reason.is_empty() {
        p.reason = "a crash".into();
    }
    Some(p)
}

/// Whether a panic begins in this line.
fn begins(l: &str) -> bool {
    l.contains("Guru Meditation Error") || l.contains("abort() was called at PC") || abort_line(l)
}

/// Whether a panic begins in line `i`. The abort() that FreeRTOS calls right behind its own "***ERROR***" belongs to that one.
pub(crate) fn begins_at(lines: &[&str], i: usize) -> bool {
    let said = || lines[..i].iter().rev().map(|l| l.trim()).find(|l| !l.is_empty()).is_some_and(|l| l.starts_with("***ERROR***"));
    begins(lines[i]) && !(lines[i].contains("abort() was called at PC") && said())
}

/// The crash in the last lines of a serial log, from the line where it began, for the crash page.
pub fn in_log(log: &[&str]) -> Option<String> {
    let from = log.len().saturating_sub(MOST_LINES);
    let begin = (from..log.len()).rev().find(|i| begins_at(log, *i))?;
    let text = log[begin..].join("\n");
    // Only when the dump is whole: its backtrace, or a RISC-V register dump with its pc.
    let p = read(&text)?;
    (!p.backtrace.is_empty()).then_some(text)
}

/// One code address of the crash, as the ELF names it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame {
    pub at: u32,
    pub function: Option<String>,
    /// File and line, the innermost first when functions were inlined there.
    pub lines: Vec<(String, String, u32)>,
}

impl Frame {
    /// "read_sensor, main.c:26" or "read_sensor" or "0x400d1234".
    pub fn words(&self) -> String {
        let name = self.lines.first().map(|l| l.0.clone()).filter(|n| !n.is_empty()).or_else(|| self.function.clone());
        match (name, self.lines.first()) {
            (Some(n), Some((_, f, l))) if *l > 0 => format!("{n}, {}:{l}", f.rsplit(['/', '\\']).next().unwrap_or(f)),
            (Some(n), _) => n,
            (None, _) => format!("0x{:08x}", self.at),
        }
    }
}

/// The crash with its places in the ELF, and what is sure of it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Report {
    pub panic: Panic,
    pub frames: Vec<Frame>,
    /// The ELF is the build that crashed: Some(true) the hash matches, Some(false) it does not, None nobody can tell.
    pub same_build: Option<bool>,
    pub notes: Vec<String>,
}

impl Report {
    /// The first line of the page: "LoadProhibited on core 0, in read_sensor, main.c:26".
    pub fn headline(&self) -> String {
        let core = self.panic.core.map_or(String::new(), |c| format!(" on core {c}"));
        match self.frames.first() {
            Some(f) => format!("{}{core}, in {}.", self.panic.reason, f.words()),
            None => format!("{}{core}.", self.panic.reason),
        }
    }
}

/// The places of the crash in an ELF of the build: `elf` is the whole file.
pub fn report(p: &Panic, elf: Option<&[u8]>) -> Report {
    let mut r = Report { panic: p.clone(), ..Report::default() };
    let mut left_out = vec![];
    if p.other_core {
        left_out.push("The text has the registers of the other core too. They are not of the crash, and are not shown.".to_string());
    }
    if p.before > 0 {
        left_out.push(format!("The text has {} crashes. Only the last one is read.", p.before + 1));
    }
    let Some(all) = elf else {
        r.notes.push("No ELF selected: the addresses have no function or line. Select the .elf of the build in its build folder.".into());
        r.notes.extend(left_out);
        r.frames = p.backtrace.iter().map(|at| Frame { at: *at, ..Frame::default() }).collect();
        return r;
    };
    r.same_build = p.elf_sha.as_ref().map(|printed| quarter_report::sha256(all).starts_with(printed.as_str()));
    match r.same_build {
        Some(true) => {}
        Some(false) => r.notes.push("This ELF is not the build that crashed: the chip printed another ELF file SHA256. The names below may be of other code.".into()),
        None => r.notes.push("The log has no \"ELF file SHA256\" line, so nothing proves that this ELF is the build that crashed.".into()),
    }
    r.notes.extend(left_out);
    match named(all, p.isa, &p.backtrace) {
        Ok((frames, note)) => {
            r.notes.extend(note);
            r.frames = frames;
        }
        Err(e) => {
            r.notes.push(e);
            r.frames = p.backtrace.iter().map(|at| Frame { at: *at, ..Frame::default() }).collect();
        }
    }
    if p.corrupted {
        r.notes.push("The backtrace ends in CORRUPTED: the stack was damaged there, so the frames after it are not known.".into());
    }
    if p.isa == Some(Isa::RiscV) {
        r.notes.push("RISC-V chips print no backtrace: only the pc and the return address are named. The rest of the call stack is in the stack memory the chip printed, and is not read here.".into());
    }
    r
}

/// Function, file and line of each address, from the symbols and the DWARF of an ELF; and what to say of the ELF. The first
/// address is where the chip stopped. On RISC-V the ones after it are return addresses, which lie behind the call: the call is
/// looked up. Xtensa's panic handler has taken that off already.
fn named(all: &[u8], isa: Option<Isa>, addresses: &[u32]) -> Result<(Vec<Frame>, Option<String>), String> {
    let file = object::File::parse(all).map_err(|e| format!("The ELF could not be read: {e}."))?;
    let machine = match file.architecture() {
        object::Architecture::Xtensa => Some(Isa::Xtensa),
        object::Architecture::Riscv32 => Some(Isa::RiscV),
        _ => None,
    };
    let note = match (machine, isa) {
        (Some(m), Some(i)) if m != i => Some(format!("The ELF is for {}, and the crash is of {}: the names may be of another program.", m.name(), i.name())),
        (None, _) => Some(format!("The ELF is for {:?}, not for an ESP32: the names may be of another program.", file.architecture())),
        _ => None,
    };
    let mut symbols: Vec<(u64, u64, String)> = file.symbols().filter(|s| s.kind() == SymbolKind::Text && s.size() > 0).filter_map(|s| Some((s.address(), s.size(), crate::crash::program::plain_name(s.name().ok()?)))).collect();
    symbols.sort_by_key(|s| s.0);
    let mut sections: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for s in file.sections() {
        if let (Ok(name), Ok(data)) = (s.name(), s.uncompressed_data()) {
            if let Some(n) = name.strip_prefix(".debug_") {
                sections.insert(n.to_string(), data.into_owned());
            }
        }
    }
    let dwarf = gimli::Dwarf::load(|id| Ok::<_, gimli::Error>(EndianSlice::new(sections.get(id.name().trim_start_matches(".debug_")).map_or(&[][..], Vec::as_slice), LittleEndian))).map_err(|e| format!("The debug information of the ELF is damaged: {e}."))?;
    let ctx = addr2line::Context::from_dwarf(dwarf).ok();
    let frames = addresses.iter().enumerate().map(|(i, at)| {
        let a = u64::from(if i > 0 && isa == Some(Isa::RiscV) { at.saturating_sub(1) } else { *at });
        let i = symbols.partition_point(|s| s.0 <= a);
        let function = i.checked_sub(1).map(|i| &symbols[i]).filter(|s| a < s.0 + s.1).map(|s| s.2.clone());
        let mut lines = vec![];
        if let Some(Ok(mut frames)) = ctx.as_ref().map(|c| c.find_frames(a).skip_all_loads()) {
            while let Ok(Some(f)) = frames.next() {
                let name = f.function.as_ref().and_then(|n| n.raw_name().ok()).map(|n| crate::crash::program::plain_name(&n)).unwrap_or_default();
                let (file, line) = f.location.map(|l| (l.file.unwrap_or_default().to_string(), l.line.unwrap_or(0))).unwrap_or_default();
                lines.push((name, file, line));
                if lines.len() == 16 {
                    break;
                }
            }
        }
        Frame { at: *at, function, lines }
    }).collect();
    Ok((frames, note))
}

/// The page and the workbook of an ESP32's crash, as for a Cortex-M one: what crashed and where, whether the ELF is the
/// build, the backtrace with its lines, the registers, and what is not proven. `elf` is its name and its bytes.
pub fn page(r: &Report, text: &str, elf: Option<(&str, &[u8])>, company: &str) -> quarter_report::Report {
    use quarter_report::{Cell, Part, Source, Table};
    let mut parts = vec![];
    let build = match r.same_build {
        Some(true) => "Build matches: the ELF file SHA256 the chip printed is the start of this ELF's.",
        Some(false) => "Not the build that crashed: the chip printed another ELF file SHA256.",
        None => "Build not proven: the log has no ELF file SHA256, or no ELF was selected.",
    };
    parts.push(Part::Head("Is this the build that crashed?".into()));
    parts.push(Part::Text(build.into()));
    let rows = r.frames.iter().map(|f| {
        let (name, place) = match (f.lines.first(), &f.function) {
            (Some((n, file, line)), _) if *line > 0 => (if n.is_empty() { f.function.clone().unwrap_or_default() } else { n.clone() }, format!("{file}:{line}")),
            (_, Some(n)) => (n.clone(), String::new()),
            _ => (String::new(), String::new()),
        };
        vec![Cell::from(format!("0x{:08x}", f.at).as_str()), Cell::from(name.as_str()), Cell::from(place.as_str())]
    }).collect();
    let title = if r.panic.backtrace.len() > 2 { "Backtrace" } else { "Where it stopped" };
    parts.push(Part::Table(Table { title: title.into(), head: ["Address", "Function", "File and line"].map(String::from).to_vec(), rows }));
    parts.push(Part::Head("What this does not prove".into()));
    parts.push(Part::List(r.notes.clone()));
    parts.push(Part::Head("Registers read from the text".into()));
    parts.push(Part::Facts(r.panic.regs.iter().map(|(n, v)| (n.clone(), format!("0x{v:08x}"))).collect()));
    let mut sources = vec![Source { name: "the pasted text".into(), sha256: quarter_report::sha256(text.as_bytes()) }];
    sources.extend(elf.map(|(n, b)| Source { name: n.into(), sha256: quarter_report::sha256(b) }));
    quarter_report::Report {
        title: elf.map_or_else(|| "ESP32 crash analysis".to_string(), |(n, _)| format!("ESP32 crash analysis: {n}")),
        company: company.into(),
        made_by: format!("Kernel {}", env!("CARGO_PKG_VERSION")),
        date: quarter_report::today(),
        summary: r.headline(),
        parts,
        how: vec!["The crash was read as ESP-IDF's panic handler prints it. Functions and lines come from the symbol table and the DWARF debug information in the ELF, by address, as addr2line gives them.".into()],
        settings: vec![("Processor".into(), r.panic.isa.map_or("not known".into(), |i| i.name().to_string()))],
        sources,
        last_word: "This report shows what the chip printed and what the ELF contains at those addresses. It does not give the root cause. That is for the engineer to find.".into(),
        unproven: crate::unproven(),
        ..quarter_report::Report::default()
    }
}

/// The same in short, for a ticket or a chat.
pub fn words(r: &Report) -> String {
    let mut s = format!("{}\n", r.headline());
    s += match r.same_build { Some(true) => "Build matches (ELF file SHA256).\n", Some(false) => "Not the build that crashed (ELF file SHA256 differs).\n", None => "Build not proven.\n" };
    for f in &r.frames {
        s += &format!("  0x{:08x}  {}\n", f.at, f.words());
    }
    for n in &r.notes {
        s += &format!("[not proven] {n}\n");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const ELF: &[u8] = include_bytes!("../../crash-sample/thermometer.elf");

    /// A panic as ESP-IDF 5 prints it on an ESP32, with the addresses of the sample program (an Arm ELF: no Xtensa
    /// compiler is at hand for the test, and the lookup by DWARF is the same for both).
    fn xtensa(sha: &str) -> String {
        format!("I (312) main_task: Calling app_main()\nGuru Meditation Error: Core  0 panic'ed (LoadProhibited). Exception was unhandled.\n\nCore  0 register dump:\nPC      : 0x08000050  PS      : 0x00060830  A0      : 0x80000077  A1      : 0x3ffb4ef0\nA2      : 0x00000000  A3      : 0x3ffb4f30  A4      : 0x00000001  A5      : 0x3ffb4f50\nEXCVADDR: 0x00000000  LBEG    : 0x400014fd  LEND    : 0x4000150d  LCOUNT  : 0xfffffffd\n\n\nBacktrace: 0x08000050:0x3ffb4ef0 0x08000074:0x3ffb4f10 0x0800009a:0x3ffb4f30 |<-CORRUPTED\n\n\nELF file SHA256: {sha}\n\nRebooting...\n")
    }

    #[test]
    fn an_xtensa_panic_is_read_with_its_backtrace_and_named_from_the_elf() {
        let sha = quarter_report::sha256(ELF)[..16].to_string();
        let p = read(&xtensa(&sha)).unwrap();
        assert_eq!((p.reason.as_str(), p.core, p.isa), ("LoadProhibited", Some(0), Some(Isa::Xtensa)));
        assert_eq!(p.backtrace, [0x0800_0050, 0x0800_0074, 0x0800_009a]);
        assert_eq!((p.regs["PC"], p.regs["EXCVADDR"], p.regs["A0"]), (0x0800_0050, 0, 0x8000_0077));
        assert!(p.corrupted);
        let r = report(&p, Some(ELF));
        assert_eq!(r.same_build, Some(true));
        assert!(r.frames[0].words().starts_with("read_sensor, main.c:26"), "{:?}", r.frames[0]);
        assert!(r.headline().starts_with("LoadProhibited on core 0, in read_sensor, main.c:26"), "{}", r.headline());
        assert!(r.notes.iter().any(|n| n.contains("CORRUPTED")));
        assert!(r.notes.iter().any(|n| n.contains("not for an ESP32")), "an Arm ELF is said to be one: {:?}", r.notes);
    }

    #[test]
    fn the_report_has_the_backtrace_lines_and_the_build() {
        let sha = quarter_report::sha256(ELF)[..16].to_string();
        let r = report(&read(&xtensa(&sha)).unwrap(), Some(ELF));
        let page = page(&r, &xtensa(&sha), Some(("thermometer.elf", ELF)), "Quarter");
        assert!(page.summary.starts_with("LoadProhibited on core 0, in read_sensor, main.c:26"), "{}", page.summary);
        let backtrace = page.parts.iter().find_map(|p| if let quarter_report::Part::Table(t) = p { Some(t) } else { None }).unwrap();
        assert_eq!((backtrace.title.as_str(), backtrace.rows.len()), ("Backtrace", 3));
        assert!(page.parts.iter().any(|p| matches!(p, quarter_report::Part::Text(t) if t.starts_with("Build matches"))));
        assert_eq!(page.sources.len(), 2);
        let html = quarter_report::page::page(&page);
        assert!(html.contains("main.c:26") && html.contains("ESP32 crash analysis"));
        let w = words(&r);
        assert!(w.starts_with("LoadProhibited on core 0") && w.contains("0x08000050  read_sensor, main.c:26") && w.contains("Build matches"), "{w}");
    }

    #[test]
    fn another_build_and_no_hash_are_said() {
        let p = read(&xtensa("0123456789abcdef")).unwrap();
        let r = report(&p, Some(ELF));
        assert_eq!(r.same_build, Some(false));
        assert!(r.notes[0].contains("not the build that crashed"));
        let p = read(&xtensa("x").replace("ELF file SHA256: x", "")).unwrap();
        assert_eq!(report(&p, Some(ELF)).same_build, None);
        let r = report(&p, None);
        assert_eq!(r.frames[0].words(), "0x08000050");
        assert!(r.notes[0].contains("No ELF"));
    }

    #[test]
    fn a_risc_v_panic_names_its_pc_and_return_address() {
        let text = "Guru Meditation Error: Core  0 panic'ed (Load access fault). Exception was unhandled.\n\nCore  0 register dump:\nMEPC    : 0x08000050  RA      : 0x08000076  SP      : 0x3fc8f0b0  GP      : 0x3fc8b400\nMSTATUS : 0x00001881  MTVEC   : 0x40380001  MCAUSE  : 0x00000005  MTVAL   : 0x00000000\nMHARTID : 0x00000000\n\nStack memory:\n3fc8f0b0: 0x00000000 0x00000000\n";
        let p = read(text).unwrap();
        assert_eq!((p.reason.as_str(), p.isa, p.backtrace.clone()), ("Load access fault", Some(Isa::RiscV), vec![0x0800_0050, 0x0800_0076]));
        let r = report(&p, Some(ELF));
        assert!(r.frames[0].words().starts_with("read_sensor"), "{:?}", r.frames);
        assert!(r.notes.iter().any(|n| n.contains("no backtrace")));
    }

    #[test]
    fn abort_and_the_end_of_a_log_are_found() {
        let text = "abort() was called at PC 0x08000050 on core 0\n\nBacktrace: 0x08000050:0x3ffb0000 0x08000074:0x3ffb0020\n";
        let p = read(text).unwrap();
        assert_eq!((p.reason.as_str(), p.core, p.backtrace.len()), ("abort() was called", Some(0), 2));
        let mut log: Vec<String> = (0..20).map(|i| format!("temp={i}")).collect();
        log.extend(xtensa("1").lines().map(String::from));
        let lines: Vec<&str> = log.iter().map(String::as_str).collect();
        let found = in_log(&lines).unwrap();
        assert!(found.starts_with("Guru Meditation Error"), "{found}");
        assert!(in_log(&["temp=1", "Guru Meditation Error: Core  0 panic'ed (LoadProhibited)."]).is_none(), "not before its backtrace came");
        assert!(read("temp=23.5\nPC counter 3").is_none());
    }
}
