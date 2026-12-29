//! `kernel-cli heap TRACE`: the heap high-water mark, what was never freed, and how broken up the free space is, from a trace
//! of allocations. The trace is glibc's `mtrace` file, or a CSV `op,address,size` that a wrapper around the firmware's
//! allocator writes (`alloc,0x20000010,64`, `free,0x20000010,`, `fail,,128`).

use std::collections::BTreeMap;

use crate::field;

pub const USAGE: &str = "kernel-cli heap TRACE [--heap BASE:SIZE] [--align 8] [--overhead 0] [--max-peak BYTES] [--min-largest-free BYTES]\n\n  --heap      where the heap stands, as 0x20001000:32KiB; needed for fragmentation\n  --overhead  bytes the allocator adds before each block (read it from your allocator)\n\nExit 0 pass, 3 a limit failed, an allocation failed or a block was freed twice, 5 not checked (cut or odd trace), 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Clone, Copy)]
enum Event {
    Alloc(u64, u64),
    Free(u64),
    Fail(u64),
}

pub(crate) fn bytes(s: &str) -> Result<u64, String> {
    let bad = || format!("\"{s}\" is not a size (4096, 0x1000, 4KiB)");
    let t = s.trim();
    let (n, k) = [("KiB", 1024), ("MiB", 1 << 20)].iter().find_map(|(u, k)| t.strip_suffix(u).map(|n| (n.trim(), *k))).unwrap_or((t, 1u64));
    let v = match n.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16).map_err(|_| bad())?,
        None => n.parse().map_err(|_| bad())?,
    };
    v.checked_mul(k).filter(|v| *v < 1 << 40).ok_or_else(bad)
}

/// The events in order, and whether this is mtrace's own format.
fn parse(text: &str, odd: &mut Vec<String>) -> Result<(Vec<Event>, bool), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mtrace = text.starts_with("= Start");
    let mut out = vec![];
    if !text.ends_with('\n') {
        odd.push("the last line has no end: the trace may be cut".into());
    }
    let mut lines = text.lines().enumerate().peekable();
    if mtrace {
        let mut ended = false;
        for (i, l) in lines {
            if l == "= End" {
                ended = true;
                continue;
            }
            if l.starts_with("= ") || l.is_empty() {
                continue;
            }
            let words: Vec<&str> = l.split_whitespace().collect();
            let at = if words.first() == Some(&"@") { 2 } else { 0 };
            let hex = |k: usize| -> Result<u64, String> {
                let w = words.get(at + k).ok_or_else(|| format!("line {}: cut", i + 1))?;
                if *w == "(nil)" || *w == "0" { return Ok(0) }
                w.strip_prefix("0x").and_then(|h| u64::from_str_radix(h, 16).ok()).ok_or_else(|| format!("line {}: \"{w}\" is not a number", i + 1))
            };
            match words.get(at).copied() {
                Some("+" | ">") => {
                    let (a, n) = (hex(1)?, hex(2)?);
                    out.push(if a == 0 { Event::Fail(n) } else { Event::Alloc(a, n) });
                }
                Some("-" | "<") => out.push(Event::Free(hex(1)?)),
                Some("!") => out.push(Event::Fail(hex(2)?)),
                _ => return Err(format!("line {}: not a line of an mtrace file", i + 1)),
            }
        }
        if !ended {
            odd.push("there is no \"= End\": the program did not end its trace (muntrace), or the file is cut".into());
        }
    } else {
        let head = lines.next().map_or("", |x| x.1);
        if head.trim() != "op,address,size" {
            return Err("the first line must be op,address,size (or the file is an mtrace file)".into());
        }
        for (i, l) in lines.filter(|(_, l)| !l.trim().is_empty()) {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            let [op, a, n] = f.as_slice() else { return Err(format!("line {}: three fields are needed", i + 1)) };
            let at = |s: &str| bytes(s).map_err(|e| format!("line {}: {e}", i + 1));
            out.push(match *op {
                "alloc" if at(a)? == 0 => Event::Fail(at(n)?),
                "alloc" => Event::Alloc(at(a)?, at(n)?),
                "free" => Event::Free(at(a)?),
                "fail" => Event::Fail(at(n)?),
                _ => return Err(format!("line {}: op is alloc, free or fail", i + 1)),
            });
        }
    }
    Ok((out, mtrace))
}

/// (total free, largest free piece) of the region with these blocks in it, or None when a block is not inside it.
fn free_space(live: &BTreeMap<u64, u64>, base: u64, size: u64, align: u64, overhead: u64) -> Option<(u64, u64)> {
    let (mut at, mut total, mut largest) = (base, 0, 0);
    for (&a, &n) in live {
        let start = a.checked_sub(overhead)?;
        let end = a + n.max(1).div_ceil(align) * align;
        if start < base || end > base + size {
            return None;
        }
        let gap = start.saturating_sub(at);
        total += gap;
        largest = largest.max(gap);
        at = at.max(end);
    }
    let gap = base + size - at;
    Some((total + gap, largest.max(gap)))
}

/// The smallest that the largest free piece was after any event, with the event's number; None when a block was ever
/// outside the region. The gaps are kept as they change, so a long trace is quick.
fn tightest(events: &[Event], base: u64, size: u64, align: u64, overhead: u64) -> Option<(u64, usize)> {
    let end_of = base + size;
    let mut live: BTreeMap<u64, u64> = BTreeMap::new();
    let mut gaps: BTreeMap<u64, usize> = BTreeMap::from([(size, 1)]);
    let mut least = (size, 0);
    let take = |gaps: &mut BTreeMap<u64, usize>, g: u64| {
        if let Some(n) = gaps.get_mut(&g) {
            *n -= 1;
            if *n == 0 {
                gaps.remove(&g);
            }
        }
    };
    for (i, e) in events.iter().enumerate() {
        let around = |live: &BTreeMap<u64, u64>, at: u64| (live.range(..at).next_back().map_or(base, |x| *x.1), live.range(at + 1..).next().map_or(end_of, |x| *x.0));
        match *e {
            Event::Alloc(a, n) => {
                let start = a.checked_sub(overhead)?;
                let end = a.checked_add(n.max(1).div_ceil(align).checked_mul(align)?)?;
                if start < base || end > end_of {
                    return None;
                }
                if live.contains_key(&start) {
                    continue;
                }
                let (before, after) = around(&live, start);
                take(&mut gaps, after.saturating_sub(before));
                *gaps.entry(start.saturating_sub(before)).or_default() += 1;
                *gaps.entry(after.saturating_sub(end)).or_default() += 1;
                live.insert(start, end);
            }
            Event::Free(a) => {
                let start = a.wrapping_sub(overhead);
                let Some(end) = live.remove(&start) else { continue };
                let (before, after) = around(&live, start);
                take(&mut gaps, start.saturating_sub(before));
                take(&mut gaps, after.saturating_sub(end));
                *gaps.entry(after.saturating_sub(before)).or_default() += 1;
            }
            Event::Fail(_) => {}
        }
        let largest = gaps.keys().next_back().copied().unwrap_or(0);
        if largest < least.0 {
            least = (largest, i + 1);
        }
    }
    Some(least)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["heap", "align", "overhead", "max-peak", "min-largest-free"], &[], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let region = o.one("heap")?.map(|v| {
        let (a, n) = v.split_once(':').ok_or("--heap is BASE:SIZE")?;
        Ok::<_, String>((bytes(a)?, bytes(n)?))
    }).transpose()?;
    let align = o.one("align")?.map_or(Ok(8), bytes)?;
    if align == 0 || align > 4096 {
        return Err("--align is 1 to 4096".into());
    }
    let overhead = o.one("overhead")?.map_or(Ok(0), bytes)?;
    let max_peak = o.one("max-peak")?.map(bytes).transpose()?;
    let min_free = o.one("min-largest-free")?.map(bytes).transpose()?;
    let text = field::read_text(path)?;
    let (mut odd, mut faults) = (vec![], vec![]);
    let (events, mtrace) = parse(&text, &mut odd)?;
    let mut live: BTreeMap<u64, u64> = BTreeMap::new();
    let (mut now, mut peak, mut peak_at, mut peak_blocks, mut allocs, mut frees) = (0u64, 0u64, 0usize, 0usize, 0u64, 0u64);
    for (i, e) in events.iter().enumerate() {
        match *e {
            Event::Alloc(a, n) => {
                allocs += 1;
                let overlaps = live.range(..=a).next_back().is_some_and(|(&b, &m)| b + m.max(1) > a) || live.range(a..).next().is_some_and(|(&b, _)| a + n.max(1) > b);
                if overlaps {
                    odd.push(format!("event {}: the block at 0x{a:x} lies on a live block: a free is missing from the trace", i + 1));
                    continue;
                }
                live.insert(a, n);
                now += n;
                if now > peak {
                    (peak, peak_at, peak_blocks) = (now, i, live.len());
                }
            }
            Event::Free(a) => match live.remove(&a) {
                Some(n) => {
                    frees += 1;
                    now -= n;
                }
                None if a == 0 => {}
                None if mtrace => odd.push(format!("event {}: 0x{a:x} is freed and was not seen allocated (from before the trace began, or freed twice)", i + 1)),
                None => faults.push(format!("event {}: 0x{a:x} is freed and is not allocated (freed twice, or a wild pointer)", i + 1)),
            },
            Event::Fail(n) => faults.push(format!("event {}: an allocation of {n} bytes failed with {now} bytes live", i + 1)),
        }
    }
    if allocs == 0 {
        odd.push("the trace holds no allocation".into());
    }
    let mut t = format!("{}: {allocs} allocations, {frees} frees\n  high water: {peak} bytes in {peak_blocks} blocks, at event {}\n  still allocated at the end: {now} bytes in {} blocks\n", field::name_of(path), peak_at + 1, live.len());
    for (a, n) in live.iter().take(10) {
        t += &format!("    0x{a:x}: {n} bytes\n");
    }
    if let Some((base, size)) = region {
        let mut then: BTreeMap<u64, u64> = BTreeMap::new();
        for e in events.iter().take(peak_at + 1) {
            match *e {
                Event::Alloc(a, n) => {
                    then.insert(a, n);
                }
                Event::Free(a) => {
                    then.remove(&a);
                }
                Event::Fail(_) => {}
            }
        }
        for (when, blocks) in [("at the high water", &then), ("at the end", &live)] {
            match free_space(blocks, base, size, align, overhead) {
                Some((total, largest)) => {
                    let broken = if total == 0 { 0.0 } else { (1.0 - largest as f64 / total as f64) * 100.0 };
                    t += &format!("  {when}: {total} bytes free, largest piece {largest}, fragmentation {broken:.1} %\n");
                }
                None => odd.push(format!("{when}: a block is not inside the heap you gave, so no free space is worked out")),
            }
        }
        match tightest(&events, base, size, align, overhead) {
            Some((largest, at)) => {
                t += &format!("  tightest moment: largest free piece {largest} bytes, after event {at}\n");
                if let Some(m) = min_free.filter(|m| largest < *m) {
                    faults.push(format!("after event {at} the largest free piece is {largest} bytes, under {m}"));
                }
            }
            None => odd.push("at some moment a block was not inside the heap you gave".into()),
        }
        t += "  (worked out from the addresses; the allocator's own tables count only as far as --overhead says)\n";
    } else if min_free.is_some() {
        odd.push("--min-largest-free needs --heap".into());
    }
    if let Some(m) = max_peak.filter(|m| peak > *m) {
        faults.push(format!("the high water {peak} is over the limit {m}"));
    }
    for f in faults.iter().take(20) {
        t += &format!("FAIL: {f}\n");
    }
    for f in odd.iter().take(20) {
        t += &format!("Not checked: {f}\n");
    }
    Ok((t, if !faults.is_empty() { 3 } else if !odd.is_empty() { 5 } else { 0 }))
}
