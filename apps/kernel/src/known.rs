//! What the other apps know of a name in the code. A pin, a chip or a setting has one name in the firmware and another
//! life on the board, in the air or in a table. Here both are brought together, from the files of the project alone.

use std::collections::BTreeMap;
use std::path::Path;

use quarter_shell::theme::AppId;

use crate::files::Files;
use crate::machine::{Place, family, written_settings};

/// Files above this size are left to their own app.
const MOST: u64 = 40 << 20;
const SOURCES: usize = 40;

/// One thing that is known, and the file to look it up in.
#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub app: AppId,
    pub text: String,
    pub path: String,
    pub line: Option<usize>,
}

/// A pad of a part on a net.
#[derive(Debug, Clone, PartialEq)]
struct Pad {
    part: String,
    pad: String,
    pin: String,
}

#[derive(Debug, Clone, Default)]
pub struct Known {
    /// By the name in small letters, with every sign as "_".
    facts: BTreeMap<String, Vec<Fact>>,
    /// By the family of the chip, such as "icm42688".
    chips: BTreeMap<String, Vec<Fact>>,
    nets: BTreeMap<String, (String, Vec<Pad>)>,
    /// A net of a sheet inside another, "sensors/IMU_CS", by its own name "imu_cs", when only one net has that name.
    /// `None` when two sheets each have one: then the name alone does not say which.
    short: BTreeMap<String, Option<String>>,
    pub board: Option<String>,
    /// Boards and schematics that could not be read: too large, damaged, or not text. What they hold is not known here.
    pub unread: Vec<String>,
}

fn plain(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect::<String>().trim_matches('_').to_string()
}

/// A setting as it is, with all its digits: 0.00004 is not 0, and -0.00003 is not -0 (audit M23).
fn number(v: f64) -> String {
    crate::machine::flown_value(v)
}

/// Whether a file is code that can give a pin its name.
fn is_code(p: &str) -> bool {
    ["h", "hh", "hpp", "hxx", "c", "cc", "cpp", "cxx", "inl", "ipp", "ino", "rs"].contains(&p.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str())
}

/// The code without what the compiler does not see: comments, the lines of an `#if 0`, and the mark before the first line.
/// Each line stays where it was. Every other branch of an `#if` is read.
fn live(text: &str) -> String {
    let (mut out, mut c) = (String::new(), text.trim_start_matches('\u{feff}').chars().peekable());
    // The mark that ends the text or the comment that is open: a quote, a line end, or the `/` of `*/`.
    let mut open = None;
    while let Some(x) = c.next() {
        match open {
            Some('/') if x == '*' && c.peek() == Some(&'/') => { c.next(); open = None; out.push(' '); }
            Some('/' | '\n') if x != '\n' => {}
            Some('/') => out.push(x),
            Some(q) => {
                out.push(x);
                if x == '\\' { out.extend(c.next()) } else if x == q || x == '\n' { open = None }
            }
            None if x == '/' && c.peek() == Some(&'*') => { c.next(); open = Some('/'); }
            None if x == '/' && c.peek() == Some(&'/') => open = Some('\n'),
            None => { if matches!(x, '"' | '\'') { open = Some(x) } out.push(x) }
        }
    }
    // How deep in an `#if 0` a line is: 0 is not in one.
    let mut off = 0usize;
    out.lines().map(|l| {
        let word = l.trim_start().strip_prefix('#').map(str::trim);
        let first = word.and_then(|w| w.split_whitespace().next()).unwrap_or("");
        if off == 0 {
            off = usize::from(word.is_some_and(|w| w.split_whitespace().eq(["if", "0"])));
        } else if first.starts_with("if") {
            off += 1;
        } else if first == "endif" || (off == 1 && matches!(first, "else" | "elif")) {
            off -= 1;
        }
        if off == 0 { l } else { "" }
    }).collect::<Vec<_>>().join("\n")
}

/// "GPIO4", "IO4" and "GP4" are 4. "PA4" is not: the code has the letter too, or a number that means something else.
fn pin_number(pin: &str) -> Option<u32> {
    let p = pin.split(['/', '_', ' ', '(']).next()?.to_ascii_uppercase();
    ["GPIO", "IO", "GP"].iter().find_map(|w| p.strip_prefix(w)?.parse().ok())
}

/// "#define PIN_IMU_CS 4", "const int IMU_CS = 4;", "constexpr uint8_t kImuCs{4};": a name and a whole number.
fn defined(line: &str) -> Option<(&str, u32)> {
    let (name, v, stays) = given(line)?;
    Some((name, whole(v).filter(|_| stays)?))
}

/// "4", "(4)", "4U", "0x04" and ESP-IDF's "GPIO_NUM_4".
fn whole(v: &str) -> Option<u32> {
    let v = v.replace("(gpio_num_t)", "");
    let v = v.trim().trim_start_matches('(').trim_end_matches(')').trim();
    let v = v.strip_prefix("GPIO_NUM_").unwrap_or(v).trim_end_matches(['u', 'U', 'l', 'L']);
    match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => v.parse().ok(),
    }
}

/// Whether a line gives its name a value for good: `#define`, `const` or `constexpr`. `static bool led = false;` does not.
fn fixed(line: &str) -> bool {
    let l = line.trim_start();
    l.starts_with("#define") || l.split(['=', '{']).next().is_some_and(|a| a.split_whitespace().any(|w| w == "const" || w == "constexpr"))
}

/// What a line gives a name to, and whether the line says that it stays: `#define` or a constant, not a plain variable.
fn given(line: &str) -> Option<(&str, &str, bool)> {
    let l = line.split("//").next()?.split("/*").next()?.trim().trim_end_matches(';').trim();
    if let Some(r) = l.strip_prefix("#define") {
        let (name, v) = r.trim().split_once(char::is_whitespace)?;
        return (!name.contains('(')).then_some((name, v.trim(), true));
    }
    let stays = ["const ", "static ", "constexpr ", "inline ", "pub const "].iter().any(|p| l.starts_with(p));
    let (a, b) = l.split_once('=').or_else(|| l.strip_suffix('}').filter(|_| stays).and_then(|l| l.split_once('{')))?;
    // "x == 4", "x += 4" and "pins[i] = 4" declare nothing.
    let a = a.split(':').next()?.trim_end();
    if b.starts_with('=') || a.ends_with(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        return None;
    }
    let mut words = a.rsplit([' ', '*']).filter(|w| !w.is_empty());
    let name = words.next()?;
    // Without a type it only changes a variable.
    (words.next().is_some() || stays).then_some((name, b.trim(), stays))
}

impl Known {
    pub fn read(all: &Files) -> Known {
        let mut k = Known::default();
        let is = |p: &str, ends: &[&str]| { let p = p.to_ascii_lowercase(); ends.iter().any(|e| p.ends_with(e)) };
        let text = |p: &str| all.text(p, MOST);
        let files = || all.names().iter().map(String::as_str);
        // A board says more than its schematic, so it comes first.
        let drawn = files().filter(|p| is(p, &[".kicad_pcb"])).chain(files().filter(|p| is(p, &[".kicad_sch"]))).filter(|p| !p.contains("-backups/"));
        for (i, p) in drawn.enumerate() {
            // Those past the most that are read are said, and never taken for read.
            if i >= SOURCES { k.unread.push(p.to_string()); continue }
            match text(p).and_then(|t| quarter_board::kicad::read(&t).ok()) { Some(d) => k.drawing(p, d), None => k.unread.push(p.to_string()) }
        }
        for p in files().filter(|p| is(p, &[".params", ".param", ".parm"])).take(SOURCES) {
            for (name, (v, line)) in text(p).and_then(|t| written_settings(p, &t)).unwrap_or_default() {
                k.fact(&name, Fact { app: AppId::Pilot, text: format!("{name} is {} in {p}", number(v)), path: p.into(), line: Some(line) });
            }
        }
        // The newest flight alone: the others are history.
        let newest = files().filter(|p| is(p, &[".ulg"])).max_by_key(|p| all.written(p));
        // Pilot reads the settings of a flight, when it is installed. Without it the flight says nothing here.
        if let Some((p, l)) = newest.and_then(|p| Some((p, quarter_explain::flight_params(&all.read(p, MOST)?, quarter_link::cards_dir().as_deref()).ok()?))) {
            for (name, v) in &l {
                // Only those that the project speaks of. A flight has a thousand.
                if k.facts.contains_key(&plain(name)) { k.fact(name, Fact { app: AppId::Pilot, text: format!("it was {} in the newest flight, {p}", number(*v)), path: p.into(), line: None }) }
            }
        }
        for p in files().filter(|p| is(p, &[".model"])).take(SOURCES) {
            let Some(v) = text(p).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).filter(|v| v["quarter"].is_u64() && v["target"].is_string()) else { continue };
            let name = Path::new(p).file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let score = if v["classes"].as_array().is_some_and(|c| !c.is_empty()) { format!("right in {:.1} % of the rows that it never saw", v["score"]["good"].as_f64().unwrap_or(0.) * 100.) } else { format!("off by {} on the average, on rows that it never saw", number(v["score"]["off"].as_f64().unwrap_or(0.))) };
            for n in [name.clone(), format!("{name}_predict"), format!("{name}_input")] {
                k.fact(&n, Fact { app: AppId::Entropy, text: format!("a model that tells {} from {} columns: {score}", v["target"].as_str().unwrap_or(""), v["inputs"].as_array().map_or(0, Vec::len)), path: p.into(), line: None });
            }
        }
        k
    }

    fn fact(&mut self, name: &str, f: Fact) {
        let v = self.facts.entry(plain(name)).or_default();
        if v.len() < 8 && !v.iter().any(|x| x.text == f.text) { v.push(f) }
    }

    fn drawing(&mut self, p: &str, d: quarter_board::kicad::Drawing) {
        if d.board && self.board.is_none() { self.board = Some(p.into()) }
        let value: BTreeMap<&str, &str> = d.rows[1..].iter().map(|r| (r[0].as_str(), r[1].as_str())).collect();
        for n in &d.nets {
            let pads: Vec<Pad> = d.pads.iter().filter(|x| x.net == *n).map(|x| Pad { part: x.part.clone(), pad: x.pad.clone(), pin: x.pin.clone() }).collect();
            // Most of what a ground joins is of no help.
            let joins: Vec<String> = pads.iter().filter(|_| pads.len() <= 6).map(|x| format!("{}{} pin {}{}", x.part, value.get(x.part.as_str()).filter(|v| family(v).is_some() || (x.part.starts_with('U') && !v.is_empty())).map_or(String::new(), |v| format!(" ({v})")), x.pad, if x.pin.is_empty() || x.pin == x.pad { String::new() } else { format!(" {}", x.pin) })).collect();
            let text = if joins.is_empty() { format!("the net {n} on {}", if d.board { "the board" } else { "the schematic" }) } else { format!("the net {n} on the board, between {}", joins.join(" and ")) };
            // The schematic has nothing to add to what the board says.
            if d.board || !self.nets.contains_key(&plain(n)) { self.fact(n, Fact { app: AppId::Voltage, text, path: p.into(), line: None }) }
            match self.nets.get_mut(&plain(n)) {
                None => { self.nets.insert(plain(n), (n.clone(), pads)); }
                // Another board has a net of this name. The code can be for either, so both count: where they differ, a pin
                // reaches two numbers and is not checked. Boards come first, so what is there is of a board.
                Some(net) if d.board => for x in pads { if !net.1.contains(&x) { net.1.push(x) } },
                Some(_) => {}
            }
            // The firmware names the net as its label says, without the sheet it is drawn on.
            if let Some((_, own)) = n.rsplit_once('/') {
                let full = plain(n);
                self.short.entry(plain(own)).and_modify(|k| if k.as_deref() != Some(full.as_str()) { *k = None }).or_insert(Some(full));
            }
        }
        for r in &d.rows[1..] {
            let Some(f) = family(&r[3]).or_else(|| family(&r[1])) else { continue };
            let name = if r[3].is_empty() { &r[1] } else { &r[3] };
            let v = self.chips.entry(f).or_default();
            let text = format!("{} is {} on {}", r[0], name, if d.board { "the board" } else { "the schematic" });
            if v.len() < 6 && !v.iter().any(|x| x.text.starts_with(&format!("{} is {}", r[0], name))) { v.push(Fact { app: AppId::Voltage, text, path: p.into(), line: None }) }
        }
    }

    /// The net that a name in the code stands for: "PIN_IMU_CS", "IMU_CS_PIN" and "imuCs" are all "IMU_CS".
    fn net(&self, name: &str) -> Option<&(String, Vec<Pad>)> {
        self.nets.get(&self.net_key(name)?)
    }

    fn net_key(&self, name: &str) -> Option<String> {
        let key = words(name);
        // A net of the top sheet first, then one of a sheet inside, by its own name.
        let known = |k: &str| if self.nets.contains_key(k) { Some(k.to_string()) } else { self.short.get(k).cloned().flatten() };
        if let Some(k) = known(&key) { return Some(k) }
        const AROUND: &[&str] = &["pin", "gpio", "io", "k", "pad", "port", "num", "net", "board", "hw"];
        let mut w: Vec<&str> = key.split('_').filter(|w| !w.is_empty()).collect();
        while w.len() > 1 {
            if AROUND.contains(&w[0]) { w.remove(0); } else if AROUND.contains(&w[w.len() - 1]) { w.pop(); } else { break }
            if let Some(k) = known(&w.join("_")) { return Some(k) }
        }
        None
    }

    /// What is known of a name that stands in a line of code. Empty for most names.
    pub fn of(&self, name: &str, line: &str) -> Vec<Fact> {
        let mut out: Vec<Fact> = self.facts.get(&plain(name)).cloned().unwrap_or_default();
        if let Some(k) = self.net_key(name) {
            for f in self.facts.get(&k).into_iter().flatten() { if !out.contains(f) { out.push(f.clone()) } }
            let other = defined(line).filter(|d| d.0 == name).and_then(|(n, v)| Some((v, self.number(n)?))).filter(|(v, b)| b.0 != *v);
            if let Some((v, b)) = other {
                out.insert(0, Fact { app: AppId::Voltage, text: format!("the code says {v}, and the board has it on {}", b.1), path: self.board.clone().unwrap_or_default(), line: None });
            }
        }
        // "ICM42688_WHO_AM_I" speaks of the chip.
        let chip = family(&name.replace('_', "")).or_else(|| name.split('_').find_map(family));
        for (f, facts) in chip.iter().flat_map(|c| self.chips.iter().filter(move |(f, _)| c == *f || c.starts_with(f.as_str()) || f.starts_with(c.as_str()))) {
            let _ = f;
            for x in facts { if !out.contains(x) { out.push(x.clone()) } }
        }
        out.truncate(6);
        out
    }

    /// The number that a net has on the board, with the pin's own name. Only when exactly one part gives it one.
    fn number(&self, name: &str) -> Option<(u32, String)> {
        match self.numbers(self.net(name)?) {
            Numbers::One(n, pin) => Some((n, pin)),
            _ => None,
        }
    }

    /// The pin numbers on a net. The same number twice, as a part with two pads on one pin gives it, is one number.
    fn numbers(&self, net: &(String, Vec<Pad>)) -> Numbers {
        let mut v: Vec<(u32, String)> = net.1.iter().filter_map(|p| Some((pin_number(&p.pin)?, format!("{} of {}", p.pin, p.part)))).collect();
        v.sort();
        v.dedup_by_key(|x| x.0);
        match v.len() {
            0 => Numbers::None,
            1 => Numbers::One(v[0].0, v[0].1.clone()),
            _ => Numbers::Many(v.into_iter().map(|x| x.1).collect()),
        }
    }

    /// The nets that carry a numbered pin of a chip, and that no name in the code stands for.
    pub fn unnamed_pins(&self, all: &Files) -> Vec<String> {
        let mut named = std::collections::BTreeSet::new();
        all.each(is_code, 1 << 20, |_, b| {
            // A plain variable names a net when `pins` reads it: when its name says that it is a pin.
            for (n, _, _) in live(&crate::files::words(&b)).lines().filter_map(given).filter(|(n, v, stays)| whole(v).is_some() && (*stays || is_pin_name(n))) {
                named.extend(self.net_key(n));
            }
        });
        self.nets.iter().filter(|(k, net)| !named.contains(*k) && !matches!(self.numbers(net), Numbers::None)).map(|(_, net)| net.0.clone()).collect()
    }
    /// Every pin number in the code that stands for a net of the board: those that differ, how many are the same, the
    /// files that could not be looked through, and the pins in the code that were not checked, each with why. A pin whose
    /// net is not on the board, or whose net has no number or two, is not checked, and never counts as the same.
    pub fn pins(&self, all: &Files) -> (Vec<Place>, usize, Vec<String>, Vec<String>) {
        let (mut wrong, mut right, mut unsure) = (vec![], 0, vec![]);
        if self.nets.is_empty() { return (wrong, right, vec![], unsure) }
        // A value that is no number, to be looked at once every name of the project is known.
        let mut other = vec![];
        let mut names = std::collections::BTreeSet::new();
        let left = all.each(is_code, 1 << 20, |p, b| {
            let t = live(&crate::files::words(&b));
            for (i, l) in t.lines().enumerate() {
                let Some((n, v, stays)) = given(l) else { continue };
                // A plain variable is only read when its name says that it is a pin: "int led = 0;" is a state.
                if !stays && !is_pin_name(n) { continue }
                names.insert(n.to_string());
                let at = format!("{n} in {p} line {}", i + 1);
                let Some(v_read) = whole(v) else {
                    if fixed(l) || is_pin_name(n) {
                        other.push((n.to_string(), v.to_string(), at));
                    }
                    continue;
                };
                let Some(net) = self.net(n) else {
                    if is_pin_name(n) { unsure.push(format!("{at}: no net of that name on the board")) }
                    continue;
                };
                match self.numbers(net) {
                    Numbers::One(b, pin) => if b == v_read { right += 1 } else { wrong.push(Place { path: p.into(), line: i + 1, text: format!("{n} is {v_read} here, and {pin} on the board") }) },
                    Numbers::Many(pins) => unsure.push(format!("{at}: its net {} reaches {}", net.0, pins.join(" and "))),
                    Numbers::None => unsure.push(format!("{at}: no pin on its net {} has a number Kernel reads", net.0)),
                }
            }
        });
        // A net with a numbered pin, and a name for it whose value Kernel cannot work out. Another name of the same net
        // is looked at where it is given.
        for (n, v, at) in other {
            let Some(key) = self.net_key(&n) else { continue };
            let numbered = self.nets.get(&key).is_some_and(|net| !matches!(self.numbers(net), Numbers::None));
            let same = names.contains(&v) && self.net_key(&v).as_ref() == Some(&key);
            if numbered && !same && !v.starts_with('"') && (is_pin_name(&n) || words(&n) == key) {
                unsure.push(format!("{at}: its value {v} was not worked out"));
            }
        }
        (wrong, right, left, unsure)
    }
}

/// "PA5", "PC14-OSC32_IN", "PB6/I2C1_SCL": the port and the number at the start of a pin's name.
fn port_pin(pin: &str) -> Option<String> {
    let first = pin.split(['/', '_', ' ', '(', '-']).next()?.to_ascii_uppercase();
    let rest = first.strip_prefix('P')?;
    let port = rest.chars().next().filter(|c| ('A'..='K').contains(c))?;
    let n: u32 = rest.get(1..).filter(|d| !d.is_empty() && d.len() <= 2 && d.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()?;
    (n <= 15).then(|| format!("P{port}{n}"))
}

/// The name and the value of "#define LED_Pin GPIO_PIN_5", "#define LED PA5" or "constexpr auto LED = PA5;".
fn named(line: &str) -> Option<(&str, &str)> {
    let l = line.split("//").next()?.split("/*").next()?.trim().trim_end_matches(';').trim();
    if let Some(r) = l.strip_prefix("#define") {
        let mut w = r.split_whitespace();
        let (name, v) = (w.next()?, w.next()?);
        return w.next().is_none().then_some((name, v.trim_matches(['(', ')'])));
    }
    if !["const ", "static ", "constexpr ", "inline "].iter().any(|p| l.starts_with(p)) {
        return None;
    }
    let (a, b) = l.split_once('=')?;
    Some((a.trim().rsplit([' ', '*']).next()?, b.trim()))
}

/// A value in the code that is a pin by itself: "PA5", or "PA_5" as the Arduino core for STM32 writes it.
fn pin_value(v: &str) -> Option<String> {
    let v = v.replacen('_', "", 1);
    port_pin(&v).filter(|p| *p == v)
}

/// What STM32 code says of its pins: those that differ from the board, how many agree, those not checked, and the nets of
/// the board with a port pin that no name in the code stands for.
#[derive(Default)]
pub struct PortPins {
    pub wrong: Vec<Place>,
    pub right: usize,
    pub unsure: Vec<String>,
    pub unnamed: Vec<String>,
}

impl Known {
    /// Pins written as a port and a number: CubeMX's `X_Pin GPIO_PIN_5` with `X_GPIO_Port GPIOA`, and `#define LED PA5`.
    pub fn port_pins(&self, all: &Files) -> PortPins {
        let mut out = PortPins::default();
        if self.nets.is_empty() {
            return out;
        }
        let code = |p: &str| is_code(p) && !p.to_ascii_lowercase().ends_with(".rs");
        let mut used = std::collections::BTreeSet::new();
        // Files that cannot be read are said by `pins`, which walks the same ones.
        let _ = all.each(code, 1 << 20, |p, b| {
            let t = live(&crate::files::words(&b));
            // label -> (GPIO_PIN_x or a whole pin, line) and the ports written for it
            let mut pins: Vec<(String, String, usize)> = vec![];
            let mut ports: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
            for (i, l) in t.lines().enumerate() {
                let Some((name, v)) = named(l) else { continue };
                if let Some(label) = name.strip_suffix("_GPIO_Port") {
                    ports.entry(label.to_string()).or_default().insert(v.to_string());
                } else if pin_value(v).is_some() {
                    pins.push((name.strip_suffix("_Pin").unwrap_or(name).to_string(), v.to_string(), i + 1));
                } else if let Some(label) = name.strip_suffix("_Pin").filter(|_| v.contains("GPIO_PIN_")) {
                    pins.push((label.to_string(), v.to_string(), i + 1));
                }
            }
            for (label, v, line) in pins {
                let at = format!("{label} in {p} line {line}");
                let want = match pin_value(&v) {
                    Some(pin) => pin,
                    None => {
                        let written: Vec<&String> = ports.get(&label).into_iter().flatten().collect();
                        let port = match written.as_slice() {
                            [one] => one.strip_prefix("GPIO").filter(|p| p.len() == 1),
                            _ => None,
                        };
                        let pin = v.strip_prefix("GPIO_PIN_").and_then(|n| n.parse::<u32>().ok());
                        match port.zip(pin).and_then(|(port, n)| port_pin(&format!("P{port}{n}"))) {
                            Some(pin) => pin,
                            None => {
                                out.unsure.push(format!("{at}: its pin is {v} and one {label}_GPIO_Port with a port letter was not found for it"));
                                used.extend(self.net_key(&label));
                                continue;
                            }
                        }
                    }
                };
                let Some(key) = self.net_key(&label) else {
                    out.unsure.push(format!("{at}: {want}, and no net of that name on the board"));
                    continue;
                };
                let Some(net) = self.nets.get(&key) else { continue };
                let found = ports_on(net);
                used.insert(key);
                match found.as_slice() {
                    [(pin, _)] if *pin == want => out.right += 1,
                    [(pin, part)] => out.wrong.push(Place { path: p.into(), line, text: format!("{label} is {want} here, and {pin} of {part} on the board") }),
                    [] => out.unsure.push(format!("{at}: no pin on its net {} is named as a port and a number", net.0)),
                    more => out.unsure.push(format!("{at}: its net {} reaches {}", net.0, more.iter().map(|(pin, part)| format!("{pin} of {part}")).collect::<Vec<_>>().join(" and "))),
                }
            }
        });
        out.unnamed = self.nets.iter().filter(|(k, net)| !used.contains(*k) && !net.0.starts_with("unconnected-") && !ports_on(net).is_empty()).map(|(_, net)| net.0.clone()).collect();
        out
    }
}

/// The port pins on a net, each with its part. Two pads of one pin are one.
fn ports_on(net: &(String, Vec<Pad>)) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = net.1.iter().filter_map(|x| Some((port_pin(&x.pin)?, x.part.clone()))).collect();
    v.sort();
    v.dedup();
    v
}

/// The pin numbers on one net.
enum Numbers {
    None,
    One(u32, String),
    Many(Vec<String>),
}

/// A name in the code in words: "imuCs" and "IMU_CS" are both "imu_cs". Where a small letter is followed by a large
/// one, a new word begins.
fn words(name: &str) -> String {
    let mut s = String::new();
    let mut before = ' ';
    for c in name.chars() {
        if c.is_ascii_uppercase() && before.is_ascii_lowercase() { s.push('_') }
        s.push(c);
        before = c;
    }
    plain(&s)
}

/// "PIN_LED", "LED_PIN", "kLedPin", "GPIO_BUTTON": a name that says it is a pin, and of what. "PIN_COUNT" and
/// "MAX_GPIO" are not pins.
fn is_pin_name(name: &str) -> bool {
    const NOT: &[&str] = &["k", "count", "num", "number", "max", "min", "mask", "mode", "total", "base", "offset", "size", "first", "last"];
    let w: Vec<String> = words(name).split('_').filter(|w| !w.is_empty()).map(String::from).collect();
    let pin = |x: &str| x == "pin" || x == "gpio";
    (w.first().is_some_and(|x| pin(x.as_str())) || w.last().is_some_and(|x| pin(x.as_str())) || (w.len() > 1 && w[0] == "k" && pin(w[1].as_str()))) && w.iter().any(|x| !pin(x.as_str()) && !NOT.contains(&x.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOARD: &str = r#"(kicad_pcb (version 20240108) (net 1 "/IMU_CS") (net 2 "/IMU_SCK") (net 3 "GND")
      (footprint "ESP32" (layer "F.Cu") (property "Reference" "U1" (at 0 0)) (property "Value" "ESP32-S3-WROOM-1" (at 0 0))
        (pad "8" smd rect (net 1 "/IMU_CS") (pinfunction "GPIO5")) (pad "9" smd rect (net 2 "/IMU_SCK") (pinfunction "IO6")) (pad "1" smd rect (net 3 "GND") (pinfunction "GND")))
      (footprint "LGA-14" (layer "F.Cu") (property "Reference" "U3" (at 0 0)) (property "Value" "ICM-42688-P" (at 0 0))
        (pad "12" smd rect (net 1 "/IMU_CS") (pinfunction "CS")) (pad "13" smd rect (net 2 "/IMU_SCK") (pinfunction "SCLK"))))"#;

    fn project(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("kernel-known-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (f, t) in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        }
        d
    }


    /// A net drawn on a sheet inside another, a pin with two pads, a pin whose net is not on the board and a net that
    /// reaches two numbered pins. None of them may pass by being left out.
    #[test]
    fn every_pin_in_the_code_is_checked_or_named_as_not_checked() {
        const SHEETS: &str = r#"(kicad_pcb (version 20240108) (net 1 "/sensors/BARO_CS") (net 2 "/LED") (net 3 "/SYNC")
          (footprint "ESP32" (layer "F.Cu") (property "Reference" "U1" (at 0 0)) (property "Value" "ESP32-S3-WROOM-1" (at 0 0))
            (pad "7" smd rect (net 1 "/sensors/BARO_CS") (pinfunction "GPIO7")) (pad "10" smd rect (net 2 "/LED") (pinfunction "GPIO9")) (pad "41" smd rect (net 2 "/LED") (pinfunction "GPIO9")) (pad "3" smd rect (net 3 "/SYNC") (pinfunction "GPIO3")))
          (footprint "RP2040" (layer "F.Cu") (property "Reference" "U2" (at 0 0)) (property "Value" "RP2040" (at 0 0))
            (pad "5" smd rect (net 3 "/SYNC") (pinfunction "GPIO4"))))"#;
        let d = project("sheets", &[("hw/fc.kicad_pcb", SHEETS), ("fw/pins.h", "#define PIN_BARO_CS 8\n#define LED_PIN 9\n#define PIN_BUZZER 12\n#define PIN_SYNC 3\n#define PIN_COUNT 4\n")]);
        let all = Files::of(&d, None).unwrap();
        let (wrong, right, _, unsure) = Known::read(&all).pins(&all);
        assert_eq!(wrong.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["PIN_BARO_CS is 8 here, and GPIO7 of U1 on the board"]);
        assert_eq!(right, 1, "LED_PIN: two pads of one pin are one number");
        assert_eq!(unsure, ["PIN_BUZZER in fw/pins.h line 3: no net of that name on the board", "PIN_SYNC in fw/pins.h line 4: its net SYNC reaches GPIO3 of U1 and GPIO4 of U2"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Two boards in one project, with the chip select on another pin of each. Held against the first one only, the code for
    /// the second would be wrong, or the code for the first right by luck.
    #[test]
    fn a_net_that_two_boards_have_on_other_pins_is_not_checked() {
        let second = BOARD.replace("GPIO5", "GPIO9");
        let d = project("two-boards", &[("hw/a.kicad_pcb", BOARD), ("hw/b.kicad_pcb", &second), ("fw/pins.h", "#define PIN_IMU_CS 5\n#define PIN_IMU_SCK 6\n")]);
        let all = Files::of(&d, None).unwrap();
        let (wrong, right, _, unsure) = Known::read(&all).pins(&all);
        assert!(wrong.is_empty(), "{wrong:?}");
        assert_eq!(right, 1, "PIN_IMU_SCK is 6 on both");
        assert_eq!(unsure, ["PIN_IMU_CS in fw/pins.h line 1: its net IMU_CS reaches GPIO5 of U1 and GPIO9 of U1"]);
        std::fs::remove_dir_all(d).unwrap();
    }

}
