//! `kernel-cli peripheral`: the registers of a chip's peripherals by name, from the maker's SVD file, with their values
//! read from a saved memory dump or from a GDB server (the remote protocol's memory read and nothing else).
//!
//! A register that is write-only, or whose reading changes the chip (`readAction`), is never read.

use std::collections::BTreeMap;

use roxmltree::{Document, Node};

use crate::field;
use crate::rsp::Server;

pub const USAGE: &str = "kernel-cli peripheral FILE.svd [PERIPHERAL[.REGISTER]] [--dump FILE | --server HOST:PORT]\n\n  --dump    lines of \"0x40010800: 0x44444444 0x...\" (32-bit words), as gdb's x/wx or a probe prints them\n  --server  a GDB server (OpenOCD, J-Link, pyOCD, ST-LINK); only memory is read\n\nExit 0 shown, 5 a value or part of the file was not read, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn child<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.children().find(|c| c.has_tag_name(name))
}
fn text<'a>(n: Node<'a, 'a>, name: &str) -> Option<&'a str> {
    child(n, name).and_then(|c| c.text()).map(str::trim)
}
fn number(s: &str) -> Option<u64> {
    let s = s.trim().trim_start_matches('+');
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok()
    } else if let Some(b) = s.strip_prefix('#').or_else(|| s.strip_prefix("0b")) {
        u64::from_str_radix(b, 2).ok()
    } else {
        s.parse().ok()
    }
}

#[derive(Clone, Copy)]
struct Props<'a> {
    size: u64,
    access: &'a str,
    read_action: bool,
}

impl<'a> Props<'a> {
    fn over(mut self, n: Node<'a, 'a>) -> Self {
        if let Some(s) = text(n, "size").and_then(number) {
            self.size = s;
        }
        if let Some(a) = text(n, "access") {
            self.access = a;
        }
        self.read_action |= child(n, "readAction").is_some();
        self
    }
}

struct Register<'a> {
    name: String,
    offset: u64,
    props: Props<'a>,
    /// The register and those it is derived from, the one furthest back first.
    line: Vec<Node<'a, 'a>>,
}

/// The element and those it is derived from, the one furthest back first.
fn chain<'a>(n: Node<'a, 'a>, beside: &[Node<'a, 'a>]) -> Result<Vec<Node<'a, 'a>>, String> {
    let (mut out, mut now) = (vec![n], n);
    while let Some(d) = now.attribute("derivedFrom") {
        now = beside.iter().copied().find(|c| c.tag_name() == now.tag_name() && text(*c, "name") == Some(d)).ok_or_else(|| format!("it is derived from {d}, which is not there"))?;
        if out.contains(&now) {
            return Err("its derivedFrom goes in a circle".into());
        }
        out.push(now);
    }
    out.reverse();
    Ok(out)
}

/// The registers and clusters of these lists, the inherited list first: a later one of the same name takes its place.
fn merged<'a>(lists: impl Iterator<Item = Node<'a, 'a>>) -> Vec<Node<'a, 'a>> {
    let mut out: Vec<Node<'a, 'a>> = vec![];
    for list in lists {
        let inherited = out.len();
        for r in list.children().filter(|c| c.has_tag_name("register") || c.has_tag_name("cluster")) {
            let name = text(r, "name");
            match out[..inherited].iter().position(|x| name.is_some() && text(*x, "name") == name) {
                Some(i) => out[i] = r,
                None => out.push(r),
            }
        }
    }
    out
}

/// The most that one `dim` may make.
const MOST_EACH: usize = 4096;
/// The most registers and clusters that are looked at. Four arrays of 4096 in one another are a small file and never end.
const MOST_SEEN: usize = 100_000;

/// The names and offsets of one element with `dim`.
fn elements<'a>(n: Node<'a, 'a>, name: &str) -> Option<Vec<(String, u64)>> {
    let Some(dim) = text(n, "dim") else { return Some(vec![(name.to_string(), 0)]) };
    let dim = number(dim).filter(|d| (1..=MOST_EACH as u64).contains(d))?;
    let step = text(n, "dimIncrement").and_then(number)?;
    let index: Vec<String> = match text(n, "dimIndex") {
        None => (0..dim).map(|i| i.to_string()).collect(),
        Some(t) if t.contains(',') => t.split(',').map(|s| s.trim().to_string()).collect(),
        Some(t) => {
            let (a, b) = t.split_once('-')?;
            match (a.parse::<u64>(), b.parse::<u64>()) {
                (Ok(a), Ok(b)) if b >= a => (a..=b).take(MOST_EACH + 1).map(|i| i.to_string()).collect(),
                _ => (a.bytes().next()?..=b.bytes().next()?).map(|c| (c as char).to_string()).collect(),
            }
        }
    };
    (index.len() as u64 == dim).then(|| index.iter().enumerate().map(|(i, x)| (name.replace("%s", x), i as u64 * step)).collect())
}

/// `left` is how many more are looked at.
#[allow(clippy::too_many_arguments)]
fn registers<'a>(items: &[Node<'a, 'a>], prefix: &str, base: u64, props: Props<'a>, out: &mut Vec<Register<'a>>, lost: &mut Vec<String>, depth: u8, left: &mut usize) {
    let one_less = |lost: &mut Vec<String>, name: &str, left: &mut usize| {
        if *left == 1 {
            lost.push(format!("{prefix}{name}: more registers than are read"));
        }
        *left = left.saturating_sub(1);
        *left == 0
    };
    for &r in items {
        let name = text(r, "name").unwrap_or("?");
        if one_less(lost, name, left) {
            return;
        }
        let line = match chain(r, items) {
            Ok(line) => line,
            Err(why) => {
                lost.push(format!("{prefix}{name}: {why}"));
                continue;
            }
        };
        let offset = text(r, "addressOffset").and_then(number);
        let (Some(offset), Some(list)) = (offset, elements(r, name)) else {
            lost.push(format!("{prefix}{name}: its offset or array could not be read"));
            continue;
        };
        let p = line.iter().fold(props, |p, n| p.over(*n));
        for (each, step) in list {
            if one_less(lost, &each, left) {
                return;
            }
            if r.has_tag_name("cluster") {
                if depth < 4 {
                    let inner = merged(line.iter().copied());
                    registers(&inner, &format!("{prefix}{each}."), base + offset + step, p, out, lost, depth + 1, left);
                } else {
                    lost.push(format!("{prefix}{each}: clusters inside each other too deeply"));
                }
            } else if out.len() < 20_000 {
                out.push(Register { name: format!("{prefix}{each}"), offset: base + offset + step, props: p, line: line.clone() });
            } else {
                lost.push(format!("{prefix}{each}: more registers than are read"));
            }
        }
    }
}

/// Where one element says that a field lies: its lowest bit, and its width when that is said in the same words. `Some(None)`
/// says that it names a place which cannot be read.
fn place<'a>(n: Node<'a, 'a>) -> Option<Option<(u64, Option<u64>)>> {
    let get = |k: &str| text(n, k).and_then(number);
    if child(n, "bitOffset").is_some() {
        return Some(get("bitOffset").map(|o| (o, get("bitWidth"))));
    }
    if child(n, "lsb").is_some() || child(n, "msb").is_some() {
        return Some(get("lsb").zip(get("msb")).filter(|(l, m)| m >= l).map(|(l, m)| (l, Some((m - l).saturating_add(1)))));
    }
    let range = text(n, "bitRange")?;
    Some(range.trim_matches(['[', ']']).split_once(':').and_then(|(m, l)| Some((number(l)?, number(m)?))).filter(|(l, m)| m >= l).map(|(l, m)| (l, Some((m - l).saturating_add(1)))))
}

/// The list of values that `derivedFrom` names, such as "MODE_A" or "CR.EN.EN_A". The one in the same register comes first.
/// Nothing when several registers have one of that name: a value would get the name of another register's.
fn values_of<'a>(named: &str, line: &[Node<'a, 'a>], whole: &[Node<'a, 'a>]) -> Option<Node<'a, 'a>> {
    let parts: Vec<&str> = named.split('.').collect();
    let last = *parts.last()?;
    let all: Vec<Node> = whole.iter().rev().flat_map(|w| w.descendants()).filter(|c| c.has_tag_name("enumeratedValues") && text(*c, "name") == Some(last)).collect();
    // The names before the last one are those of the elements around it, the nearest last.
    let around = |c: &Node<'a, 'a>| c.ancestors().skip(1).filter_map(|a| text(a, "name")).zip(parts.iter().rev().skip(1)).all(|(a, b)| a == *b);
    let by_path: Vec<Node> = all.iter().copied().filter(|c| around(c)).collect();
    let found = if by_path.is_empty() { all } else { by_path };
    let here = found.iter().copied().find(|c| c.ancestors().any(|a| line.contains(&a)));
    here.or_else(|| found.first().copied().filter(|_| found.len() == 1))
}

struct Field {
    name: String,
    low: u64,
    width: u64,
    values: Vec<(u64, String)>,
}

/// The fields of a register; whether reading one of them changes the chip; and whether every one of them is write-only.
fn fields<'a>(r: &Register<'a>, whole: &[Node<'a, 'a>], lost: &mut Vec<String>) -> (Vec<Field>, bool, bool) {
    // A readAction of an inherited field counts too: not reading is the safe side.
    let mut acts = r.line.iter().filter_map(|n| child(*n, "fields")).any(|l| l.descendants().any(|c| c.has_tag_name("readAction")));
    let (mut out, mut all, mut write_only) = (vec![], 0, 0);
    let Some(list) = r.line.iter().rev().find_map(|n| child(*n, "fields")) else { return (out, acts, false) };
    for f in list.children().filter(|c| c.has_tag_name("field")) {
        let name = text(f, "name").unwrap_or("?").to_string();
        // The field and those it is derived from, the nearest first.
        let (mut line, mut now) = (vec![f], f);
        while let Some(d) = now.attribute("derivedFrom") {
            let last = d.rsplit('.').next().unwrap_or(d);
            match list.children().find(|c| c.has_tag_name("field") && text(*c, "name") == Some(last)) {
                Some(x) if !line.contains(&x) => {
                    line.push(x);
                    now = x;
                }
                _ => {
                    lost.push(format!("{}.{name}: it is derived from {d}, which was not found, so the register is not read", r.name));
                    acts = true;
                    break;
                }
            }
        }
        let get = |k: &str| line.iter().find_map(|x| text(*x, k));
        acts |= line.iter().any(|x| child(*x, "readAction").is_some());
        all += 1;
        write_only += usize::from(get("access").unwrap_or(r.props.access).starts_with("write"));
        // The nearest element that names a place counts, in whichever of the three ways it does: a field of its own at [5:4]
        // does not lie where the one that it is derived from has its bitOffset.
        let bits = line.iter().find_map(|x| place(*x)).flatten().map(|(low, width)| {
            let inherited = || line.iter().find_map(|x| text(*x, "bitWidth").and_then(number).or_else(|| place(*x).flatten().and_then(|p| p.1)));
            (low, width.or_else(inherited).unwrap_or(1))
        });
        // A field with `dim` is one field for each of its indexes.
        // More than 64 of them have no room in a register. Each gets the names of all values, so they are not made first.
        let each = elements(f, &name).filter(|e| e.len() <= 64);
        let top = each.as_ref().and_then(|e| e.iter().map(|x| x.1).max()).unwrap_or(0);
        let Some((low, width)) = bits.filter(|(l, w)| *w >= 1 && l.saturating_add(*w).saturating_add(top) <= 64) else {
            lost.push(format!("{}.{name}: its bits could not be read", r.name));
            continue;
        };
        let mut set = line.iter().flat_map(|x| x.children()).find(|c| c.has_tag_name("enumeratedValues") && text(*c, "usage") != Some("write"));
        if let Some(named) = set.and_then(|s| s.attribute("derivedFrom")) {
            set = values_of(named, &r.line, whole);
            if set.is_none() {
                lost.push(format!("{}.{name}: the names of its values are those of {named}, which is not there or stands in several registers", r.name));
            }
        }
        let values = set.into_iter().flat_map(|s| s.children().filter(|c| c.has_tag_name("enumeratedValue"))).filter_map(|v| Some((text(v, "value").and_then(number)?, text(v, "name")?.to_string()))).collect();
        let values: Vec<(u64, String)> = values;
        let Some(each) = each else {
            lost.push(format!("{}.{name}: its array could not be read", r.name));
            continue;
        };
        for (name, step) in each {
            out.push(Field { name, low: low + step, width, values: values.clone() });
        }
    }
    out.sort_by_key(|f| f.low);
    (out, acts, all > 0 && write_only == all)
}

/// Bytes of memory by address, from a saved dump.
fn dump(path: &str) -> Result<BTreeMap<u64, u8>, String> {
    let body = field::read_text(path)?;
    if !body.ends_with('\n') {
        return Err(format!("{path}: the last line has no end: the dump may be cut"));
    }
    let mut out = BTreeMap::new();
    for (i, line) in body.lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.starts_with('#')) {
        let bad = || format!("{path}: line {}: not \"0xADDRESS: 0xWORD ...\"", i + 1);
        let (head, rest) = line.split_once(':').ok_or_else(bad)?;
        let at = head.split_whitespace().next().filter(|a| a.starts_with("0x")).and_then(number).ok_or_else(bad)?;
        for (k, w) in rest.split_whitespace().enumerate() {
            let v = w.strip_prefix("0x").filter(|h| h.len() == 8).and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or_else(bad)?;
            for (j, b) in v.to_le_bytes().into_iter().enumerate() {
                out.insert(at + 4 * k as u64 + j as u64, b);
            }
        }
    }
    Ok(out)
}

/// Where the values come from.
enum Source<'a> {
    /// A saved dump, or the address of a GDB server, as the command line names them.
    Named(Option<&'a str>, Option<&'a str>),
    /// The connection of a debugger that holds the chip.
    Chip(&'a mut Server),
}

/// The peripherals of an SVD file by name, in the order of the file.
pub fn names(path: &std::path::Path) -> Result<Vec<String>, String> {
    let path = path.to_str().ok_or("the path of the SVD file has signs that are no text")?;
    let (list, _) = report(path, None, Source::Named(None, None))?;
    Ok(list.lines().filter_map(|l| l.split_once("  ").map(|x| x.1.to_string())).collect())
}

/// The registers of one peripheral with their values, read from a chip that stands.
pub(crate) fn read(path: &std::path::Path, peripheral: &str, server: &mut Server) -> Result<String, String> {
    let path = path.to_str().ok_or("the path of the SVD file has signs that are no text")?;
    report(path, Some(peripheral), Source::Chip(server)).map(|x| x.0)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["dump", "server"], &[], USAGE)?;
    let (path, wanted) = match o.pos.as_slice() {
        [f] => (f, None),
        [f, w] => (f, Some(w.as_str())),
        _ => return Err(USAGE.into()),
    };
    report(path, wanted, Source::Named(o.one("dump")?, o.one("server")?))
}

fn report(path: &str, wanted: Option<&str>, from: Source) -> Result<(String, i32), String> {
    let body = field::read_text(path)?;
    let doc = Document::parse(&body).map_err(|e| format!("{path}: not a whole SVD file: {e}"))?;
    let device = doc.root_element();
    if !device.has_tag_name("device") {
        return Err(format!("{path}: not an SVD file (no <device>)"));
    }
    if child(device, "cpu").and_then(|c| text(c, "endian")) == Some("big") {
        return Err("a big-endian chip is not read".into());
    }
    let all: Vec<Node> = child(device, "peripherals").map(|p| p.children().filter(|c| c.has_tag_name("peripheral")).collect()).unwrap_or_default();
    if all.is_empty() {
        return Err(format!("{path} has no peripheral"));
    }
    let base = |p: Node| text(p, "baseAddress").and_then(number);
    let Some(wanted) = wanted else {
        let mut t = String::new();
        for p in &all {
            t += &format!("0x{:08x}  {}\n", base(*p).unwrap_or(0), text(*p, "name").unwrap_or("?"));
        }
        return Ok((t, 0));
    };
    let (name, register) = wanted.split_once('.').map_or((wanted, None), |(a, b)| (a, Some(b)));
    let p = *all.iter().find(|p| text(**p, "name") == Some(name)).ok_or_else(|| format!("the file has no peripheral {name}"))?;
    let at = base(p).ok_or_else(|| format!("{name} has no base address"))?;
    let family = chain(p, &all).map_err(|why| format!("{name}: {why}"))?;
    let props = family.iter().fold(Props { size: 32, access: "read-write", read_action: false }.over(device), |pr, x| pr.over(*x));
    let (mut list, mut lost) = (vec![], vec![]);
    let items = merged(family.iter().filter_map(|x| child(*x, "registers")));
    registers(&items, "", at, props, &mut list, &mut lost, 0, &mut { MOST_SEEN });
    if let Some(r) = register {
        list.retain(|x| x.name == r);
        if list.is_empty() {
            return Err(format!("{name} has no register {r}"));
        }
    }
    list.sort_by_key(|r| r.offset);
    let mut own;
    let (memory, mut server): (Option<BTreeMap<u64, u8>>, Option<&mut Server>) = match from {
        Source::Chip(s) => (None, Some(s)),
        Source::Named(saved, at) => {
            let memory = saved.map(dump).transpose()?;
            own = at.map(Server::connect).transpose()?;
            (memory, own.as_mut())
        }
    };
    if memory.is_some() && server.is_some() {
        return Err("give --dump or --server, not both".into());
    }
    let reading = memory.is_some() || server.is_some();
    let mut t = format!("{name} at 0x{at:08x}, {} register(s)\n", list.len());
    let mut missing = 0;
    for r in &list {
        let (fields, acts, write_only) = fields(r, &family, &mut lost);
        let bytes = r.props.size.div_ceil(8);
        let held = if r.props.access.starts_with("write") || write_only {
            Some("write-only: not read")
        } else if r.props.read_action || acts {
            Some("reading it changes the chip: not read")
        } else {
            None
        };
        let value = match (held, &memory, &mut server) {
            _ if !matches!(bytes, 1 | 2 | 4 | 8) => None,
            (Some(_), _, _) => None,
            (None, Some(m), _) => (0..bytes).map(|i| m.get(&(r.offset + i)).copied()).collect::<Option<Vec<u8>>>(),
            (None, None, Some(s)) => s.read(r.offset, bytes)?,
            _ => None,
        }
        .map(|b| b.iter().rev().fold(0u64, |v, b| v << 8 | u64::from(*b)));
        t += &format!("0x{:08x}  {}", r.offset, r.name);
        match (value, held) {
            (Some(v), _) => t += &format!(" = 0x{v:0w$x}\n", w = bytes as usize * 2),
            (None, Some(why)) if reading => t += &format!("  ({why})\n"),
            (None, _) if reading => {
                missing += 1;
                t += "  (no value)\n";
            }
            _ => t.push('\n'),
        }
        for f in fields {
            let bits = if f.width == 1 { format!("[{}]", f.low) } else { format!("[{}:{}]", f.low + f.width - 1, f.low) };
            t += &format!("    {bits:<8} {}", f.name);
            if let Some(v) = value {
                let x = v >> f.low & (u64::MAX >> (64 - f.width));
                t += &format!(" = {x}");
                if let Some((_, n)) = f.values.iter().find(|e| e.0 == x) {
                    t += &format!(" ({n})");
                }
            }
            t.push('\n');
        }
    }
    if list.is_empty() {
        lost.push(format!("{name}: no register of it was read"));
    }
    if missing > 0 {
        t += &format!("Not checked: {missing} register(s) have no value in what was read\n");
    }
    for l in lost.iter().take(10) {
        t += &format!("Not checked: {l}\n");
    }
    Ok((t, if missing > 0 || !lost.is_empty() { 5 } else { 0 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_peripherals_are_named_for_the_window() {
        let f = std::env::temp_dir().join(format!("kernel-svd-names-{}.svd", std::process::id()));
        std::fs::write(&f, "<device><peripherals><peripheral><name>GPIOA</name><baseAddress>0x40020000</baseAddress></peripheral><peripheral><name>USART1</name><baseAddress>0x40011000</baseAddress></peripheral></peripherals></device>\n").unwrap();
        assert_eq!(names(&f), Ok(vec!["GPIOA".to_string(), "USART1".to_string()]));
        std::fs::remove_file(f).unwrap();
    }

    #[test]
    fn a_small_file_does_not_fill_the_memory_or_run_without_an_end() {
        let x = "<register><name>R%s</name><dim>2</dim><dimIncrement>4</dimIncrement><dimIndex>0-18446744073709551615</dimIndex></register>";
        let d = Document::parse(x).unwrap();
        assert_eq!(elements(d.root_element(), "R%s"), None);
        let good = x.replace("18446744073709551615", "1");
        let d = Document::parse(&good).unwrap();
        assert_eq!(elements(d.root_element(), "R%s"), Some(vec![("R0".to_string(), 0), ("R1".to_string(), 4)]));
        // 4096 x 4096 x 4096 x 4096 clusters with nothing in them.
        let one = |inner: &str| format!("<cluster><name>C%s</name><addressOffset>0</addressOffset><dim>4096</dim><dimIncrement>0</dimIncrement>{inner}</cluster>");
        let deep = format!("<registers>{}</registers>", one(&one(&one(&one("")))));
        let d = Document::parse(&deep).unwrap();
        let items = merged(std::iter::once(d.root_element()));
        let (mut out, mut lost) = (vec![], vec![]);
        registers(&items, "", 0, Props { size: 32, access: "read-write", read_action: false }, &mut out, &mut lost, 0, &mut 10_000);
        assert!(out.is_empty() && lost.len() == 1 && lost[0].contains("more registers"), "{lost:?}");
    }
}
