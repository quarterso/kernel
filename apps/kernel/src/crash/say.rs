//! The answer as a page to hand on, as a workbook, and as plain text for a ticket.

use quarter_report::{Cell, Code, Part, Report, Source, Table};

use super::program::Program;
use super::read::Crash;
use super::calls::{How, Step};
use super::tasks::{Task, Tasks};
use super::vars::{Item, State};
use super::{Answer, Build, Lines, Spot};

fn shown(v: u32) -> String {
    format!("{v:#010x}")
}

fn table(title: &str, head: &[&str], rows: Vec<Vec<Cell>>) -> Table {
    Table { title: title.into(), head: head.iter().map(|h| h.to_string()).collect(), rows }
}

/// The functions at a place, the innermost first, each with its line.
pub fn chain(s: &Spot) -> Vec<(String, String)> {
    let Some(p) = &s.place else { return vec![] };
    if p.frames.is_empty() {
        return p.function.iter().map(|(n, o)| (n.clone(), format!("{o} bytes into it"))).collect();
    }
    p.frames.iter().map(|f| (f.function.clone(), if f.line == 0 { String::new() } else { format!("{}:{}", f.file, f.line) })).collect()
}

/// The same on one line, with the names of the files alone.
pub fn in_place(s: &Spot) -> String {
    s.place.as_ref().map(|p| p.text()).unwrap_or_default()
}

/// The note under every piece of source.
pub fn source_note(l: &Lines) -> String {
    format!("Read from this computer. Nothing proves that this is the source of this build.{}", if l.newer { " The file is newer than the ELF, so the line may have moved." } else { "" })
}

pub fn build_word(a: &Answer) -> &'static str {
    match a.build {
        Build::NoElf => "No ELF",
        Build::Same if a.by_memory => "Program memory matches",
        Build::Same => "Build ID matches",
        Build::Other => "Different build",
        Build::Doubtful => "May be a different build",
        Build::Unproven => "Not proven",
    }
}

fn spot(s: &Spot, parts: &mut Vec<Part>) {
    let title = if s.name == "pc" { format!("Program counter: pc = {}", shown(s.value)) } else { format!("Link register: lr = {}", shown(s.value)) };
    parts.push(Part::Item { title, about: s.means.clone(), notes: s.remarks.clone() });
    let c = chain(s);
    if !c.is_empty() {
        let rows = c.iter().enumerate().map(|(i, (f, l))| vec![if i == 0 { "in".into() } else { "inlined into".into() }, f.as_str().into(), l.as_str().into()]).collect();
        parts.push(Part::Table(table("", &["", "Function", "Source line"], rows)));
    }
    if let Some(l) = &s.lines {
        parts.push(Part::Code(Code { title: l.path.display().to_string(), first: l.first, lines: l.text.clone(), marked: Some(l.hit), note: source_note(l) }));
    }
}

/// How a function of the confirmed calls was left.
pub fn how(s: &Step) -> &'static str {
    match s.how { How::Crashed => "stopped in", How::Called => "called from", How::Interrupted => "interrupted", How::Switched => "switched out in" }
}

/// The variables of one function that have a value or could have one, each on a line, and those that the compiler kept nothing of
/// together in one.
pub fn variables(all: &[Item]) -> Vec<String> {
    let own = |i: &Item| if i.function.is_empty() { String::new() } else { format!("{}: ", i.function) };
    let mut out: Vec<String> = all.iter().filter(|i| i.state != State::OptimizedAway).map(|i| format!("{}{} = {}", own(i), i.name, i.value())).collect();
    let gone: Vec<String> = all.iter().filter(|i| i.state == State::OptimizedAway).map(|i| format!("{}{}", own(i), i.name)).collect();
    if !gone.is_empty() {
        out.push(format!("optimized away: {}", gone.join(", ")));
    }
    out
}

/// The variables of the functions on the stack, for a table.
fn variable_rows(a: &Answer) -> Vec<Vec<Cell>> {
    a.vars.iter().enumerate().flat_map(|(n, all)| all.iter().map(move |i| vec![format!("#{n} {}", i.function).into(), i.name.as_str().into(), i.ty.as_str().into(), if i.argument { "argument" } else { "local" }.into(), i.value().into()])).collect()
}

/// The name of a task, or where it lies when it has none.
pub fn task_name(t: &Task) -> String {
    if t.name.is_empty() { format!("without a name at {}", shown(t.at)) } else { t.name.clone() }
}

/// "worker: waiting, priority 5, stack 48 of 256 bytes in use".
pub fn task_line(t: &Task) -> String {
    format!("{}: {}, priority {}, stack {}", task_name(t), t.state, t.priority.map_or("not known".into(), |p| p.to_string()), t.stack())
}

/// Below the line of a task: its calls with their variables, and why they end when they are not whole.
pub fn task_calls(t: &Task) -> Vec<String> {
    if t.running && !t.calls.all.is_empty() {
        return vec!["Its calls are those of the crash.".into()];
    }
    let mut out: Vec<String> = t.calls.all.iter().enumerate().flat_map(|(n, s)| {
        let own = variables(t.vars.get(n).map_or(&[][..], Vec::as_slice));
        std::iter::once(format!("#{n} {} {}, pc {}", how(s), s.place.text(), shown(s.pc))).chain(own.into_iter().map(|v| format!("     {v}")))
    }).collect();
    if !t.calls.whole {
        out.push(t.calls.end.clone());
    }
    out
}

fn task_parts(t: &Tasks, parts: &mut Vec<Part>) {
    let rows = t.all.iter().map(|t| vec![task_name(t).into(), t.state.as_str().into(), t.priority.map_or("not known".into(), |p| p.to_string()).into(), t.stack().into()]).collect();
    parts.push(Part::Table(table(&format!("Tasks of {} at the crash", t.system), &["Task", "State", "Priority", "Stack"], rows)));
    parts.push(Part::Text(t.end.clone()));
    let others = || t.all.iter().filter(|t| !(t.running && !t.calls.all.is_empty()));
    let calls: Vec<Vec<Cell>> = others().flat_map(|t| t.calls.all.iter().map(move |s| vec![task_name(t).into(), how(s).into(), s.place.text().into(), shown(s.pc).into()])).collect();
    if !calls.is_empty() {
        parts.push(Part::Table(table("Call stacks of the other tasks, confirmed", &["Task", "", "Function", "pc"], calls)));
    }
    let open: Vec<String> = others().filter(|t| !t.calls.whole).map(|t| format!("{}: {}", task_name(t), t.calls.end)).collect();
    if !open.is_empty() {
        parts.push(Part::List(open));
    }
    let vars: Vec<Vec<Cell>> = others().flat_map(|t| t.vars.iter().flatten().map(move |i| vec![task_name(t).into(), i.function.as_str().into(), i.name.as_str().into(), i.ty.as_str().into(), i.value().into()])).collect();
    if !vars.is_empty() {
        parts.push(Part::Table(table("Arguments and locals of the other tasks", &["Task", "Function", "Variable", "Type", "Value"], vars)));
    }
}

pub fn report(c: &Crash, a: &Answer, p: Option<&Program>, text: &str, company: &str) -> Report {
    let mut parts = vec![];
    // Right under the first line: whether the names in it are those of this program at all.
    if p.is_some() {
        parts.push(Part::Head(format!("Is this the build that crashed? {}", build_word(a))));
        parts.push(Part::Text(a.build_text.clone()));
    }
    if !a.warns.is_empty() || !a.signs.is_empty() {
        parts.push(Part::Head("Warnings".into()));
        parts.push(Part::List(a.signs.iter().chain(&a.warns).cloned().collect()));
    }
    if !a.bits.is_empty() {
        let rows = a.bits.iter().map(|b| vec![format!("{}\u{a0}bit\u{a0}{}", b.of.name(), b.bit).into(), b.name.into(), b.plain.into()]).collect();
        parts.push(Part::Table(table("Fault status bits set", &["Register", "Bit", "Meaning"], rows)));
    }
    if !a.addresses.is_empty() {
        let rows = a.addresses.iter().map(|f| vec![f.name.as_str().into(), f.value.as_str().into(), match f.sure { Some(true) => "valid", Some(false) => "not\u{a0}valid", None => "not\u{a0}known" }.into(), f.text.as_str().into()]).collect();
        parts.push(Part::Table(table("Fault address", &["Register", "Value", "Valid", "Meaning"], rows)));
    }
    if a.pc.is_some() || a.lr.is_some() {
        parts.push(Part::Head("Location in the program".into()));
        a.pc.iter().chain(&a.lr).for_each(|s| spot(s, &mut parts));
    }
    if !a.remarks.is_empty() {
        parts.push(Part::List(a.remarks.clone()));
    }
    if !a.calls.all.is_empty() {
        let rows = a.calls.all.iter().map(|s| vec![how(s).into(), s.place.text().into(), shown(s.pc).into(), s.sp.map_or_else(|| "not\u{a0}known".into(), shown).into()]).collect();
        parts.push(Part::Table(table("Call stack, confirmed", &["", "Function", "pc", "Stack pointer"], rows)));
    }
    if p.is_some() {
        parts.push(Part::Text(a.calls.end.clone()));
    }
    if a.vars.iter().any(|v| !v.is_empty()) {
        parts.push(Part::Table(table("Arguments and locals at the crash", &["Function", "Variable", "Type", "", "Value"], variable_rows(a))));
    }
    if !a.shown.is_empty() {
        let rows = a.shown.iter().map(|i| vec![i.name.as_str().into(), i.ty.as_str().into(), i.value().into()]).collect();
        parts.push(Part::Table(table("Variables you asked for", &["Variable", "Type", "Value"], rows)));
    }
    if let Some(t) = &a.tasks {
        task_parts(t, &mut parts);
    }
    if !a.maybe.is_empty() {
        let open = a.open();
        let word = |s: &Spot| if a.is_confirmed(s) { ", confirmed above" } else if open.contains(&s) { "" } else { ". Not a caller: it lies in the frame of a confirmed call" };
        let rows = a.maybe.iter().map(|s| vec![s.name.as_str().into(), shown(s.value).into(), (in_place(s) + word(s)).into()]).collect();
        parts.push(Part::Table(table("Possible call stack, not confirmed", &["Stack address", "Value", "Possible caller"], rows)));
        parts.push(Part::Text(format!("Each of these words is the address right after a call in this ELF. Some may be stale: old return addresses stay on the stack until they are overwritten.{}", if a.more > 0 { format!(" {} more not shown.", a.more) } else { String::new() })));
    }
    parts.push(Part::Head("What this does not prove".into()));
    parts.push(Part::List(a.not.clone()));
    parts.push(Part::Head("Registers read from the text".into()));
    parts.push(Part::Facts(c.regs.iter().filter(|(r, _)| !c.by_words.contains(r)).map(|(r, v)| (r.name(), shown(*v))).collect()));

    let mut not_read: Vec<String> = a.missing.clone();
    not_read.extend(c.notes.iter().cloned());
    if !c.unused.is_empty() {
        not_read.push(format!("{} with numbers in the text not used. The first: {}", if c.unused.len() == 1 { "One line".into() } else { format!("{} lines", c.unused.len()) }, c.unused[0]));
    }
    let mut way = vec![match a.arch {
        Some(x) => format!("The bits were decoded according to {}.", x.source()),
        None => "The bits were decoded according to Arm DDI 0403E.e, B3.2.15 and B3.2.16, and STKOF according to Arm 107706 version 1.0, 3.1.4.".into(),
    }];
    if p.is_some() {
        way.push("Functions and lines come from the symbol table and the DWARF debug information in the ELF. If the two disagree on the function, no line is given.".into());
        way.push("lr holds the address after a call, so the line shown is the line of that call.".into());
        way.push("A word on the stack is listed as a possible return address if it is odd and a BL or BLX in this ELF ends right before that address.".into());
    }
    if a.by_memory {
        way.push("The build is proven by the program memory of the chip: the bytes that the ELF loads outside of the RAM, or the build ID among them, were compared with the bytes at the same addresses.".into());
    }
    if !a.calls.all.is_empty() {
        way.push("A call is confirmed when the frame information of the ELF (.debug_frame) and the saved registers and memory give its return address, and the call before that address goes to the function below it. A value that is not in the dump is not known, and the list ends there.".into());
    }
    if a.vars.iter().chain([&a.shown]).any(|v| !v.is_empty()) {
        way.push("Where a variable lies and its type come from the debug information in the ELF, and its value from the registers and the memory of the dump. A constant in the flash is read from the ELF, and that is said. Optimized away: the compiler kept nothing of it at that place. Not known: it was in a register that was not saved. Not in the dump: its memory was not saved.".into());
    }
    if a.tasks.is_some() {
        way.push("The tasks are read from the lists that the RTOS keeps in the RAM. Their registers are where the RTOS put them when it switched. The highest use of a stack is counted from the pattern that the RTOS fills a new stack with, so it can be too low when a task skipped bytes, and it is left out when there is no pattern.".into());
    }
    let mut sources = vec![Source { name: "the pasted text".into(), sha256: quarter_report::sha256(text.as_bytes()) }];
    sources.extend(p.map(|p| Source { name: p.name.clone(), sha256: p.sha256.clone() }));
    sources.extend(c.files.iter().map(|(name, sha256)| Source { name: name.clone(), sha256: sha256.clone() }));
    Report {
        title: p.map_or_else(|| "Hard fault analysis".to_string(), |p| format!("Hard fault analysis: {}", p.name)),
        company: company.into(),
        made_by: format!("Kernel {}", env!("CARGO_PKG_VERSION")),
        date: quarter_report::today(),
        summary: a.line.clone(),
        not_read,
        sentences: true,
        parts,
        how: way,
        settings: vec![("Processor".into(), a.processor.clone())],
        sources,
        last_word: "This report shows what the registers and the ELF contain. It does not give the root cause. That is for the engineer to find.".into(),
        unproven: crate::unproven(),
        ..Report::default()
    }
}

/// The same in short, for a ticket or a chat.
pub fn words(c: &Crash, a: &Answer, p: Option<&Program>) -> String {
    let mut s = format!("{}\n", a.line);
    let mut add = |t: String| s += &(t + "\n");
    if let Some(p) = p {
        add(format!("ELF {} ({}). {}", p.name, p.sha256, a.build_text));
    }
    a.signs.iter().chain(&a.warns).for_each(|w| add(format!("[warning] {w}")));
    a.bits.iter().for_each(|b| add(format!("{} {}: {}", b.of.name(), b.name, b.plain)));
    a.addresses.iter().for_each(|f| add(format!("{} {}: {}", f.name, f.value, f.text)));
    for s in a.pc.iter().chain(&a.lr) {
        add(format!("{} {}: {}", s.name, shown(s.value), s.means));
        chain(s).iter().enumerate().for_each(|(i, (f, l))| add(format!("    {}{f}  {l}", if i > 0 { "inlined into " } else { "" })));
        s.remarks.iter().for_each(|r| add(format!("    {r}")));
    }
    a.remarks.iter().for_each(|r| add(r.clone()));
    for (n, s) in a.calls.all.iter().enumerate() {
        add(format!("confirmed call stack: {} {}, pc {}", how(s), s.place.text(), shown(s.pc)));
        variables(a.vars.get(n).map_or(&[][..], Vec::as_slice)).into_iter().for_each(|v| add(format!("    {v}")));
    }
    a.shown.iter().for_each(|i| add(format!("variable {} = {}", i.name, i.value())));
    if p.is_some() {
        add(a.calls.end.clone());
    }
    if let Some(t) = &a.tasks {
        for x in &t.all {
            add(format!("task {}", task_line(x)));
            task_calls(x).into_iter().for_each(|l| add(format!("    {l}")));
        }
        add(t.end.clone());
    }
    for m in a.open() {
        add(format!("possible call, not confirmed: {} {} in {}", m.name, shown(m.value), in_place(m)));
    }
    a.missing.iter().chain(&c.notes).for_each(|m| add(format!("[not known] {m}")));
    a.not.iter().for_each(|m| add(format!("[not proven] {m}")));
    s
}
