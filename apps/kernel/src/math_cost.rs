//! `kernel-cli math-cost ELF`: what the floating point and wide integer math of a built ARM image costs: the calls of
//! each function into the software routines, and its FPU instructions, read from `arm-none-eabi-objdump`. It counts
//! places in the code, not cycles or how often they run.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

use addr2line::gimli::{self, EndianSlice, LittleEndian};
use object::{Object, ObjectKind, ObjectSection, ObjectSymbol, SymbolKind};

use crate::field;

pub const USAGE: &str = "kernel-cli math-cost ELF [--only FUNCTION ...] [--no-double] [--no-soft-float]\n\n  --only           look at these functions only (an interrupt handler, a control loop)\n  --no-double      fail on any 64-bit floating point\n  --no-soft-float  fail on any floating point done by a software routine\n\nExit 0 pass, 3 one failed, 5 not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Default)]
struct Cost {
    soft_double: BTreeMap<String, u32>,
    soft_float: BTreeMap<String, u32>,
    divide: BTreeMap<String, u32>,
    fpu_single: u32,
    fpu_double: u32,
    pointer_calls: u32,
    /// The functions it calls or jumps to, and the calls whose target has no name.
    calls: BTreeSet<String>,
    unseen: BTreeSet<String>,
}

const MATHS: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh", "exp", "exp2", "expm1", "log", "log2", "log10", "log1p", "pow", "sqrt", "cbrt", "hypot",
    "fabs", "floor", "ceil", "round", "trunc", "rint", "nearbyint", "lround", "llround", "lrint", "fmod", "remainder", "modf", "frexp", "ldexp", "fmin", "fmax", "fma", "copysign",
];

/// Which kind of routine a name is: 'd' 64-bit float, 'f' 32-bit float, 'i' wide or software divide.
fn kind(name: &str) -> Option<char> {
    let n = name.strip_prefix("__ieee754_").unwrap_or(name);
    if let Some(a) = n.strip_prefix("__aeabi_") {
        return if a.ends_with("div") || a.ends_with("divmod") {
            Some(if a.starts_with('d') { 'd' } else if a.starts_with('f') { 'f' } else { 'i' })
        } else if a.starts_with('d') || a.ends_with("2d") || a.starts_with("cd") {
            Some('d')
        } else if a.starts_with('f') || a.ends_with("2f") || a.starts_with("cf") {
            Some('f')
        } else {
            None
        };
    }
    if n.starts_with("__") && (n.contains("df3") || n.contains("df2") || n.contains("dfsf") || n.contains("sfdf") || n.contains("dfsi") || n.contains("sidf") || n.contains("didf") || n.contains("dfdi")) {
        return Some('d');
    }
    if n.starts_with("__") && (n.contains("sf3") || n.contains("sf2") || n.contains("sfsi") || n.contains("sisf")) {
        return Some('f');
    }
    if n.starts_with("__") && (n.contains("divdi") || n.contains("moddi")) {
        return Some('i');
    }
    if MATHS.contains(&n) {
        return Some('d');
    }
    n.strip_suffix('f').filter(|s| MATHS.contains(s)).map(|_| 'f')
}

/// Whether a source file is of a C or maths library, by the names of its folders.
fn library(path: &str) -> bool {
    path.split(['/', '\\']).any(|p| p == "libm" || p == "libc" || ["newlib", "picolibc", "musl"].iter().any(|l| p.starts_with(l)))
}

/// Functions with a maths name that the debug information places in a source of the program's own, such as a logger called
/// `log`: they are no routine of the maths library. Without debug information the name is all there is.
fn own_names(file: &object::File) -> BTreeSet<String> {
    let mut sections: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for s in file.sections() {
        if let (Ok(name), Ok(data)) = (s.name(), s.uncompressed_data()) {
            if let Some(n) = name.strip_prefix(".debug_") {
                sections.insert(n.to_string(), data.into_owned());
            }
        }
    }
    let load = |id: gimli::SectionId| Ok::<_, gimli::Error>(EndianSlice::new(sections.get(id.name().trim_start_matches(".debug_")).map_or(&[][..], Vec::as_slice), LittleEndian));
    let Some(ctx) = gimli::Dwarf::load(load).ok().and_then(|d| addr2line::Context::from_dwarf(d).ok()) else { return BTreeSet::new() };
    let found: BTreeSet<String> = file
        .symbols()
        .filter(|s| s.kind() == SymbolKind::Text && s.is_definition())
        .filter_map(|s| {
            let name = s.name().ok().filter(|n| !n.starts_with("__") && kind(n).is_some())?;
            let source = ctx.find_location(s.address() & !1).ok().flatten()?.file?;
            (!library(source)).then(|| name.to_string())
        })
        .collect();
    found
}

/// A call or jump through `mov pc`, `ldr pc` or `add pc`; `mov pc, lr` and a pop of pc from the stack are returns.
fn loads_pc(op: &str, args: &str) -> bool {
    args.starts_with("pc,") && ((op.starts_with("mov") && args != "pc, lr") || (op.starts_with("ldr") && !args.starts_with("pc, [sp], ")) || op.starts_with("add"))
}

/// `own` are the program's functions that only look like maths by their names.
fn parse(listing: &str, own: &BTreeSet<String>) -> BTreeMap<String, Cost> {
    let routine = |n: &str| if own.contains(n) { None } else { kind(n) };
    let mut out: BTreeMap<String, Cost> = BTreeMap::new();
    let mut now = String::new();
    for line in listing.lines() {
        if let Some(name) = line.strip_suffix(">:").and_then(|l| l.split_once(" <")).map(|x| x.1) {
            now = name.to_string();
            // The routines themselves and the maths library are not the program's code.
            if routine(&now).is_none() {
                out.entry(now.clone()).or_default();
            }
            continue;
        }
        let Some(cost) = out.get_mut(&now) else { continue };
        let mut words = line.split('\t').skip(1);
        let (Some(op), args) = (words.next().map(str::trim), words.next().unwrap_or("").trim()) else { continue };
        if op.starts_with('v') && op.contains(".f64") {
            cost.fpu_double += 1;
        } else if op.starts_with('v') && op.contains(".f32") {
            cost.fpu_single += 1;
        } else if (op.starts_with("blx") && !args.contains('<')) || (op.starts_with("bx") && args != "lr") || loads_pc(op, args) {
            cost.pointer_calls += 1;
        } else if op.starts_with('b') {
            let call = matches!(op, "bl" | "bl.w" | "blx");
            let Some(target) = args.split_once('<').and_then(|x| x.1.strip_suffix('>')) else {
                if call {
                    cost.unseen.insert(args.to_string());
                }
                continue;
            };
            // A veneer stands for the routine it jumps to.
            let target = target.strip_prefix("__").and_then(|t| t.strip_suffix("_veneer")).unwrap_or(target);
            let place = match routine(target) {
                Some('d') => &mut cost.soft_double,
                Some('f') => &mut cost.soft_float,
                Some(_) => &mut cost.divide,
                None => {
                    let (to, inside) = target.split_once('+').map_or((target, false), |x| (x.0, true));
                    if to != now {
                        if call && inside {
                            cost.unseen.insert(target.to_string());
                        } else {
                            cost.calls.insert(to.to_string());
                        }
                    }
                    continue;
                }
            };
            *place.entry(target.to_string()).or_default() += 1;
        }
    }
    out
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["only"], &["no-double", "no-soft-float"], USAGE)?;
    let elf = &o.files(1, USAGE)?[0];
    let elf = crate::place::real(elf).map_err(|e| format!("{elf}: {e}"))?;
    let bytes = std::fs::read(&elf).map_err(|e| format!("{}: {e}", elf.display()))?;
    let file = match object::File::parse(&*bytes) {
        Ok(f) => f,
        Err(e) => return Ok((format!("Not checked: this is not an ELF file ({e}).\n"), 5)),
    };
    // Without linked calls and function names, no call into a routine can be seen: that is not a pass.
    if file.kind() == ObjectKind::Relocatable {
        return Ok(("Not checked: this is an object file, not a linked image: its calls do not have their targets yet.\n".into(), 5));
    }
    if !file.symbols().any(|s| s.kind() == SymbolKind::Text && s.is_definition() && s.name().is_ok_and(|n| !n.is_empty() && !n.starts_with('$'))) {
        return Ok(("Not checked: the image has no function symbols (stripped?).\n".into(), 5));
    }
    let got = Command::new("arm-none-eabi-objdump").args(["-d", "--no-show-raw-insn"]).arg(&elf).output().map_err(|e| format!("arm-none-eabi-objdump cannot be started: {e}"))?;
    if !got.status.success() {
        return Ok((format!("Not checked: {}\n", String::from_utf8_lossy(&got.stderr).trim()), 5));
    }
    let listing = String::from_utf8_lossy(&got.stdout);
    if !listing.contains("-littlearm") {
        return Ok(("Not checked: this is not a little-endian ARM image.\n".into(), 5));
    }
    let all = parse(&listing, &own_names(&file));
    let only = o.many("only");
    let mut t = String::new();
    let (mut doubles, mut soft, mut pointers) = (vec![], vec![], 0);
    let mut unknown = false;
    for name in &only {
        if !all.contains_key(*name) {
            unknown = true;
            t += &format!("Not checked: there is no function {name} in the image (inlined or removed?)\n");
        }
    }
    // What is looked at: the functions asked for (or all of the program's) and everything they call.
    let mut next: Vec<&str> = if only.is_empty() { all.keys().map(String::as_str).filter(|n| !n.starts_with("__")).collect() } else { only.clone() };
    let (mut seen, mut unseen) = (BTreeSet::new(), BTreeSet::new());
    while let Some(n) = next.pop() {
        let Some((name, c)) = all.get_key_value(n) else {
            if !only.contains(&n) {
                unseen.insert(n);
            }
            continue;
        };
        if seen.insert(name.as_str()) {
            next.extend(c.calls.iter().map(String::as_str));
            unseen.extend(c.unseen.iter().map(String::as_str));
        }
    }
    for (name, c) in all.iter().filter(|(n, _)| seen.contains(&n.as_str())) {
        pointers += c.pointer_calls;
        let list = |m: &BTreeMap<String, u32>| m.iter().map(|(k, n)| format!("{k} x{n}")).collect::<Vec<_>>().join(", ");
        let mut parts = vec![];
        if !c.soft_double.is_empty() {
            parts.push(format!("software double: {}", list(&c.soft_double)));
        }
        if !c.soft_float.is_empty() {
            parts.push(format!("software float: {}", list(&c.soft_float)));
        }
        if !c.divide.is_empty() {
            parts.push(format!("software divide: {}", list(&c.divide)));
        }
        if c.fpu_double + c.fpu_single > 0 {
            parts.push(format!("FPU instructions: {} single, {} double", c.fpu_single, c.fpu_double));
        }
        if !parts.is_empty() {
            t += &format!("{name}\n  {}\n", parts.join("\n  "));
        }
        if !c.soft_double.is_empty() || c.fpu_double > 0 {
            doubles.push(name.as_str());
        }
        if !c.soft_double.is_empty() || !c.soft_float.is_empty() {
            soft.push(name.as_str());
        }
    }
    let mut code = if unknown { 5 } else { 0 };
    for (flag, found, what) in [("no-double", &doubles, "64-bit floating point"), ("no-soft-float", &soft, "floating point in software")] {
        if o.flag(flag) && !found.is_empty() {
            t += &format!("FAIL: {what} in {}\n", found.join(", "));
            code = 3;
        } else if o.flag(flag) && (pointers > 0 || !unseen.is_empty()) && code == 0 {
            t += &format!("Not checked: {pointers} call(s) or jump(s) through a pointer and {} to code with no name are not followed\n", unseen.len());
            code = 5;
        }
    }
    t += &format!("{} function(s) looked at. Places in the code are counted, not cycles; a function's callees are listed under their own names.\n", seen.len());
    Ok((t, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jumps_through_a_register_and_the_newer_math_names_are_seen() {
        let none = BTreeSet::new();
        let all = parse("00000000 <isr>:\n   0:\tbl\t10 <round>\n   4:\tbl\t14 <log2f>\n   8:\tbl\t18 <helper>\n   c:\tbx\tr3\n00000018 <helper>:\n  18:\tbx\tlr\n", &none);
        let c = &all["isr"];
        assert_eq!((c.soft_double.get("round"), c.soft_float.get("log2f"), c.pointer_calls), (Some(&1), Some(&1), 1));
        assert!(c.calls.contains("helper") && c.unseen.is_empty());
        assert_eq!(all["helper"].pointer_calls, 0, "bx lr is a return");
        let all = parse("00000000 <f>:\n   0:\tmov\tpc, r3\n   2:\tldr.w\tpc, [r2]\n   6:\tmov\tpc, lr\n   8:\tldr.w\tpc, [sp], #4\n", &none);
        assert_eq!(all["f"].pointer_calls, 2);
    }

    #[test]
    fn a_programs_own_log_is_not_the_maths_log() {
        let listing = "00000000 <main>:\n   0:\tbl\t10 <log>\n00000010 <log>:\n  10:\tbl\t20 <uart_write>\n  14:\tbx\tlr\n";
        let all = parse(listing, &BTreeSet::from(["log".to_string()]));
        assert!(all["main"].soft_double.is_empty() && all["main"].calls.contains("log"));
        assert!(all["log"].calls.contains("uart_write"), "the function itself is read");
        assert_eq!(parse(listing, &BTreeSet::new())["main"].soft_double.get("log"), Some(&1));
        assert!(library("/b/src/newlib-cygwin/newlib/libm/math/s_sin.c") && !library("/home/me/libmodbus/src/log.c"));
    }
}
