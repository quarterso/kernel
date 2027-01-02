//! The pins and the clocks of a microcontroller, set in the project file of STM32CubeMX (`.ioc`) in place: the page **Pins
//! and clocks** of the window, and `kernel-cli pin-config`. Every line that a change is not about keeps its bytes, so the
//! project goes on working in STM32CubeMX and STM32CubeIDE.
//!
//! No chip is known here by heart. Which functions a pin has is read from files of the project: the pin file of the chip as ST
//! gives it (`STM32F401R(D-E)Tx.xml`, in the folder `db/mcu` of STM32CubeMX), and any `.ioc` for the same chip, whose
//! pins have the functions that it names. What neither says is not offered, and `source` tells the person so. The clock tree is
//! that of `init_code` and `init_ioc`: an STM32F401, F405, F407, F415 or F417. For any other chip the frequencies are only shown.
//!
//! STM32CubeMX makes the C code from the saved file. A pin that is set here has its peripheral as the project had it: a
//! peripheral that is not switched on there is named, and not made up.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::{field, files::Files, init_code, init_ioc, project};

pub const USAGE: &str = "kernel-cli pin-config PROJECT.ioc [--set PA5=output ...] [--move PA2=USART2_TX ...] [--label PA5=LED ...] [--pull PC13=up ...] [--start PA5=1 ...] [--clock pllp=4 ...] [--repo FOLDER] [--print]\n\n  Without a change it lists the pins, what each can be, and the clocks. --set takes input, output, analog, free or a function such as USART2_TX. --move takes a function from the pin that has it. --clock takes sysclk=pll|hse|hsi, pll=hse|hsi, hse=8MHz, pllm, plln, pllp, pllq, ahb, apb1 and apb2. --print shows the lines that would change, and writes nothing. --repo is the folder that is searched for the pin file of the chip; without it, the folder of the .ioc.\n\nExit 0 listed or saved, 3 refused and nothing written, 2 bad input.";

/// More files than this for the same chip are not read.
const MOST_IOC: usize = 64;

// ---- the text

/// The file, line by line, each with its own line end.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ioc(Vec<String>);

/// Where the key ends and the value stands in a line. None for a remark or an empty line.
fn cut(line: &str) -> Option<(&str, std::ops::Range<usize>)> {
    let end = line.trim_end_matches(['\r', '\n']).len();
    if line.starts_with(['#', '!']) {
        return None;
    }
    let mut skip = false;
    let at = line[..end].bytes().position(|b| {
        let found = b == b'=' && !skip;
        skip = b == b'\\' && !skip;
        found
    })?;
    Some((&line[..at], at + 1..end))
}

/// A backslash stands before a sign that means something else, and `\u00e4` is a letter.
fn plain(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(i) = rest.find('\\') {
        out += &rest[..i];
        rest = &rest[i + 1..];
        if let Some(ch) = rest.strip_prefix('u').and_then(|r| r.get(..4)).and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32) {
            out.push(ch);
            rest = &rest[5..];
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    out + rest
}

fn escaped(t: &str, key: bool) -> String {
    let mut out = String::new();
    for (i, ch) in t.chars().enumerate() {
        if matches!(ch, '\\' | ':' | '=' | '#' | '!') || ch == ' ' && (key || i == 0) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

impl Ioc {
    fn read(text: &str) -> Result<Ioc, String> {
        let me = Ioc(text.split_inclusive('\n').map(String::from).collect());
        let mut seen = BTreeSet::new();
        for (k, _) in me.all() {
            if !seen.insert(k.clone()) {
                return Err(format!("{k} is there twice, so which one counts is not known"));
            }
        }
        Ok(me)
    }

    fn text(&self) -> String {
        self.0.concat()
    }

    fn all(&self) -> impl Iterator<Item = (String, String)> + '_ {
        self.0.iter().filter_map(|l| cut(l).map(|(k, v)| (plain(k), plain(&l[v]))))
    }

    fn at(&self, key: &str) -> Option<usize> {
        self.0.iter().position(|l| cut(l).is_some_and(|(k, _)| plain(k) == key))
    }

    fn get(&self, key: &str) -> Option<String> {
        let l = &self.0[self.at(key)?];
        cut(l).map(|(_, v)| plain(&l[v]))
    }

    /// Changes the value of a line, or puts a new line where STM32CubeMX sorts it. A line that says it already keeps its bytes.
    fn set(&mut self, key: &str, value: &str) {
        if let Some(i) = self.at(key) {
            let l = &self.0[i];
            if let Some((_, v)) = cut(l).filter(|(_, v)| plain(&l[v.clone()]) != value) {
                self.0[i] = format!("{}{}{}", &l[..v.start], escaped(value, false), &l[v.end..]);
            }
            return;
        }
        let end = if self.0.first().is_some_and(|l| l.ends_with("\r\n")) { "\r\n" } else { "\n" };
        let line = format!("{}={}", escaped(key, true), escaped(value, false));
        match self.0.iter().position(|l| cut(l).is_some_and(|(k, _)| plain(k).as_str() > key)) {
            Some(i) => self.0.insert(i, line + end),
            // The last line of the file keeps the end that it had, or has none as before.
            None => match self.0.last_mut().filter(|l| !l.ends_with('\n')) {
                Some(last) => {
                    last.push_str(end);
                    self.0.push(line);
                }
                None => self.0.push(line + end),
            },
        }
    }

    fn remove(&mut self, gone: impl Fn(&str) -> bool) {
        self.0.retain(|l| cut(l).is_none_or(|(k, _)| !gone(&plain(k))));
    }

    /// The lists in which STM32CubeMX names the settings of a pin or of the clocks.
    fn name_in(&mut self, list: &str, name: &str) {
        let now = self.get(list).unwrap_or_default();
        let mut all: Vec<&str> = now.split(',').filter(|n| !n.is_empty()).collect();
        if !all.contains(&name) {
            let sorted = all.is_sorted();
            all.push(name);
            if sorted {
                all.sort_unstable();
            }
            self.set(list, &all.join(","));
        }
    }

    /// The pins that the project uses, with the number in their key.
    fn listed(&self) -> Vec<(u32, String)> {
        let mut v: Vec<(u32, String)> = self.all().filter_map(|(k, v)| Some((k.strip_prefix("Mcu.Pin")?.parse().ok()?, v))).collect();
        v.sort_unstable();
        v
    }

    fn put_list(&mut self, pins: &[String]) {
        let had: Vec<u32> = self.listed().into_iter().map(|p| p.0).collect();
        let next = had.last().map_or(0, |n| n + 1);
        for (i, pin) in pins.iter().enumerate() {
            let n = had.get(i).copied().unwrap_or(next + (i - had.len().min(i)) as u32);
            self.set(&format!("Mcu.Pin{n}"), pin);
        }
        for n in had.iter().skip(pins.len()) {
            self.remove(|k| k == format!("Mcu.Pin{n}"));
        }
        self.set("Mcu.PinsNb", &pins.len().to_string());
    }

    fn signal(&self, full: &str) -> String {
        self.get(&format!("{full}.Signal")).unwrap_or_default()
    }
}

// ---- what a pin can be

/// A pin of the chip, as a file of the project tells of it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Known {
    full: String,
    /// It can be an input and an output.
    gpio: bool,
    /// Its functions, and the file that says so.
    signals: BTreeMap<String, String>,
}

/// "PC13-ANTI_TAMP", "PH0 - OSC_IN" -> PC13, PH0. None for a pin of the supply or the reset.
fn short(full: &str) -> Option<&str> {
    let end = full.find(|ch: char| !ch.is_ascii_alphanumeric()).unwrap_or(full.len());
    place(&full[..end]).map(|_| &full[..end])
}

fn place(pin: &str) -> Option<(char, u32)> {
    let mut signs = pin.strip_prefix('P')?.chars();
    let port = signs.next().filter(char::is_ascii_uppercase)?;
    Some((port, signs.as_str().parse().ok().filter(|n| *n < 32)?))
}

/// The pin file of a chip, as it lies in `db/mcu` of STM32CubeMX.
fn chip_file(text: &str, name: &str, chip: &str) -> Result<Vec<Known>, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| format!("{name} cannot be read: {e}"))?;
    let mcu = doc.root_element();
    if mcu.tag_name().name() != "Mcu" {
        return Err(format!("{name} is not the pin file of a chip from STM32CubeMX"));
    }
    match mcu.attribute("RefName") {
        Some(r) if r == chip => {}
        r => return Err(format!("{name} is for {}, and this project is for {chip}", r.unwrap_or("no chip that it names"))),
    }
    let pins: Vec<Known> = mcu
        .children()
        .filter(|n| n.tag_name().name() == "Pin")
        .filter_map(|n| n.attribute("Name").filter(|p| short(p).is_some()).map(|p| (p, n)))
        .map(|(p, n)| {
            let all: Vec<&str> = n.children().filter(|s| s.tag_name().name() == "Signal").filter_map(|s| s.attribute("Name")).collect();
            Known { full: p.to_string(), gpio: all.contains(&"GPIO"), signals: all.iter().filter(|s| **s != "GPIO").map(|s| (s.to_string(), name.to_string())).collect() }
        })
        .collect();
    if pins.is_empty() { Err(format!("{name} has no pins")) } else { Ok(pins) }
}

fn add(all: &mut Vec<Known>, k: Known) {
    match all.iter_mut().find(|a| a.full == k.full) {
        Some(a) => {
            a.gpio |= k.gpio;
            for (s, from) in k.signals {
                a.signals.entry(s).or_insert(from);
            }
        }
        None => all.push(k),
    }
}

/// The debugger's pins and those of a crystal: with another function the board can be out of reach, or without a clock.
fn fixed(signal: &str) -> Option<&'static str> {
    if signal.starts_with("SYS_J") || signal.starts_with("SYS_SW") {
        Some("the debugger uses it")
    } else if signal.starts_with("RCC_OSC") {
        Some("a crystal or a clock is on it")
    } else {
        None
    }
}

fn is_gpio(signal: &str) -> bool {
    signal.is_empty() || signal.starts_with("GPIO_") || signal.starts_with("GPXTI")
}

/// USART2 of USART2_TX.
fn block(signal: &str) -> &str {
    signal.split('_').next().unwrap_or_default()
}

/// The buses whose functions stand in the file by their own name. A timer or a converter has a second entry there, which
/// differs with how it is used.
fn group(signal: &str) -> Option<&'static str> {
    match block(signal).trim_end_matches(|ch: char| ch.is_ascii_digit()) {
        "USART" | "UART" | "LPUART" => Some("UART"),
        "I2C" => Some("I2C"),
        "SPI" => Some("SPI"),
        "CAN" => Some("CAN"),
        _ => None,
    }
}

/// What a function is, in plain words.
pub fn words(signal: &str) -> String {
    match signal {
        "" => "Not used".into(),
        "GPIO_Input" => "Input".into(),
        "GPIO_Output" => "Output".into(),
        "GPIO_Analog" => "Analog".into(),
        s if s.starts_with("GPXTI") => "Interrupt input".into(),
        s if s.starts_with("SYS_J") || s.starts_with("SYS_SW") => "Debugger".into(),
        s if s.starts_with("RCC_OSC") => "Crystal or clock".into(),
        s if s.starts_with("ADC") => "Analog input".into(),
        s if s.starts_with("TIM") || s.starts_with("S_TIM") => "Timer".into(),
        s if s.starts_with("USB") => "USB".into(),
        s => group(s).unwrap_or("Peripheral").into(),
    }
}

// ---- the project

/// Why a change is refused. `holder` is the pin that has the function now: it can be moved from there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub why: String,
    pub holder: Option<String>,
}

impl From<String> for Refused {
    fn from(why: String) -> Refused {
        Refused { why, holder: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pull {
    None,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// PC13.
    pub name: String,
    /// The function as the file names it. Empty: not used.
    pub signal: String,
    pub label: String,
    /// Why it stays as it is.
    pub fixed: Option<&'static str>,
    /// For a plain input or output.
    pub pull: Option<Pull>,
    /// The level that an output starts with.
    pub start: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// What `set` takes: free, input, output, analog, or the function.
    pub word: String,
    pub refused: Option<Refused>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The oscillator of the chip.
    Hsi,
    /// The crystal.
    Hse,
    Pll,
}

/// The main choices of the clock tree. None: the file does not say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    pub source: Source,
    /// The PLL runs from the crystal, and not from the oscillator of the chip.
    pub pll_hse: bool,
    /// Hertz.
    pub hse: Option<u64>,
    pub m: Option<u32>,
    pub n: Option<u32>,
    pub p: Option<u32>,
    pub q: Option<u32>,
    pub ahb: Option<u32>,
    pub apb1: Option<u32>,
    pub apb2: Option<u32>,
}

/// What comes out, in hertz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rates {
    pub sysclk: u64,
    pub hclk: u64,
    pub apb1: u64,
    pub apb2: u64,
    /// The input of the PLL, its oscillator, and its output P, when the system runs from it.
    pub pll: Option<[u64; 3]>,
    /// The output Q of the PLL: USB needs 48 MHz.
    pub q: Option<u64>,
}

const HSI: u64 = 16_000_000;

pub struct Setup {
    pub path: PathBuf,
    /// The text on the disk, when it was read or saved last.
    disk: String,
    now: Ioc,
    before: Vec<Ioc>,
    /// STM32F401R(D-E)Tx.
    pub chip: String,
    /// The whole name of the part, when the file has it.
    pub part: String,
    known: Vec<Known>,
    /// The pin file of the chip that was read.
    chip_file: Option<String>,
    /// Files that could not be used, and why.
    pub left: Vec<String>,
}

/// Reads a project of STM32CubeMX, and what the files below `root` say of its chip.
pub fn open(path: &Path, root: &Path) -> Result<Setup, String> {
    let name = field::name_of(&path.to_string_lossy());
    let text = field::read_text(&path.to_string_lossy())?;
    let now = Ioc::read(&text).map_err(|e| format!("{name}: {e}"))?;
    let chip = now.get("Mcu.Name").filter(|n| !n.is_empty()).ok_or_else(|| format!("{name} names no chip (Mcu.Name): this is no project of STM32CubeMX"))?;
    let part = now.get("Mcu.CPN").or_else(|| now.get("Mcu.UserName")).unwrap_or_else(|| chip.clone());
    let mut me = Setup { path: path.to_path_buf(), disk: text, now, before: vec![], chip, part, known: vec![], chip_file: None, left: vec![] };
    me.read_known(root, &name)?;
    Ok(me)
}

/// The functions that the pins of a project have.
fn used(ioc: &Ioc, from: &str) -> Vec<Known> {
    ioc.listed().into_iter().map(|p| p.1).filter(|p| short(p).is_some()).map(|full| {
        let s = ioc.signal(&full);
        Known { gpio: true, signals: if is_gpio(&s) { BTreeMap::new() } else { BTreeMap::from([(s, from.to_string())]) }, full }
    }).collect()
}

impl Setup {
    fn read_known(&mut self, root: &Path, name: &str) -> Result<(), String> {
        let files = Files::of(root, None)?;
        let want = format!("{}.xml", self.chip);
        let mut known = vec![];
        for f in files.names().iter().filter(|f| f.rsplit('/').next() == Some(want.as_str())) {
            let read = field::read_text(&root.join(f).to_string_lossy()).and_then(|t| chip_file(&t, &want, &self.chip));
            match read {
                Ok(pins) => {
                    known = pins;
                    self.chip_file = Some(f.clone());
                    break;
                }
                Err(e) => self.left.push(e),
            }
        }
        // A pin that a project uses can be a plain pin, unless the file of the chip says otherwise.
        let gpio = self.chip_file.is_none();
        let mut take = |k: Known| add(&mut known, Known { gpio: gpio && k.gpio, ..k });
        used(&self.now, name).into_iter().for_each(&mut take);
        for f in files.names().iter().filter(|f| f.to_lowercase().ends_with(".ioc")).take(MOST_IOC) {
            let Some(other) = files.text(f, 4 << 20).and_then(|t| Ioc::read(&t).ok()) else {
                self.left.push(format!("{f} could not be read"));
                continue;
            };
            if other.get("Mcu.Name").as_ref() == Some(&self.chip) {
                used(&other, f).into_iter().for_each(&mut take);
            }
        }
        self.known = known;
        Ok(())
    }

    /// Takes the pin file of the chip that a person picked into the folder of the project, where it is found from now on.
    pub fn take_chip_file(&mut self, from: &Path, root: &Path) -> Result<(), String> {
        let want = format!("{}.xml", self.chip);
        let text = field::read_text(&from.to_string_lossy())?;
        chip_file(&text, &field::name_of(&from.to_string_lossy()), &self.chip)?;
        let to = self.path.with_file_name(&want);
        if to != from {
            crate::sheet::write_new(&to, text.as_bytes())?;
        }
        self.left.clear();
        self.read_known(root, &field::name_of(&self.path.to_string_lossy()))
    }

    pub fn has_chip_file(&self) -> bool {
        self.chip_file.is_some()
    }

    /// Where the functions of the pins come from, for the person.
    pub fn source(&self) -> String {
        match &self.chip_file {
            Some(f) => format!("Pins and functions are read from {f}."),
            None => format!("The pin file of the chip, {}.xml, is not in this project. So only pins and functions that a project file for this chip names are offered. You find it in the folder db/mcu of STM32CubeMX.", self.chip),
        }
    }

    fn full(&self, pin: &str) -> Result<String, Refused> {
        let named = |f: &str| f == pin || short(f) == Some(pin);
        self.now.listed().into_iter().map(|p| p.1).chain(self.known.iter().map(|k| k.full.clone())).find(|f| named(f)).ok_or_else(|| Refused::from(format!("{pin} is in no file that tells of this chip")))
    }

    fn row(&self, full: &str) -> Pin {
        let own = |k: &str| self.now.get(&format!("{full}.{k}"));
        let signal = self.now.signal(full);
        let plain = matches!(signal.as_str(), "GPIO_Input" | "GPIO_Output") || signal.starts_with("GPXTI");
        Pin {
            name: short(full).unwrap_or(full).to_string(),
            fixed: fixed(&signal),
            label: own("GPIO_Label").unwrap_or_default(),
            pull: plain.then(|| match own("GPIO_PuPd").as_deref() {
                Some("GPIO_PULLUP") => Pull::Up,
                Some("GPIO_PULLDOWN") => Pull::Down,
                _ => Pull::None,
            }),
            start: (signal == "GPIO_Output").then(|| own("PinState").as_deref() == Some("GPIO_PIN_SET")),
            signal,
        }
    }

    /// Every pin that is known, by port and number.
    pub fn pins(&self) -> Vec<Pin> {
        let all: BTreeSet<String> = self.now.listed().into_iter().map(|p| p.1).chain(self.known.iter().map(|k| k.full.clone())).filter(|f| short(f).is_some()).collect();
        let mut v: Vec<Pin> = all.iter().map(|f| self.row(f)).collect();
        v.sort_by_key(|p| place(&p.name));
        v
    }

    pub fn pin(&self, name: &str) -> Option<Pin> {
        self.full(name).ok().map(|f| self.row(&f))
    }

    fn holder(&self, signal: &str, not: &str) -> Option<String> {
        self.now.listed().into_iter().map(|p| p.1).find(|f| f != not && self.now.signal(f) == signal)
    }

    /// Everything that a pin can be, and why not now.
    pub fn choices(&self, pin: &str) -> Vec<Choice> {
        let Ok(full) = self.full(pin) else { return vec![] };
        let signals = self.known.iter().filter(|k| k.full == full).flat_map(|k| k.signals.keys().cloned());
        ["free", "input", "output", "analog"].map(String::from).into_iter().chain(signals).map(|word| Choice { refused: self.check(&full, &target(&word)).err(), word }).collect()
    }

    fn check(&self, full: &str, to: &str) -> Result<(), Refused> {
        let (now, pin) = (self.now.signal(full), short(full).unwrap_or(full));
        if now == to {
            return Ok(());
        }
        if let Some(why) = fixed(&now) {
            return Err(format!("{pin} stays as it is: {why} ({now})").into());
        }
        if to.is_empty() {
            return Ok(());
        }
        let known = self.known.iter().find(|k| k.full == full);
        if is_gpio(to) {
            if !known.is_some_and(|k| k.gpio) {
                return Err(format!("{pin} cannot be a plain input or output").into());
            }
        } else {
            if !known.is_some_and(|k| k.signals.contains_key(to)) {
                return Err(match &self.chip_file {
                    Some(f) => format!("{pin} has no function {to} in {f}"),
                    None => format!("Whether {pin} can be {to} is not known: the pin file of the chip is not in this project"),
                }
                .into());
            }
            if group(to).is_none() {
                return Err(format!("{to}: Kernel sets UART, I2C, SPI and CAN so far. Set this one in STM32CubeMX").into());
            }
            if let Some(h) = self.holder(to, full) {
                let holder = short(&h).unwrap_or(&h).to_string();
                return Err(Refused { why: format!("{to} is on {holder} already"), holder: Some(holder) });
            }
        }
        if !is_gpio(&now) {
            return Err(format!("{pin} is used by {now}. Set it to Not used first").into());
        }
        Ok(())
    }

    fn step(&mut self) {
        self.before.push(self.now.clone());
        // Enough to go back in one sitting.
        if self.before.len() > 200 {
            self.before.remove(0);
        }
    }

    /// Takes the last change back.
    pub fn undo(&mut self) -> bool {
        let last = self.before.pop();
        let some = last.is_some();
        if let Some(l) = last {
            self.now = l;
        }
        some
    }

    pub fn can_undo(&self) -> bool {
        !self.before.is_empty()
    }

    /// Whether the project switches a peripheral on.
    fn is_on(&self, block: &str) -> bool {
        self.now.all().any(|(k, v)| v == block && k.strip_prefix("Mcu.IP").is_some_and(|n| n.parse::<u32>().is_ok()))
    }

    /// Gives a pin a function. The answer says what the person still has to know, or nothing.
    pub fn set(&mut self, pin: &str, word: &str) -> Result<String, Refused> {
        let full = self.full(pin)?;
        let to = target(word);
        self.check(&full, &to)?;
        let was = self.now.signal(&full);
        if was == to {
            return Ok(String::new());
        }
        let label = self.now.get(&format!("{full}.GPIO_Label"));
        let more = ["GPIO_PuPd", "PinState", "GPIO_Speed", "GPIO_ModeDefaultOutputPP", "GPIO_ModeDefaultEXTI"].iter().any(|k| self.now.get(&format!("{full}.{k}")).is_some());
        self.step();
        self.now.remove(|k| k.strip_prefix(&full).is_some_and(|r| r.starts_with('.')));
        // The second entry of a function that more than one mode can share goes with the last pin that has it.
        if !was.is_empty() && self.holder(&was, &full).is_none() {
            let shared = format!("SH.{was}.");
            self.now.remove(|k| k.starts_with(&shared));
        }
        let mut pins: Vec<String> = self.now.listed().into_iter().map(|p| p.1).collect();
        if to.is_empty() {
            pins.retain(|p| *p != full);
            self.now.put_list(&pins);
            return Ok(if is_gpio(&was) { String::new() } else { format!("{} is still set up in the project, now without {was}.", block(&was)) });
        }
        if !pins.contains(&full) {
            pins.push(full.clone());
            self.now.put_list(&pins);
        }
        self.now.set(&format!("{full}.Locked"), "true");
        self.now.set(&format!("{full}.Signal"), &to);
        if let Some(l) = label {
            self.now.set(&format!("{full}.GPIO_Label"), &l);
            self.now.name_in(&format!("{full}.GPIOParameters"), "GPIO_Label");
        }
        if to == "GPIO_Analog" {
            self.now.set(&format!("{full}.Mode"), "Analog");
        }
        let mut says = vec![];
        if more {
            says.push("Its pull, speed and start level are as after a reset now.".to_string());
        }
        if !is_gpio(&to) {
            let mode = self.mode(&to, &full);
            if let Some(m) = &mode {
                self.now.set(&format!("{full}.Mode"), m);
            }
            let b = block(&to);
            if !self.is_on(b) {
                says.push(format!("{b} is not switched on in this project. Set it up in STM32CubeMX, or no code is made for it."));
            } else if mode.is_none() {
                says.push(format!("Which mode of {b} uses this pin is not in the project. Check {b} in STM32CubeMX."));
            }
        }
        Ok(says.join(" "))
    }

    /// The mode that the other pins of a bus have, where it surely holds for this one too.
    fn mode(&self, signal: &str, full: &str) -> Option<String> {
        let (b, end) = signal.split_once('_')?;
        let (ends, starts): (&[&str], &str) = match group(signal)? {
            "UART" => (&["TX", "RX"], "Asynchronous"),
            "I2C" => (&["SCL", "SDA"], "I2C"),
            "SPI" => (&["SCK", "MISO", "MOSI"], "Full_Duplex"),
            _ => return None,
        };
        if !ends.contains(&end) {
            return None;
        }
        let modes: BTreeSet<String> = ends.iter().filter_map(|e| self.holder(&format!("{b}_{e}"), full)).filter_map(|f| self.now.get(&format!("{f}.Mode"))).collect();
        modes.into_iter().next().filter(|m| m.starts_with(starts))
    }

    /// Takes a function from the pin that has it to this one, with its mode, name and settings. A name that only this pin has
    /// stays, and the answer says what of this pin is gone.
    pub fn move_here(&mut self, pin: &str, signal: &str) -> Result<String, Refused> {
        let full = self.full(pin)?;
        let holder = match self.check(&full, signal) {
            Err(Refused { holder: Some(h), .. }) => self.full(&h)?,
            Err(e) => return Err(e),
            Ok(()) => return Err(format!("No other pin has {signal}: set it on {pin}").into()),
        };
        let now = self.now.signal(&full);
        if !is_gpio(&now) {
            return Err(format!("{pin} is used by {now}. Set it to Not used first").into());
        }
        let label = self.now.get(&format!("{full}.GPIO_Label")).filter(|l| !l.is_empty());
        let had: Vec<(&str, &str, String)> = [("GPIO_PuPd", "pull"), ("GPIO_Speed", "speed"), ("PinState", "start level"), ("GPIO_ModeDefaultOutputPP", "output type"), ("GPIO_ModeDefaultEXTI", "interrupt edge")].into_iter().filter_map(|(k, words)| Some((k, words, self.now.get(&format!("{full}.{k}"))?))).collect();
        self.step();
        self.now.remove(|k| k.strip_prefix(&full).is_some_and(|r| r.starts_with('.')));
        let dot = format!("{holder}.");
        let own: Vec<(String, String)> = self.now.all().filter_map(|(k, v)| Some((k.strip_prefix(&dot)?.to_string(), v))).collect();
        self.now.remove(|k| k.starts_with(&dot));
        for (k, v) in own {
            self.now.set(&format!("{full}.{k}"), &v);
        }
        self.now.set(&format!("{full}.Locked"), "true");
        let mut says = vec![format!("{signal} is on {pin} now, and {} is not used.", short(&holder).unwrap_or(&holder))];
        match (label, self.now.get(&format!("{full}.GPIO_Label")).filter(|l| !l.is_empty())) {
            (Some(l), None) => {
                self.now.set(&format!("{full}.GPIO_Label"), &l);
                self.now.name_in(&format!("{full}.GPIOParameters"), "GPIO_Label");
            }
            (Some(l), Some(new)) if l != new => says.push(format!("{pin} has the name {new} now, and its own name {l} is gone.")),
            _ => {}
        }
        let gone: Vec<&str> = had.iter().filter(|(k, _, v)| self.now.get(&format!("{full}.{k}")).as_ref() != Some(v)).map(|h| h.1).collect();
        if !gone.is_empty() {
            says.push(format!("The settings that {pin} had before are gone: {}.", gone.join(", ")));
        }
        let mut pins: Vec<String> = self.now.listed().into_iter().map(|p| p.1).filter(|p| *p != full).collect();
        if let Some(p) = pins.iter_mut().find(|p| **p == holder) {
            *p = full;
        }
        self.now.put_list(&pins);
        Ok(says.join(" "))
    }

    /// A pin that has a function and may be changed.
    fn open_pin(&self, pin: &str) -> Result<(String, Pin), Refused> {
        let full = self.full(pin)?;
        let p = self.row(&full);
        if let Some(why) = p.fixed {
            return Err(format!("{pin} stays as it is: {why}").into());
        }
        if p.signal.is_empty() {
            return Err(format!("{pin} is not used: give it a function first").into());
        }
        Ok((full, p))
    }

    fn put(&mut self, full: &str, key: &str, value: &str) {
        self.step();
        self.now.set(&format!("{full}.{key}"), value);
        self.now.name_in(&format!("{full}.GPIOParameters"), key);
    }

    /// The name of a pin, which the C code gets too. Empty takes it away.
    pub fn set_label(&mut self, pin: &str, label: &str) -> Result<(), Refused> {
        let (full, p) = self.open_pin(pin)?;
        let label = label.trim();
        if p.label == label {
            return Ok(());
        }
        if label.is_empty() {
            self.step();
            let (key, list) = (format!("{full}.GPIO_Label"), format!("{full}.GPIOParameters"));
            self.now.remove(|k| k == key);
            let rest: Vec<String> = self.now.get(&list).unwrap_or_default().split(',').filter(|n| !n.is_empty() && *n != "GPIO_Label").map(String::from).collect();
            if rest.is_empty() { self.now.remove(|k| k == list) } else { self.now.set(&list, &rest.join(",")) }
            return Ok(());
        }
        let code = label.split('[').next().unwrap_or_default().trim();
        let good = code.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_') && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !good || label.len() > 80 || !label.bytes().all(|b| (b' '..=b'~').contains(&b)) {
            return Err("A name has letters, digits and _, and does not begin with a digit. A remark can follow in brackets: LED [green]".to_string().into());
        }
        if let Some(o) = self.pins().into_iter().find(|o| o.name != p.name && !o.label.is_empty() && init_ioc::name(&o.label) == init_ioc::name(label)) {
            return Err(format!("{} has the name {code} already", o.name).into());
        }
        self.put(&full, "GPIO_Label", label);
        Ok(())
    }

    pub fn set_pull(&mut self, pin: &str, pull: Pull) -> Result<(), Refused> {
        let (full, p) = self.open_pin(pin)?;
        match p.pull {
            None => return Err(format!("{pin}: a pull is set here for an input or an output").into()),
            Some(now) if now == pull => return Ok(()),
            _ => {}
        }
        self.put(&full, "GPIO_PuPd", match pull {
            Pull::None => "GPIO_NOPULL",
            Pull::Up => "GPIO_PULLUP",
            Pull::Down => "GPIO_PULLDOWN",
        });
        Ok(())
    }

    pub fn set_start(&mut self, pin: &str, high: bool) -> Result<(), Refused> {
        let (full, p) = self.open_pin(pin)?;
        match p.start {
            None => return Err(format!("{pin}: only an output has a level to start with").into()),
            Some(now) if now == high => return Ok(()),
            _ => {}
        }
        self.put(&full, "PinState", if high { "GPIO_PIN_SET" } else { "GPIO_PIN_RESET" });
        Ok(())
    }

    // ---- the clocks

    fn rcc(&self, key: &str) -> Option<String> {
        self.now.get(&format!("RCC.{key}"))
    }

    fn hertz(&self, key: &str) -> Option<u64> {
        self.rcc(key).and_then(|v| field::fixed(&v, 0).ok()).and_then(|v| u64::try_from(v).ok()).filter(|v| *v > 0)
    }

    /// The most of sysclk, APB1 and APB2 in MHz. An error says why the clocks of this project are only shown.
    pub fn limits(&self) -> Result<[u32; 3], String> {
        let most = init_ioc::CHIPS.iter().find(|x| self.chip.starts_with(x.0)).map(|x| x.1).ok_or_else(|| format!("Kernel does not have the clock limits of {}. It sets the clocks of an STM32F401, F405, F407, F415 or F417", self.part))?;
        match self.now.get("PCC.Vdd").and_then(|v| v.parse::<f64>().ok()) {
            Some(v) if v < 2.7 => Err(format!("The chip runs at {v} V. Kernel has the clock limits for 2.7 V and more")),
            _ => Ok(most),
        }
    }

    /// The frequencies as they stand in the file, for a chip whose clocks are only shown.
    pub fn stated(&self) -> Vec<(&'static str, u64)> {
        [("System clock", "SYSCLKFreq_VALUE"), ("HCLK", "HCLKFreq_Value"), ("APB1", "APB1Freq_Value"), ("APB2", "APB2Freq_Value")].iter().filter_map(|(n, k)| Some((*n, self.hertz(k)?))).collect()
    }

    /// The choices that the file has. A divider that it leaves out is worked out from two frequencies, when they are there.
    pub fn clock(&self) -> Result<Clock, String> {
        self.limits()?;
        let source = match self.rcc("SYSCLKSource").as_deref() {
            None | Some("RCC_SYSCLKSOURCE_HSI") => Source::Hsi,
            Some("RCC_SYSCLKSOURCE_HSE") => Source::Hse,
            Some("RCC_SYSCLKSOURCE_PLLCLK") => Source::Pll,
            Some(x) => return Err(format!("The source of the system clock is {x}, which Kernel does not know")),
        };
        let pll_hse = match self.rcc("PLLSourceVirtual").as_deref() {
            None | Some("RCC_PLLSOURCE_HSI") => false,
            Some("RCC_PLLSOURCE_HSE") => true,
            Some(x) => return Err(format!("The source of the PLL is {x}, which Kernel does not know")),
        };
        let hse = self.hertz("HSE_VALUE");
        let divider = |k: &str, above: Option<u64>, below: Option<u64>| {
            // "7", "RCC_PLLP_DIV4", "RCC_HCLK_DIV2"
            let said = self.rcc(k).and_then(|v| v.rsplit("DIV").next().and_then(|n| n.parse::<u32>().ok()));
            said.or_else(|| above.zip(below).filter(|(a, b)| a % b == 0).and_then(|(a, b)| u32::try_from(a / b).ok()))
        };
        let (vco_in, vco, sys, hclk) = (self.hertz("VCOInputFreq_Value"), self.hertz("VCOOutputFreq_Value"), self.hertz("SYSCLKFreq_VALUE"), self.hertz("HCLKFreq_Value"));
        Ok(Clock {
            source,
            pll_hse,
            hse,
            m: divider("PLLM", if pll_hse { hse } else { Some(HSI) }, vco_in),
            n: divider("PLLN", vco, vco_in),
            p: divider("PLLP", vco, self.hertz("PLLCLKFreq_Value")),
            q: divider("PLLQ", vco, self.hertz("48MHZClocksFreq_Value")),
            ahb: divider("AHBCLKDivider", sys, hclk),
            apb1: divider("APB1CLKDivider", hclk, self.hertz("APB1Freq_Value")),
            apb2: divider("APB2CLKDivider", hclk, self.hertz("APB2Freq_Value")),
        })
    }

    /// Everything that speaks against these choices for this chip and this project. Empty: they can be taken.
    pub fn broken(&self, k: &Clock) -> Vec<String> {
        let most = match self.limits() {
            Ok(m) => m,
            Err(e) => return vec![e],
        };
        let r = match rates(k) {
            Ok(r) => r,
            Err(e) => return vec![e],
        };
        let mut bad = vec![];
        let crystal = from_crystal(k);
        if crystal && !self.now.listed().iter().any(|p| self.now.signal(&p.1) == "RCC_OSC_IN") {
            bad.push("No pin of this project has the crystal (RCC_OSC_IN). Switch it on in STM32CubeMX first".to_string());
        }
        if k.source == Source::Pll {
            let from = k.hse.filter(|_| k.pll_hse).map_or_else(|| "hsi".to_string(), |f| format!("hse={f}Hz"));
            let all = [("pllm", k.m), ("plln", k.n), ("pllp", k.p), ("pllq", k.q), ("ahb", k.ahb), ("apb1", k.apb1), ("apb2", k.apb2)];
            match all.iter().find(|x| x.1.is_none()) {
                Some((n, _)) => bad.push(format!("{n} is not set")),
                // The wait states of the flash are worked out by who makes the code, so they are no matter here.
                None => match init_code::broken(&format!("{from} {} latency=15", all.map(|(n, v)| format!("{n}={}", v.unwrap_or_default())).join(" ")), most) {
                    Ok(b) => bad.extend(b),
                    Err(e) => bad.push(e),
                },
            }
            if self.has_usb() && r.q.is_some_and(|q| q != 48_000_000) {
                bad.push(format!("USB needs 48 MHz from the output Q of the PLL, and gets {}", mhz(r.q.unwrap_or_default())));
            }
            return bad;
        }
        if crystal && !k.hse.is_some_and(|f| init_code::CRYSTAL.contains(&(i128::from(f) * 1000))) {
            bad.push("a crystal has 4 to 26 MHz".into());
        }
        if !k.ahb.is_some_and(|n| init_code::AHB.contains(&n)) || ![k.apb1, k.apb2].iter().all(|d| d.is_some_and(|n| init_code::APB.contains(&n))) {
            bad.push("That is not a divider which the chip has".into());
        }
        for (name, v, most) in [("sysclk", r.sysclk, most[0]), ("apb1", r.apb1, most[1]), ("apb2", r.apb2, most[2])] {
            if v > u64::from(most) * 1_000_000 {
                bad.push(format!("{name} is {}, at most {most} MHz is allowed", mhz(v)));
            }
        }
        if let Some(q) = output_q(k).filter(|q| self.has_usb() && *q != 48_000_000_000) {
            bad.push(format!("USB needs 48 MHz from the output Q of the PLL, and gets {}. To set it, choose the PLL as the source of the system clock, and after that the other source again", field::show_mhz(q)));
        }
        bad
    }

    /// What could not be held against the limits, because the file does not say enough.
    pub fn unchecked(&self, k: &Clock) -> Option<String> {
        (k.source != Source::Pll && self.has_usb() && output_q(k).is_none()).then(|| "USB is not checked: it needs 48 MHz from the output Q of the PLL, and the file does not have every number of the PLL.".to_string())
    }

    /// USB is on pins of this project. On these chips the output Q of the PLL feeds it, whatever the system clock runs from.
    fn has_usb(&self) -> bool {
        self.now.listed().iter().any(|p| self.now.signal(&p.1).starts_with("USB_OTG_FS"))
    }

    /// Takes the choices, and writes the frequencies that follow from them. The answer names what is left to STM32CubeMX.
    pub fn set_clock(&mut self, k: &Clock) -> Result<String, Refused> {
        let was = self.clock()?;
        if was == *k {
            return Ok(String::new());
        }
        if k.source != Source::Pll {
            // Nothing holds these against the limits while the system clock runs from elsewhere.
            let all = [("pll", was.pll_hse != k.pll_hse), ("pllm", was.m != k.m), ("plln", was.n != k.n), ("pllp", was.p != k.p), ("pllq", was.q != k.q)];
            let new: Vec<&str> = all.iter().filter(|x| x.1).map(|x| x.0).collect();
            if !new.is_empty() {
                return Err(format!("{}: the PLL is checked and set only when the system clock runs from it. Set it with sysclk=pll first, and after that choose the other source again", new.join(", ")).into());
            }
        }
        if was.hse != k.hse && !from_crystal(k) {
            // The same holds for the crystal. When it feeds the PLL, only the PLL as the source holds it against the PLL too.
            return Err(format!("hse: the crystal is checked and set only when the system clock runs from it, also through the PLL. Set it with sysclk={} first, and after that choose the other source again", if k.pll_hse { "pll" } else { "hse" }).into());
        }
        let bad = self.broken(k);
        if !bad.is_empty() {
            return Err(bad.join(". ").into());
        }
        let r = rates(k)?;
        self.step();
        let mut puts: Vec<(&str, String)> = vec![];
        if was.source != k.source {
            puts.push(("SYSCLKSource", format!("RCC_SYSCLKSOURCE_{}", match k.source { Source::Hsi => "HSI", Source::Hse => "HSE", Source::Pll => "PLLCLK" })));
        }
        if was.pll_hse != k.pll_hse {
            puts.push(("PLLSourceVirtual", format!("RCC_PLLSOURCE_{}", if k.pll_hse { "HSE" } else { "HSI" })));
        }
        let mut put = |key: &'static str, before: &str, was: Option<u64>, now: Option<u64>| {
            if let Some(n) = now.filter(|_| was != now) {
                puts.push((key, format!("{before}{n}")));
            }
        };
        put("HSE_VALUE", "", was.hse, k.hse);
        for (key, before, was, now) in [("PLLM", "", was.m, k.m), ("PLLN", "", was.n, k.n), ("PLLP", "RCC_PLLP_DIV", was.p, k.p), ("PLLQ", "", was.q, k.q), ("AHBCLKDivider", "RCC_SYSCLK_DIV", was.ahb, k.ahb), ("APB1CLKDivider", "RCC_HCLK_DIV", was.apb1, k.apb1), ("APB2CLKDivider", "RCC_HCLK_DIV", was.apb2, k.apb2)] {
            put(key, before, was.map(u64::from), now.map(u64::from));
        }
        for (key, v) in [("SYSCLKFreq_VALUE", r.sysclk), ("HCLKFreq_Value", r.hclk), ("APB1Freq_Value", r.apb1), ("APB2Freq_Value", r.apb2)] {
            puts.push((key, v.to_string()));
        }
        // These are there only in some files, and say the same as one of the others.
        let mut same: Vec<(&str, u64)> = vec![("AHBFreq_Value", r.hclk), ("FCLKCortexFreq_Value", r.hclk)];
        if let (Some([input, vco, p]), Some(q)) = (r.pll, r.q) {
            puts.push(("PLLCLKFreq_Value", p.to_string()));
            same.extend([("VCOInputFreq_Value", input), ("VCOOutputFreq_Value", vco), ("PLLQCLKFreq_Value", q), ("48MHZClocksFreq_Value", q)]);
        }
        let there: Vec<(&str, u64)> = same.iter().copied().filter(|(key, _)| self.rcc(key).is_some()).collect();
        puts.extend(there.into_iter().map(|(key, v)| (key, v.to_string())));
        for (key, v) in &puts {
            let new = self.rcc(key).is_none();
            self.now.set(&format!("RCC.{key}"), v);
            if new && self.rcc("IPParameters").is_some() {
                self.now.name_in("RCC.IPParameters", key);
            }
        }
        if self.rcc("IPParameters").is_none() {
            let all: Vec<String> = self.now.all().filter_map(|(k, _)| k.strip_prefix("RCC.").map(String::from)).collect();
            self.now.set("RCC.IPParameters", &all.join(","));
        }
        let left: Vec<String> = self.now.all().filter_map(|(k, _)| k.strip_prefix("RCC.").map(String::from)).filter(|n| (n.contains("Freq_V") || n.starts_with("FLatency") || n.starts_with("PWR_")) && !puts.iter().any(|p| p.0 == n)).collect();
        let mut says: Vec<String> = self.unchecked(k).into_iter().collect();
        if !left.is_empty() {
            says.push(format!("Not changed, and for STM32CubeMX to work out again: {}.", left.join(", ")));
        }
        Ok(says.join(" "))
    }

    // ---- the file

    pub fn is_changed(&self) -> bool {
        self.now.text() != self.disk
    }

    /// The lines that a save takes away and puts in, each with - or + before it.
    pub fn changes(&self) -> Vec<String> {
        let now = self.now.text();
        let d = similar::TextDiff::from_lines(self.disk.as_str(), now.as_str());
        d.iter_all_changes().filter_map(|c| match c.tag() {
            similar::ChangeTag::Equal => None,
            similar::ChangeTag::Delete => Some(format!("-{}", c.value().trim_end())),
            similar::ChangeTag::Insert => Some(format!("+{}", c.value().trim_end())),
        }).collect()
    }

    /// Writes the file. Another program that changed it in the meantime is not written over.
    pub fn save(&mut self) -> Result<(), String> {
        let name = field::name_of(&self.path.to_string_lossy());
        if self.path.is_symlink() {
            return Err(format!("{name} is a link, and is not written through"));
        }
        if field::read_text(&self.path.to_string_lossy())? != self.disk {
            return Err(format!("{name} was changed by another program. Nothing was written: read it again, and set your changes once more"));
        }
        let text = self.now.text();
        project::write_whole(&self.path, text.as_bytes()).map_err(|e| format!("{name} was not written: {e}"))?;
        self.disk = text;
        Ok(())
    }
}

/// The function that a word stands for.
fn target(word: &str) -> String {
    match word {
        "free" => String::new(),
        "input" => "GPIO_Input".into(),
        "output" => "GPIO_Output".into(),
        "analog" => "GPIO_Analog".into(),
        s => s.to_string(),
    }
}

/// The frequencies that follow. Each has to be a whole number of hertz: the file could not hold it exactly.
pub fn rates(k: &Clock) -> Result<Rates, String> {
    let set = |v: Option<u32>, name: &str| v.filter(|n| *n > 0).map(u64::from).ok_or_else(|| format!("{name} is not set"));
    let part = |a: u64, by: u64, name: &str| if a.is_multiple_of(by) { Ok(a / by) } else { Err(format!("{name}: {} / {by} is not a whole number of hertz", mhz(a))) };
    let crystal = || k.hse.filter(|f| (1..=1_000_000_000).contains(f)).ok_or("The frequency of the crystal is not set");
    let (sysclk, pll, q) = match k.source {
        Source::Hsi => (HSI, None, None),
        Source::Hse => (crystal()?, None, None),
        Source::Pll => {
            let input = part(if k.pll_hse { crystal()? } else { HSI }, set(k.m, "pllm")?, "The input of the PLL")?;
            let vco = input.checked_mul(set(k.n, "plln")?).ok_or("plln is too large")?;
            let p = part(vco, set(k.p, "pllp")?, "The output P of the PLL")?;
            let q = k.q.map(|_| part(vco, set(k.q, "pllq")?, "The output Q of the PLL")).transpose()?;
            (p, Some([input, vco, p]), q)
        }
    };
    let hclk = part(sysclk, set(k.ahb, "ahb")?, "HCLK")?;
    Ok(Rates { sysclk, hclk, apb1: part(hclk, set(k.apb1, "apb1")?, "APB1")?, apb2: part(hclk, set(k.apb2, "apb2")?, "APB2")?, pll, q })
}

/// Whether the system clock runs from the crystal, by itself or through the PLL.
fn from_crystal(k: &Clock) -> bool {
    k.source == Source::Hse || k.source == Source::Pll && k.pll_hse
}

/// The output Q of the PLL in millihertz, also when the system clock does not run from the PLL. None: a number of it is not set.
fn output_q(k: &Clock) -> Option<i128> {
    let from = i128::from(if k.pll_hse { k.hse? } else { HSI });
    let (n, by) = (i128::from(k.n?), i128::from(k.m?) * i128::from(k.q?));
    (by > 0).then(|| from * 1000 * n / by)
}

pub fn mhz(hertz: u64) -> String {
    field::show_mhz(i128::from(hertz) * 1000)
}

/// A frequency as a person types it, in hertz.
pub fn hertz(text: &str) -> Result<u64, String> {
    let v = field::freq(text)?;
    if v <= 0 || v % 1000 != 0 {
        return Err(format!("{text} is not a whole number of hertz above zero"));
    }
    u64::try_from(v / 1000).map_err(|_| format!("{text} is too large"))
}

// ---- the command line

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["set", "move", "label", "pull", "start", "clock", "repo"], &["print"], USAGE)?;
    let path = PathBuf::from(&o.files(1, USAGE)?[0]);
    let beside = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut s = open(&path, o.one("repo")?.map_or(beside, Path::new))?;
    let pairs = |name: &str| o.many(name).into_iter().map(|w| w.split_once('=').map(|(a, b)| (a.to_string(), b.to_string())).ok_or_else(|| format!("--{name} {w}: write PA5=VALUE"))).collect::<Result<Vec<_>, _>>();
    let (sets, moves, labels, pulls, starts, clocks) = (pairs("set")?, pairs("move")?, pairs("label")?, pairs("pull")?, pairs("start")?, pairs("clock")?);
    if [&sets, &moves, &labels, &pulls, &starts, &clocks].iter().all(|v| v.is_empty()) {
        return Ok((list(&s), 0));
    }
    let pulls = pulls.into_iter().map(|(p, v)| Ok((p, match v.as_str() { "up" => Pull::Up, "down" => Pull::Down, "none" => Pull::None, x => return Err(format!("--pull {x}: up, down or none")) }))).collect::<Result<Vec<_>, String>>()?;
    let starts = starts.into_iter().map(|(p, v)| Ok((p, match v.as_str() { "1" => true, "0" => false, x => return Err(format!("--start {x}: 0 or 1")) }))).collect::<Result<Vec<_>, String>>()?;
    let mut says = vec![];
    let mut all = || -> Result<(), Refused> {
        // Pins are given free first, so that what they had can go to another one in the same call.
        let (free, set): (Vec<_>, Vec<_>) = sets.iter().partition(|x| x.1 == "free");
        for (p, v) in free.into_iter().chain(set) {
            says.push(s.set(p, v)?);
        }
        for (p, v) in &moves {
            says.push(s.move_here(p, v)?);
        }
        for (p, v) in &labels {
            s.set_label(p, v)?;
        }
        for (p, v) in &pulls {
            s.set_pull(p, *v)?;
        }
        for (p, v) in &starts {
            s.set_start(p, *v)?;
        }
        if !clocks.is_empty() {
            let mut k = s.clock()?;
            for (key, v) in &clocks {
                choose(&mut k, key, v)?;
            }
            says.push(s.set_clock(&k)?);
        }
        Ok(())
    };
    if let Err(e) = all() {
        return Ok((format!("REFUSED     {}\nNothing was written\n", e.why), 3));
    }
    let mut t = String::new();
    for n in says.iter().filter(|n| !n.is_empty()) {
        t += &format!("Note: {n}\n");
    }
    for l in s.changes() {
        t += &format!("{l}\n");
    }
    if !s.is_changed() {
        t += "Nothing to change\n";
    } else if o.flag("print") {
        t += "Nothing was written\n";
    } else {
        s.save()?;
        t += &format!("Saved {}. Make the code again in STM32CubeMX\n", path.display());
    }
    Ok((t, 0))
}

/// One choice of the clock tree by its word, as `--clock` and the boxes of the window have it. An empty number is not set.
pub fn choose(k: &mut Clock, key: &str, v: &str) -> Result<(), String> {
    let source = |v: &str| match v {
        "hsi" => Ok(Source::Hsi),
        "hse" => Ok(Source::Hse),
        "pll" => Ok(Source::Pll),
        x => Err(format!("{x}: hsi, hse or pll")),
    };
    let number = || if v.is_empty() { Ok(None) } else { v.parse::<u32>().map(Some).map_err(|_| format!("{key}={v} is not a whole number")) };
    match key {
        "sysclk" => k.source = source(v)?,
        "pll" => k.pll_hse = match source(v)? { Source::Hse => true, Source::Hsi => false, Source::Pll => return Err("pll=pll: hsi or hse".into()) },
        "hse" => k.hse = if v.is_empty() { None } else { Some(hertz(v)?) },
        "pllm" => k.m = number()?,
        "plln" => k.n = number()?,
        "pllp" => k.p = number()?,
        "pllq" => k.q = number()?,
        "ahb" => k.ahb = number()?,
        "apb1" => k.apb1 = number()?,
        "apb2" => k.apb2 = number()?,
        x => return Err(format!("--clock {x} is not known")),
    }
    Ok(())
}

fn list(s: &Setup) -> String {
    let mut t = format!("{}\n{}\n", s.part, s.source());
    for l in &s.left {
        t += &format!("Not used: {l}\n");
    }
    for p in s.pins() {
        let can: Vec<String> = s.choices(&p.name).into_iter().skip(4).map(|c| c.word).filter(|w| *w != p.signal).collect();
        let what = if p.signal.is_empty() { words("") } else { p.signal.clone() };
        t += &format!("{:<5} {what:<20} {}{}{}\n", p.name, p.label, if p.fixed.is_some() { " (stays as it is)" } else { "" }, if can.is_empty() { String::new() } else { format!(" can be: {}", can.join(" ")) });
    }
    match s.clock().and_then(|k| rates(&k).map(|r| (k, r))) {
        Ok((k, r)) => {
            t += &format!("sysclk {}, HCLK {}, APB1 {}, APB2 {}{}\n", mhz(r.sysclk), mhz(r.hclk), mhz(r.apb1), mhz(r.apb2), r.q.map_or(String::new(), |q| format!(", the output Q of the PLL {}", mhz(q))));
            for b in s.broken(&k) {
                t += &format!("Now wrong: {b}\n");
            }
            if let Some(n) = s.unchecked(&k) {
                t += &format!("{n}\n");
            }
        }
        Err(e) => {
            t += &format!("Clocks: {e}\n");
            for (n, v) in s.stated() {
                t += &format!("{n} {}, as the file says\n", mhz(v));
            }
        }
    }
    t
}
