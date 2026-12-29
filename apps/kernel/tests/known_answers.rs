//! Answers of Kernel held against a second way to the same number, and against the same data written another way.
//!
//! - Heap: a small allocator in the test takes and gives back blocks. Every 8 bytes of its heap are one place in a list, and
//!   the high water and the largest free piece are counted from that list after each event.
//! - Stack: every chain of calls of a made program is written out and added up, one by one. Kernel keeps the deepest chain
//!   of each function instead. For the main stack every set of interrupts that can be on top of each other is tried.
//! - Size: what GNU ld itself printed for the same link (`--print-memory-usage`, gnu-i386-v1.usage).
//! - Crash: the bits of CFSR by their place in Arm DDI 0403E, B3.2.15.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kernel::crash::bits::Arch;
use kernel::crash::look;
use kernel::crash::read::{read, Reg};
use kernel::stack_budget::{self, Graph};
use kernel::{budget, crash_cli, heap, size};
use serde_json::Value;

/// A folder of the test's own.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Place {
        let d = std::env::temp_dir().join(format!("kernel-known-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Place(d)
    }

    fn put(&self, name: &str, text: &str) -> String {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        p.display().to_string()
    }

    fn at(&self, name: &str) -> String {
        self.0.join(name).display().to_string()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

fn windows(text: &str) -> String {
    text.replace('\n', "\r\n")
}

/// Numbers that look like chance and are the same on every computer (a linear congruential generator).
struct Chance(u64);

impl Chance {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }
}

// ---- heap ----------------------------------------------------------------------------------------------------------

const HEAP_BASE: u64 = 0x2000_1000;
/// The heap in places of 8 bytes: 4096 bytes.
const PLACES: usize = 512;

/// A trace, and what the list of places says of it.
struct Made {
    csv: String,
    allocs: usize,
    frees: usize,
    /// The most bytes that were asked for and not given back, the blocks at that moment, and its event.
    peak: (u64, usize, usize),
    /// The smallest that the largest free piece was, and the first event after which it was so small.
    least: (u64, usize),
    /// All free bytes at the end, and the largest free piece.
    end: (u64, u64),
}

/// An allocator that takes the first hole that is large enough. It puts 8 bytes of its own before each block, and rounds the
/// block up to 8 bytes.
fn made_heap(seed: u64) -> Made {
    let mut chance = Chance(seed);
    let mut taken = vec![false; PLACES];
    // Where a block begins, how many places it has, and the bytes that were asked for.
    let mut live: Vec<(usize, usize, u64)> = vec![];
    let mut m = Made { csv: "op,address,size\n".into(), allocs: 0, frees: 0, peak: (0, 0, 0), least: (8 * PLACES as u64, 0), end: (0, 0) };
    for _ in 0..400 {
        if live.is_empty() || chance.below(100) < 55 {
            let asked = 1 + chance.below(160);
            let n = 1 + (asked as usize + 7) / 8;
            let Some(at) = (0..=PLACES - n).find(|at| taken[*at..*at + n].iter().all(|t| !t)) else { continue };
            taken[at..at + n].fill(true);
            live.push((at, n, asked));
            m.allocs += 1;
            m.csv += &format!("alloc,0x{:x},{asked}\n", HEAP_BASE + 8 * at as u64 + 8);
        } else {
            let (at, n, _) = live.remove(chance.below(live.len() as u64) as usize);
            taken[at..at + n].fill(false);
            m.frees += 1;
            m.csv += &format!("free,0x{:x},\n", HEAP_BASE + 8 * at as u64 + 8);
        }
        let event = m.allocs + m.frees;
        let now: u64 = live.iter().map(|b| b.2).sum();
        if now > m.peak.0 {
            m.peak = (now, live.len(), event);
        }
        let (mut run, mut largest) = (0u64, 0u64);
        for t in &taken {
            run = if *t { 0 } else { run + 8 };
            largest = largest.max(run);
        }
        if largest < m.least.0 {
            m.least = (largest, event);
        }
        m.end = (8 * taken.iter().filter(|t| !**t).count() as u64, largest);
    }
    m
}

#[test]
fn heap_high_water_and_tightest_moment_match_a_count_of_every_place() {
    let p = Place::new("heap-count");
    for seed in [1, 2, 3] {
        let m = made_heap(seed);
        let file = p.put("trace.csv", &m.csv);
        let run = |peak: u64, free: u64| {
            let (peak, free) = (peak.to_string(), free.to_string());
            heap::cli(&args(&[&file, "--heap", "0x20001000:4KiB", "--align", "8", "--overhead", "8", "--max-peak", &peak, "--min-largest-free", &free]))
        };
        let (out, err, code) = run(m.peak.0, m.least.0);
        assert_eq!(code, 0, "seed {seed}: exactly at both limits: {out}{err}");
        for want in [
            format!("trace.csv: {} allocations, {} frees\n", m.allocs, m.frees),
            format!("high water: {} bytes in {} blocks, at event {}\n", m.peak.0, m.peak.1, m.peak.2),
            format!("at the end: {} bytes free, largest piece {},", m.end.0, m.end.1),
            format!("tightest moment: largest free piece {} bytes, after event {}\n", m.least.0, m.least.1),
        ] {
            assert!(out.contains(&want), "seed {seed}: {want} is not in\n{out}");
        }
        assert_eq!(run(m.peak.0 - 1, m.least.0).2, 3, "seed {seed}: one byte over the high water");
        assert_eq!(run(m.peak.0, m.least.0 + 1).2, 3, "seed {seed}: one byte short of the largest free piece");
    }
}

/// 1 KiB, 64 B and 100 B are taken, the 64 B are given back and 24 B are put in their place.
const SMALL: &str = "op,address,size\nalloc,0x20001000,1024\nalloc,0x20001400,64\nalloc,0x20001440,100\nfree,0x20001400,\nalloc,0x20001400,24\n";

/// The answer without the name of the file.
fn heap_says(p: &Place, text: &str, region: &str) -> (String, i32) {
    let (out, err, code) = heap::cli(&args(&[&p.put("t.txt", text), "--heap", region, "--max-peak", "1188", "--min-largest-free", "2KiB"]));
    (out.split_once(": ").map_or(err, |o| o.1.to_string()), code)
}

#[test]
fn a_heap_trace_written_another_way_gives_the_same_answer() {
    let p = Place::new("heap-ways");
    let plain = heap_says(&p, SMALL, "0x20001000:4KiB");
    // 1024 + 64 + 100 = 1188 bytes are live after event 3.
    assert!(plain.1 == 0 && plain.0.contains("high water: 1188 bytes in 3 blocks, at event 3\n"), "{plain:?}");
    // 0x20001000 is 536875008.
    let tens = SMALL.replace("0x20001000", "536875008").replace("0x20001400", "536876032").replace("0x20001440", "536876096");
    let mtrace = "= Start\n@ ./fw:[0x8000100] + 0x20001000 0x400\n@ ./fw:[0x8000100] + 0x20001400 0x40\n@ ./fw:[0x8000100] + 0x20001440 0x64\n@ ./fw:[0x8000200] - 0x20001400\n@ ./fw:[0x8000100] + 0x20001400 0x18\n= End\n";
    for (what, text, region) in [
        ("Windows line ends", windows(SMALL), "0x20001000:4KiB"),
        ("decimal addresses", tens, "536875008:4096"),
        ("sizes in KiB and hexadecimal", SMALL.replace(",1024\n", ",1KiB\n").replace(",100\n", ",0x64\n"), "0x20001000:0x1000"),
        ("mtrace", mtrace.to_string(), "0x20001000:4KiB"),
        ("mtrace with Windows line ends", windows(mtrace), "0x20001000:4KiB"),
    ] {
        assert_eq!(heap_says(&p, &text, region), plain, "{what}");
    }
}

#[test]
fn a_heap_trace_with_a_part_missing_never_passes() {
    let p = Place::new("heap-broken");
    assert_eq!(heap_says(&p, SMALL, "0x20001000:4KiB").1, 0);
    for (what, text) in [
        ("a size is missing", SMALL.replace(",100\n", ",\n")),
        ("a size with a decimal comma", SMALL.replace(",100\n", ",100,0\n")),
        ("a negative size", SMALL.replace(",100\n", ",-100\n")),
        ("an unknown unit", SMALL.replace(",100\n", ",100 words\n")),
        ("the columns have other names", SMALL.replace("op,address,size", "op,size,address")),
        ("there is no heading", SMALL.replace("op,address,size\n", "")),
        ("the line of the free is lost", SMALL.replace("free,0x20001400,\n", "")),
        ("the line of an allocation is lost", SMALL.replace("alloc,0x20001400,64\n", "")),
        ("the last line is cut", SMALL.trim_end().to_string()),
        ("a block beyond the heap", format!("{SMALL}alloc,0x20002000,8\n")),
        ("no event at all", "op,address,size\n".to_string()),
    ] {
        let (out, code) = heap_says(&p, &text, "0x20001000:4KiB");
        assert_ne!(code, 0, "{what}: {out}");
    }
}

/// Excel writes "CSV UTF-8" with a byte order mark in front. The tables of the other commands (field::table) are read with it.
#[test]
fn a_heap_trace_saved_by_excel_is_read() {
    let p = Place::new("heap-mark");
    let plain = heap_says(&p, SMALL, "0x20001000:4KiB");
    assert_eq!(heap_says(&p, &format!("\u{feff}{}", windows(SMALL)), "0x20001000:4KiB"), plain);
}

// ---- stack ---------------------------------------------------------------------------------------------------------

fn node(name: &str, bytes: u64) -> String {
    format!("node: {{ title: \"{name}\" label: \"{name}\\nu.c:1:1\\n{bytes} bytes (static)\" }}\n")
}

fn edge(from: &str, to: &str) -> String {
    format!("edge: {{ sourcename: \"{from}\" targetname: \"{to}\" }}\n")
}

/// A made program: function i has a frame of its own, and calls only functions with a larger number, so nothing calls itself.
/// Nobody calls the last function.
struct Web {
    frames: Vec<u64>,
    calls: Vec<(usize, usize)>,
}

const FUNCTIONS: usize = 12;

impl Web {
    fn new(seed: u64) -> Web {
        let mut chance = Chance(seed);
        let mut w = Web { frames: (0..FUNCTIONS).map(|_| 8 * (1 + chance.below(20))).collect(), calls: vec![] };
        for from in 0..FUNCTIONS - 1 {
            for to in from + 1..FUNCTIONS - 1 {
                if chance.below(100) < 40 {
                    w.calls.push((from, to));
                }
            }
        }
        w
    }

    /// Every chain of calls that begins with `chain`.
    fn chains(&self, chain: Vec<usize>, all: &mut Vec<Vec<usize>>) {
        for (_, to) in self.calls.iter().filter(|c| Some(&c.0) == chain.last()) {
            let mut longer = chain.clone();
            longer.push(*to);
            self.chains(longer, all);
        }
        all.push(chain);
    }

    fn sum(&self, chain: &[usize]) -> u64 {
        chain.iter().map(|f| self.frames[*f]).sum()
    }

    fn nodes(&self) -> Vec<String> {
        self.frames.iter().enumerate().map(|(i, n)| node(&format!("f{i}"), *n)).collect()
    }

    fn edges(&self) -> Vec<String> {
        self.calls.iter().map(|(a, b)| edge(&format!("f{a}"), &format!("f{b}"))).collect()
    }
}

/// The one row of a budget, held against a call graph.
fn stack_row(rules: &str, graph: &str) -> stack_budget::Row {
    let mut g = Graph::default();
    g.add(graph);
    let mut rows = stack_budget::check(&stack_budget::parse(rules).unwrap(), Some(&g));
    assert_eq!(rows.len(), 1, "{rules}");
    rows.remove(0)
}

#[test]
fn the_deepest_chain_is_the_largest_sum_of_all_chains() {
    for seed in 1..=10 {
        let w = Web::new(seed);
        let mut all = vec![];
        w.chains(vec![0], &mut all);
        let deepest = all.iter().map(|c| w.sum(c)).max().unwrap();
        let graph = w.nodes().concat() + &w.edges().concat();
        let task = |limit: u64, graph: &str| stack_row(&format!("task a entry f0 limit {limit} B"), graph);

        let r = task(deepest, &graph);
        assert_eq!((r.word(), r.verdict.value), ("PASS", Some(deepest as f64)), "seed {seed}: exactly at the limit");
        // The chain that is named is one of the program, and has that sum.
        let named: Vec<usize> = r.chain.split(" > ").map(|f| f[1..].parse().unwrap()).collect();
        assert!(all.contains(&named) && w.sum(&named) == deepest, "seed {seed}: {}", r.chain);
        assert_eq!(task(deepest - 1, &graph).word(), "FAIL", "seed {seed}: one byte over");

        // Without the figure of a function that is reached nothing passes, however small it was. One that is not reached
        // does not matter.
        let reached: BTreeSet<usize> = all.iter().flatten().copied().collect();
        assert!(!reached.contains(&(FUNCTIONS - 1)));
        for f in 0..FUNCTIONS {
            let mut nodes = w.nodes();
            nodes[f] = format!("node: {{ title: \"f{f}\" label: \"f{f}\\nu.c:1:1\" }}\n");
            let want = if reached.contains(&f) { "Not checked" } else { "PASS" };
            assert_eq!(task(deepest, &(nodes.concat() + &w.edges().concat())).word(), want, "seed {seed}: f{f} has no figure");
        }
    }
}

/// The rows and the exit code of `kernel-cli stack --json`.
fn stack_says(p: &Place, ci: &str, rules: &str) -> (Value, i32) {
    let (out, err, code) = stack_budget::cli(&args(&["--ci", &p.at(ci), "--budget", &p.put("stack-budget.txt", rules), "--json"]));
    let all: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    (all["rows"].clone(), code)
}

#[test]
fn a_call_graph_and_a_budget_written_another_way_give_the_same_rows() {
    let p = Place::new("stack-ways");
    let w = Web::new(6);
    let (nodes, edges) = (w.nodes(), w.edges());
    let file = |parts: &[String]| format!("graph: {{ title: \"u.c\"\n{}}}\n", parts.concat());
    let back = |parts: &[String]| parts.iter().rev().cloned().collect::<Vec<_>>();
    p.put("one/u.ci", &file(&[&nodes[..], &edges[..]].concat()));
    p.put("windows/u.ci", &windows(&file(&[&nodes[..], &edges[..]].concat())));
    // The calls stand before the functions, and both from the last to the first.
    p.put("back/u.ci", &file(&[back(&edges), back(&nodes)].concat()));
    // Two files of the compiler, one of them in a folder below.
    p.put("two/a.ci", &file(&[&nodes[..5], &edges[3..]].concat()));
    p.put("two/lib/b.ci", &file(&[&nodes[5..], &edges[..3]].concat()));

    let mut all = vec![];
    w.chains(vec![0], &mut all);
    let deepest = all.iter().map(|c| w.sum(c)).max().unwrap();
    let rules = format!("task a entry f0 limit {deepest} B\ntask b entry f0 limit 2 KiB plus 1 kB\ntask c entry f11 limit 4 B\n");
    // 4 B is less than any frame here, so task c fails.
    let plain = stack_says(&p, "one", &rules);
    assert_eq!((plain.1, plain.0.as_array().unwrap().len()), (3, 3));
    for ci in ["windows", "back", "two"] {
        assert_eq!(stack_says(&p, ci, &rules), plain, "{ci}");
    }
    assert_eq!(stack_says(&p, "one", &windows(&rules)), plain, "a budget with Windows line ends");
    assert_eq!(stack_says(&p, "one", &rules.replace("2 KiB", "2048 B").replace("1 kB", "1000B")), plain, "a budget in bytes");
}

/// Interrupts nest only when the later one is more urgent, so two of one priority are never on the stack together (Arm DDI
/// 0403E.b, B1.5.4). Each entry saves 0x20 bytes, or 0x68 with the FP extension (B1.5.6), and 4 more to align (B1.5.7).
#[test]
fn the_main_stack_holds_the_worst_set_of_interrupts_that_can_nest() {
    for seed in 1..=10 {
        let mut chance = Chance(seed);
        // The bytes of each handler and its priority. Each handler also calls `leaf`, which has 24 bytes.
        let handlers: Vec<(u64, u64)> = (0..5).map(|_| (8 * (1 + chance.below(30)), chance.below(4))).collect();
        let mut graph = node("main", 40) + &node("setup", 72) + &node("leaf", 24) + &edge("main", "setup") + &edge("main", "leaf");
        let mut isrs = String::new();
        for (i, (bytes, priority)) in handlers.iter().enumerate() {
            graph += &(node(&format!("h{i}"), *bytes) + &edge(&format!("h{i}"), "leaf"));
            isrs += &format!("isr i{i} entry h{i} priority {priority}\n");
        }
        for (word, frame) in [("nofpu", 32u64), ("fpu", 104)] {
            let (mut most, mut levels) = (0u64, 0u64);
            for set in 0..1u32 << handlers.len() {
                let on: Vec<&(u64, u64)> = handlers.iter().enumerate().filter(|(i, _)| set >> i & 1 == 1).map(|h| h.1).collect();
                if on.iter().map(|h| h.1).collect::<BTreeSet<_>>().len() == on.len() {
                    most = most.max(on.iter().map(|h| h.0 + 24 + frame).sum::<u64>());
                    levels = levels.max(on.len() as u64);
                }
            }
            // main and setup are below all of them: 40 + 72 bytes.
            let need = 112 + most;
            let row = |limit: u64, word: &str| stack_row(&format!("{isrs}msp limit {limit} B base main {word}"), &graph);
            let r = row(need + 4 * levels, word);
            assert_eq!((r.word(), r.verdict.value), ("PASS", Some(need as f64)), "seed {seed}, {word}: {}", r.note);
            assert_eq!(row(need + 4 * levels - 1, word).word(), "Not checked", "seed {seed}, {word}: no room to align every frame");
            assert_eq!(row(need - 1, word).word(), "FAIL", "seed {seed}, {word}: one byte over");
            if word == "nofpu" {
                assert_eq!(row(need + 4 * levels, "").word(), "Not checked", "seed {seed}: nobody says whether the FPU is used");
            }
        }
    }
}

/// Notepad can put a byte order mark in front of a text. size-budget.txt is read with it.
#[test]
fn a_stack_budget_saved_by_notepad_is_read() {
    let rules = "task a entry f0 limit 64 B\r\n";
    let graph = node("f0", 64);
    assert_eq!(stack_row(rules, &graph).word(), "PASS");
    assert_eq!(stack_budget::parse(&format!("\u{feff}{rules}")), stack_budget::parse(rules));
}

// ---- size ----------------------------------------------------------------------------------------------------------

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

fn map_text() -> String {
    std::fs::read_to_string(data("gnu-i386-v1.map")).unwrap()
}

/// "RAM:   1344 B   8 KB   16.41%": the bytes used and the size of a memory, as ld printed them. Its KB is 1024 bytes.
fn ld_says(memory: &str) -> (u64, u64) {
    let text = std::fs::read_to_string(data("gnu-i386-v1.usage")).unwrap();
    let line = text.lines().find_map(|l| l.trim().strip_prefix(memory)?.strip_prefix(':').map(str::to_string)).unwrap();
    let w: Vec<&str> = line.split_whitespace().collect();
    assert_eq!((w[1], w[3]), ("B", "KB"), "{line}");
    (w[0].parse().unwrap(), w[2].parse::<u64>().unwrap() * 1024)
}

/// The exit code for one line of a budget.
fn held(now: &size::Size, line: &str) -> i32 {
    budget::report(&budget::check(&budget::parse(line).unwrap(), now, None)).exit_code()
}

#[test]
fn a_size_limit_just_inside_and_just_outside_in_every_unit() {
    assert_eq!((ld_says("FLASH"), ld_says("RAM")), ((507, 65536), (1344, 8192)));
    let now = size::read_files(&data("gnu-i386-v1.elf"), Some(&data("gnu-i386-v1.map")), None, "").unwrap();
    // 1344 / 1024 = 1.3125, 1344 / 8192 = 16.40625 %, and 8192 - 1344 = 6848 bytes are free: 6.6875 KiB or 83.59375 %.
    // Each number just outside is less than 2 bytes, or 0.01 points, away from the one that holds.
    for (inside, outside) in [
        ("FLASH used <= 507 B", "FLASH used <= 506 B"),
        ("FLASH used <= 0.507 kB", "FLASH used <= 0.506 kB"),
        ("RAM used <= 1344 B", "RAM used <= 1343 B"),
        ("RAM used <= 1.3125 KiB", "RAM used <= 1.312 KiB"),
        ("RAM used <= 1.344 kB", "RAM used <= 1.343 kB"),
        ("RAM used <= 0.001344 MB", "RAM used <= 0.001343 MB"),
        ("RAM used <= 16.40625 %", "RAM used <= 16.406 %"),
        ("RAM free >= 6848 B", "RAM free >= 6849 B"),
        ("RAM free >= 6.6875 KiB", "RAM free >= 6.688 KiB"),
        ("RAM free >= 83.59375 %", "RAM free >= 83.594 %"),
    ] {
        assert_eq!((held(&now, inside), held(&now, outside)), (0, 3), "{inside} and {outside}");
    }
}

#[test]
fn a_map_written_another_way_gives_the_same_rows_and_a_lost_memory_never_passes() {
    let p = Place::new("size-ways");
    let elf = data("gnu-i386-v1.elf").display().to_string();
    let says = |map: &str, rules: &str| {
        let (out, err, code) = budget::cli(&args(&[&elf, "--map", &p.put("fw.map", map), "--budget", &p.put("size-budget.txt", rules), "--json"]));
        let all: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
        (all["rows"].clone(), code)
    };
    let rules = "FLASH used <= 507 B\nRAM used <= 17 %\nRAM free >= 6848 B\n.bss <= 256 B\n";
    let map = map_text();
    let plain = says(&map, rules);
    assert_eq!((plain.1, plain.0.as_array().unwrap().len()), (0, 4));
    assert_eq!(says(&windows(&map), rules), plain, "a map with Windows line ends");
    assert_eq!(says(&map, &windows(rules)), plain, "a budget with Windows line ends");

    let mut lines: Vec<&str> = map.lines().collect();
    let at = |name: &str| lines.iter().position(|l| l.starts_with(name)).unwrap();
    let (flash, ram) = (at("FLASH "), at("RAM "));
    lines.swap(flash, ram);
    assert_eq!(says(&(lines.join("\n") + "\n"), rules), plain, "the memories in another order");
    // Now RAM stands where FLASH was.
    lines.remove(flash);
    let (rows, code) = says(&(lines.join("\n") + "\n"), rules);
    assert_eq!(code, 5, "the map does not name RAM: {rows}");
    // The same build on a chip with half the RAM: 1344 of 4096 bytes are 32.8 %.
    let half = map.replacen("0x20000000         0x00002000", "0x20000000         0x00001000", 1);
    assert_ne!(half, map);
    assert_eq!(says(&half, rules).1, 3);
}

/// ld counts 507 bytes of FLASH and 1344 bytes of RAM in this build, up to the end of the last section and with the gaps
/// between the sections. The sections alone have 8 + 397 + 51 + 32 + 8 = 496 and 32 + 8 + 256 + 1024 = 1320 bytes. Without a
/// map, a limit under what ld counts must not pass either, and that number itself does.
#[test]
fn without_a_map_no_limit_passes_that_the_linker_says_is_crossed() {
    let now = size::read_files(&data("gnu-i386-v1.elf"), None, None, "").unwrap();
    for (memory, sum) in [("FLASH", 496), ("RAM", 1320)] {
        let used = ld_says(memory).0;
        let wrong: Vec<u64> = (used - 30..used).filter(|n| held(&now, &format!("{memory} used <= {n} B")) == 0).collect();
        assert!(wrong.is_empty(), "ld says {used} B of {memory} are used, and these limits passed: {wrong:?}");
        assert_eq!(held(&now, &format!("{memory} used <= {used} B")), 0, "{memory}: exactly at the limit");
        assert_eq!(held(&now, &format!("{memory} used <= {sum} B")), 5, "{memory}: only the gaps are over the limit");
        assert_eq!(held(&now, &format!("{memory} used <= {} B", sum - 1)), 3, "{memory}: the sections alone are over the limit");
    }
}

const RAM: (u32, u32) = (8, 3); // NOBITS, to be written
const CODE: (u32, u32) = (1, 6); // PROGBITS, to be run

/// A 32-bit Arm ELF with these sections and nothing else, each an address and a size. It has no segments.
fn made(p: &Place, (kind, flags): (u32, u32), sections: &[(u32, u32)]) -> size::Size {
    // A program has bytes in flash: what has only RAM gets a little code, which no count of RAM sees.
    let mut all: Vec<(u32, u32, u32, u32)> = sections.iter().map(|&(at, size)| (kind, flags, at, size)).collect();
    if kind == RAM.0 {
        all.push((CODE.0, CODE.1, 0x0800_0000, 16));
    }
    let zeros = sections.iter().map(|s| s.1).max().unwrap();
    let mut out = b"\x7fELF\x01\x01\x01".to_vec();
    out.resize(16, 0);
    let half = |out: &mut Vec<u8>, all: &[u16]| all.iter().for_each(|n| out.extend(n.to_le_bytes()));
    let word = |out: &mut Vec<u8>, all: &[u32]| all.iter().for_each(|n| out.extend(n.to_le_bytes()));
    half(&mut out, &[2, 40]);
    word(&mut out, &[1, 0, 0, 60 + zeros, 0]);
    // The names are the last section.
    half(&mut out, &[52, 32, 0, 40, all.len() as u16 + 2, all.len() as u16 + 1]);
    out.extend(b"\0.part\0\0");
    out.resize(60 + zeros as usize, 0);
    word(&mut out, &[0; 10]);
    for (kind, flags, at, size) in &all {
        word(&mut out, &[1, *kind, *flags, *at, 60, *size, 0, 0, 4, 0]);
    }
    word(&mut out, &[1, 3, 0, 0, 52, 8, 0, 0, 1, 0]);
    let file = p.0.join("made.elf");
    std::fs::write(&file, out).unwrap();
    size::read_files(&file, None, None, "").unwrap()
}

/// The room between two memories is no gap that the linker counts. A gap in one memory is, also over an address such as
/// 0x20000000, which lies in the middle of the RAM of a Kinetis.
#[test]
fn without_a_map_the_room_between_two_memories_is_not_used() {
    let p = Place::new("size-two-memories");
    // An STM32F407: .data, .bss, and 8 KiB in the CCM RAM. 4096 + 16384 + 8192 = 28672.
    let ccm = made(&p, RAM, &[(0x2000_0000, 4096), (0x2000_1000, 16384), (0x1000_0000, 8192)]);
    assert_eq!((held(&ccm, "RAM used <= 128 KiB"), held(&ccm, "RAM used <= 28672 B"), held(&ccm, "RAM used <= 28671 B")), (0, 0, 3));
    // The flash of the chip and one outside of it.
    let outside = made(&p, CODE, &[(0x0800_0000, 3000), (0x9000_0000, 5000)]);
    assert_eq!((held(&outside, "FLASH used <= 8000 B"), held(&outside, "FLASH used <= 7999 B")), (0, 3));
    // 100 B apart, and 100 + (0x1000 + 100) = 4296 B with the gap in the SRAM. The sections alone have 300 B.
    let gap = made(&p, RAM, &[(0x1000_0000, 100), (0x2000_0000, 100), (0x2000_1000, 100)]);
    assert_eq!((held(&gap, "RAM used <= 4296 B"), held(&gap, "RAM used <= 4295 B"), held(&gap, "RAM used <= 299 B")), (0, 5, 3));
    let over = made(&p, RAM, &[(0x1fff_f000, 100), (0x2000_0000, 100)]);
    assert_eq!((held(&over, "RAM used <= 4196 B"), held(&over, "RAM used <= 4195 B")), (0, 5));
    // One byte under 128 MiB is a gap, and 128 MiB is the room between two memories.
    let near = made(&p, RAM, &[(0x2000_0000, 100), (0x2800_0063, 100)]);
    let far = made(&p, RAM, &[(0x2000_0000, 100), (0x2800_0064, 100)]);
    assert_eq!((held(&near, "RAM used <= 1 MiB"), held(&far, "RAM used <= 1 MiB")), (5, 0));
}

/// The two windows of the flash of an ESP32: 0xCD0000 + 6000 = 13440880 B from the first to the last, and 8000 B in them.
#[test]
fn a_pass_without_a_map_gives_the_bytes_with_the_gaps_and_without_them() {
    let p = Place::new("size-two-numbers");
    let now = made(&p, CODE, &[(0x3f40_0020, 2000), (0x400d_0020, 6000)]);
    let rows = budget::check(&budget::parse("FLASH used <= 16 MiB").unwrap(), &now, None);
    assert_eq!((rows[0].word(), rows[0].verdict.value), ("PASS", Some(13440880.)));
    assert_eq!(rows[0].verdict.found, "12.82 MiB (13440880 B) with the gaps between the sections, 7.81 KiB (8000 B) without them");
}

/// The product of two numbers with a point is rounded: 0.000507 x 1000000 is a little under 507. A limit that is exactly
/// reached still holds, as it does in bytes.
#[test]
fn a_limit_that_is_exactly_reached_holds_in_mb_and_in_percent() {
    let p = Place::new("size-exact");
    let (used, _) = ld_says("RAM");
    let mut wrong = vec![];
    let now = size::read_files(&data("gnu-i386-v1.elf"), Some(&data("gnu-i386-v1.map")), None, "").unwrap();
    if held(&now, "FLASH used <= 0.000507 MB") != 0 {
        wrong.push("507 B, at most 0.000507 MB".to_string());
    }
    for (length, percent) in [(4800u64, 28u64), (19200, 7)] {
        assert_eq!(used * 100, percent * length, "a share without a remainder");
        let map = map_text().replacen("0x20000000         0x00002000", &format!("0x20000000         0x{length:08x}"), 1);
        let now = size::read_files(&data("gnu-i386-v1.elf"), Some(Path::new(&p.put("fw.map", &map))), None, "").unwrap();
        assert_eq!(held(&now, &format!("RAM used <= {}.99 %", percent - 1)), 3, "just outside");
        if held(&now, &format!("RAM used <= {percent} %")) != 0 {
            wrong.push(format!("{used} of {length} B, at most {percent} %"));
        }
    }
    assert!(wrong.is_empty(), "exactly at the limit, and it did not pass: {wrong:?}");
}

// ---- crash ---------------------------------------------------------------------------------------------------------

#[test]
fn a_crash_text_written_another_way_is_read_the_same_and_a_lost_line_never_passes() {
    let p = Place::new("crash-ways");
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("crash-sample");
    let elf = sample.join("thermometer.elf").display().to_string();
    let text = std::fs::read_to_string(sample.join("crash.txt")).unwrap();
    let says = |text: &str| {
        let (out, _, code) = crash_cli::cli(&args(&[&p.put("crash.txt", text), "--elf", &elf, "--json"]));
        let all: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
        let part = |k: &str| all[k].clone();
        (["rows", "fault", "addresses", "pc", "lr", "call_stack", "registers"].map(part), code)
    };
    let plain = says(&text);
    assert_eq!(plain.1, 0, "{:?}", plain.0);
    assert_eq!(says(&windows(&text)), plain, "Windows line ends");

    // The lines under each of the two headings from the last to the first.
    let (top, rest) = text.split_once("Stacked registers\n").unwrap();
    let (registers, stack) = rest.split_once("Stack\n").unwrap();
    let back = |part: &str| part.lines().rev().map(|l| format!("{l}\n")).collect::<String>();
    let other = format!("{top}Stacked registers\n{}Stack\n{}", back(registers), back(stack));
    assert_ne!(other, text);
    assert_eq!(says(&other), plain, "the lines in another order");

    // The first two lines of the stack, and those with the saved pc and with the return address of the caller.
    for lost in ["CFSR", "build id", "r12 =", "pc   =", "20004fd0:", "20004fd8:", "20004fe8:", "20004ff8:"] {
        let less: String = text.lines().filter(|l| !l.contains(lost)).map(|l| format!("{l}\n")).collect();
        assert_ne!(less, text, "{lost}");
        assert_ne!(says(&less).1, 0, "without the line with {lost}");
    }
    // The saved pc in the memory is not the pc in the text, and the build ID differs in its last digit.
    assert_ne!(says(&text.replace("20004fe8: 08000050", "20004fe8: 08000052")).1, 0);
    let id = text.lines().find(|l| l.starts_with("build id")).unwrap();
    assert_eq!(says(&text.replace(id, &format!("{}d", &id[..id.len() - 1]))).1, 3);
}

/// The bits of the three parts of CFSR, by their number in the part (DDI 0403E, B3.2.15). MMFSR is the lowest byte, BFSR the
/// one above it, and UFSR the upper half.
const FAULT_BITS: [(&str, u32, &str); 19] = [
    ("MMFSR", 0, "IACCVIOL"), ("MMFSR", 1, "DACCVIOL"), ("MMFSR", 3, "MUNSTKERR"), ("MMFSR", 4, "MSTKERR"), ("MMFSR", 5, "MLSPERR"), ("MMFSR", 7, "MMARVALID"),
    ("BFSR", 0, "IBUSERR"), ("BFSR", 1, "PRECISERR"), ("BFSR", 2, "IMPRECISERR"), ("BFSR", 3, "UNSTKERR"), ("BFSR", 4, "STKERR"), ("BFSR", 5, "LSPERR"), ("BFSR", 7, "BFARVALID"),
    ("UFSR", 0, "UNDEFINSTR"), ("UFSR", 1, "INVSTATE"), ("UFSR", 2, "INVPC"), ("UFSR", 3, "NOCP"), ("UFSR", 8, "UNALIGNED"), ("UFSR", 9, "DIVBYZERO"),
];

#[test]
fn the_three_parts_of_cfsr_say_the_same_as_the_whole_register() {
    let bits = |text: &str| look(&read(text), None, Some(Arch::V7), &[]).bits.iter().map(|b| b.name).collect::<BTreeSet<&str>>();
    for (i, a) in FAULT_BITS.iter().enumerate() {
        for b in &FAULT_BITS[i..] {
            let part = |name: &str| [a, b].iter().filter(|x| x.0 == name).fold(0u32, |v, x| v | 1 << x.1);
            let (mm, bus, usage) = (part("MMFSR"), part("BFSR"), part("UFSR"));
            let whole = usage * 65536 + bus * 256 + mm;
            let parts = format!("UFSR = {usage:#06x}\nBFSR = {bus:#04x}\nMMFSR = {mm:#04x}\n");
            let want = BTreeSet::from([a.2, b.2]);
            assert_eq!(read(&parts).get(Reg::Cfsr), Some(whole), "{parts}");
            assert_eq!(bits(&parts), want, "{parts}");
            assert_eq!(bits(&format!("CFSR = {whole:#010x}\n")), want, "{parts}");
        }
    }
}
