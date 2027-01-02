//! The page **Pins and clocks** of a project of STM32CubeMX: what each pin of the chip does, a different function for it, and the
//! main choices of the clock tree with the frequencies that follow. `kernel::pin_config` reads, checks and writes the file.

use std::path::PathBuf;

use gpui::{AnyElement, Context, Div, Entity, FontWeight, PathPromptOptions, Role, SharedString, div, prelude::*, px, relative};
use kernel::pin_config::{self, Clock, Pin, Pull, Refused, Setup, Source, mhz};
use quarter_kit::input::{Input, InputEvent};
use quarter_kit::pieces::{chip, field};
use quarter_kit::{FollowsFocus, Kind, button, c, icon, message, small_title};

use crate::state::{Kernel, Project, Tab};

/// The numbers of the clock tree: the word that `pin_config::choose` takes, and what stands before the box.
const NUMBERS: [(&str, &str); 8] = [("hse", "Crystal"), ("pllm", "PLL, divide by M"), ("plln", "PLL, times N"), ("pllp", "PLL, divide by P"), ("pllq", "PLL, divide by Q"), ("ahb", "HCLK, divide by"), ("apb1", "APB1, divide by"), ("apb2", "APB2, divide by")];

/// The last answer of the page.
pub enum Said {
    Good(String),
    Refused(String),
    /// The function is on a different pin, and can be taken from there: this pin, and the function.
    Taken(String, String, String),
}

pub struct PinPage {
    /// The project files, from the top folder.
    pub files: Vec<String>,
    pub file: String,
    /// Nothing while it is read. An error says why it cannot be shown.
    pub setup: Option<Result<Setup, String>>,
    pub picked: Option<String>,
    pub said: Option<Said>,
    pub label: Entity<Input>,
    pub source: Source,
    pub pll_hse: bool,
    pub numbers: Vec<Entity<Input>>,
}

impl PinPage {
    pub fn is_changed(&self) -> bool {
        matches!(&self.setup, Some(Ok(s)) if s.is_changed())
    }

    pub fn inputs(&self) -> impl Iterator<Item = &Entity<Input>> {
        self.numbers.iter().chain([&self.label])
    }

    /// Whether the box of this number is shown: only what the chosen source uses.
    fn shows(&self, key: &str) -> bool {
        let pll = self.source == Source::Pll;
        if key == "hse" { self.source == Source::Hse || pll && self.pll_hse } else { pll || !key.starts_with("pll") }
    }

    /// The clock choices as they stand in the boxes. What is not shown keeps the value of the file.
    pub fn draft(&self, cx: &gpui::App) -> Result<Clock, String> {
        let Some(Ok(s)) = &self.setup else { return Err(String::new()) };
        let mut k = s.clock()?;
        k.source = self.source;
        if k.source == Source::Pll {
            k.pll_hse = self.pll_hse;
        }
        for ((key, _), i) in NUMBERS.iter().zip(&self.numbers).filter(|((key, _), _)| self.shows(key)) {
            pin_config::choose(&mut k, key, i.read(cx).text().trim())?;
        }
        Ok(k)
    }
}

impl Kernel {
    /// Opens the page on a project file. Without a name it is the one shown before, or the first.
    pub fn open_pins(&mut self, file: Option<String>, cx: &mut Context<Self>) {
        let theme = self.theme.clone();
        let Some(p) = &mut self.project else { return };
        let files = p.overview.as_ref().map(|o| o.iocs.clone()).unwrap_or_default();
        let Some(file) = file.or_else(|| p.pins.as_ref().map(|x| x.file.clone())).or_else(|| files.first().cloned()) else {
            self.tell("This project has no .ioc file.", Some("Pins and clocks are set in the project file of STM32CubeMX.".into()));
            return cx.notify();
        };
        if let Some(x) = p.pins.as_ref().filter(|x| x.is_changed()) {
            if x.file == file {
                p.tab = Tab::Pins;
            } else {
                let name = x.file.clone();
                self.tell(&format!("{name} has changes that are not saved."), Some("Save them or take them back first.".into()));
            }
            return cx.notify();
        }
        p.tab = Tab::Pins;
        if !p.pins.as_ref().is_some_and(|x| x.file == file) {
            let label = cx.new(|cx| Input::new("LED", theme.clone(), cx));
            let numbers: Vec<_> = NUMBERS.iter().map(|(key, _)| cx.new(|cx| Input::new(if *key == "hse" { "8 MHz" } else { "Not set" }, theme.clone(), cx))).collect();
            cx.subscribe(&label, |k: &mut Self, _, e, cx| match e {
                InputEvent::Enter { .. } => k.name_pin(cx),
                _ => cx.notify(),
            })
            .detach();
            for i in &numbers {
                cx.subscribe(i, |k: &mut Self, _, e, cx| match e {
                    InputEvent::Enter { .. } => k.use_clock(cx),
                    _ => cx.notify(),
                })
                .detach();
            }
            p.pins = Some(PinPage { files, file, setup: None, picked: None, said: None, label, source: Source::Hsi, pll_hse: false, numbers });
        }
        self.read_pins(cx);
        cx.notify();
    }

    /// Reads the file from the disk. What was changed here and not saved is gone.
    pub fn read_pins(&mut self, cx: &mut Context<Self>) {
        let Some((root, file)) = self.project.as_ref().and_then(|p| Some((p.root.clone(), p.pins.as_ref()?.file.clone()))) else { return };
        let (dir, name) = (root.clone(), file.clone());
        self.ask(cx, move || pin_config::open(&dir.join(&name), &dir), move |k, out, cx| {
            let Some(x) = k.project.as_mut().filter(|p| p.root == root).and_then(|p| p.pins.as_mut()).filter(|x| x.file == file) else { return };
            // A press that came while it was read counts.
            if x.is_changed() {
                return;
            }
            x.setup = Some(out);
            k.show_pins(cx);
        });
    }

    /// Kernel is in front again: STM32CubeMX may have saved the file.
    pub fn pins_again(&mut self, cx: &mut Context<Self>) {
        if self.project.as_ref().and_then(|p| p.pins.as_ref()).is_some_and(|x| !x.is_changed()) {
            self.read_pins(cx);
        }
    }

    /// Puts the pin that is picked and the clocks of the file into the boxes.
    fn show_pins(&mut self, cx: &mut Context<Self>) {
        self.show_label(cx);
        let Some(x) = self.pin_page() else { return };
        let Some(Ok(k)) = x.setup.as_ref().and_then(|s| s.as_ref().ok()).map(Setup::clock) else { return };
        (x.source, x.pll_hse) = (k.source, k.pll_hse);
        let of = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
        let texts = [k.hse.map(mhz).unwrap_or_default(), of(k.m), of(k.n), of(k.p), of(k.q), of(k.ahb), of(k.apb1), of(k.apb2)];
        for (i, text) in x.numbers.clone().into_iter().zip(texts) {
            i.update(cx, |i, cx| i.set(&text, cx));
        }
        cx.notify();
    }

    fn show_label(&mut self, cx: &mut Context<Self>) {
        let Some(x) = self.pin_page() else { return };
        let Some(Ok(s)) = &x.setup else { return };
        let pin = x.picked.as_ref().and_then(|p| s.pin(p));
        x.picked = pin.as_ref().map(|p| p.name.clone());
        let (label, text) = (x.label.clone(), pin.map(|p| p.label).unwrap_or_default());
        label.update(cx, |i, cx| i.set(&text, cx));
        cx.notify();
    }

    pub fn pin_page(&mut self) -> Option<&mut PinPage> {
        self.project.as_mut()?.pins.as_mut()
    }

    pub fn pick_pin(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(x) = self.pin_page() {
            (x.picked, x.said) = (Some(name.to_string()), None);
        }
        self.show_label(cx);
    }

    /// One change to the pin that is picked. What is refused is said on the page, and nothing changes.
    fn change_pin(&mut self, wanted: &str, cx: &mut Context<Self>, work: impl FnOnce(&mut Setup, &str) -> Result<String, Refused>) {
        let Some(x) = self.pin_page() else { return };
        let (Some(Ok(s)), Some(pin)) = (&mut x.setup, x.picked.clone()) else { return };
        x.said = match work(s, &pin) {
            Ok(t) => (!t.is_empty()).then_some(Said::Good(t)),
            Err(Refused { why, holder: Some(_) }) => Some(Said::Taken(why, pin, wanted.to_string())),
            Err(e) => Some(Said::Refused(e.why)),
        };
        self.show_label(cx);
    }

    pub fn set_pin(&mut self, word: &str, cx: &mut Context<Self>) {
        self.change_pin(word, cx, |s, pin| s.set(pin, word));
    }

    pub fn take_function(&mut self, signal: &str, cx: &mut Context<Self>) {
        self.change_pin(signal, cx, |s, pin| s.move_here(pin, signal));
    }

    pub fn name_pin(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.pin_page().map(|x| x.label.clone()).map(|i| i.read(cx).text().to_string()) else { return };
        self.change_pin("", cx, |s, pin| s.set_label(pin, &text).map(|()| String::new()));
        // What was refused stays in the box, to be mended.
        if let Some(i) = self.pin_page().filter(|x| matches!(x.said, Some(Said::Refused(_)))).map(|x| x.label.clone()) {
            i.update(cx, |i, cx| i.set(&text, cx));
        }
    }

    pub fn use_clock(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.project.as_ref().and_then(|p| p.pins.as_ref()).map(|x| x.draft(cx)) else { return };
        let Some(x) = self.pin_page() else { return };
        let Some(Ok(s)) = &mut x.setup else { return };
        x.said = match draft.map_err(Refused::from).and_then(|k| s.set_clock(&k)) {
            Ok(t) => {
                x.said = (!t.is_empty()).then_some(Said::Good(t));
                return self.show_pins(cx);
            }
            Err(e) => Some(Said::Refused(e.why)),
        };
        cx.notify();
    }

    pub fn undo_pins(&mut self, cx: &mut Context<Self>) {
        if let Some(x) = self.pin_page() {
            if let Some(Ok(s)) = &mut x.setup {
                s.undo();
            }
            x.said = None;
        }
        self.show_pins(cx);
    }

    pub fn save_pins(&mut self, cx: &mut Context<Self>) {
        let Some(x) = self.pin_page().filter(|x| x.is_changed()) else { return };
        let name = x.file.clone();
        let Some(Ok(s)) = &mut x.setup else { return };
        let done = s.save();
        let good = done.is_ok();
        x.said = Some(match done {
            Ok(()) => Said::Good(format!("Saved {name}. Generate the code again in STM32CubeMX, or with kernel-cli init-code.")),
            Err(e) => Said::Refused(e),
        });
        self.say(if good { format!("Saved {name}.") } else { format!("{name} was not saved.") }, good);
        if good {
            self.after_save(cx);
        }
        cx.notify();
    }

    /// Reads the file again, also when changes are not saved: then the second press means it.
    fn drop_pins(&mut self, cx: &mut Context<Self>) {
        if self.project.as_ref().and_then(|p| p.pins.as_ref()).is_some_and(PinPage::is_changed) && !self.sure.sure("drop pins") {
            self.tell("Pins and clocks have changes that are not saved.", Some("Press Drop changes again to read the file from the disk.".into()));
            return cx.notify();
        }
        if let Some(x) = self.pin_page() {
            (x.setup, x.said) = (None, None);
        }
        self.read_pins(cx);
        cx.notify();
    }

    fn close_pins(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        if p.pins.as_ref().is_some_and(PinPage::is_changed) && !self.sure.sure("pins") {
            self.tell("Pins and clocks have changes that are not saved.", Some("Save them, or press again to drop them.".into()));
        } else {
            p.pins = None;
            if p.tab == Tab::Pins {
                p.tab = Tab::Overview;
            }
        }
        cx.notify();
    }

    /// The pin file of the chip, from a folder of the person: it is copied beside the project file.
    fn ask_chip_file(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Copy into the project".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(from) = paths.into_iter().next() else { return };
            this.update(cx, |k, cx| k.take_chip_file(from, cx)).ok();
        })
        .detach();
    }

    pub fn take_chip_file(&mut self, from: PathBuf, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        let Some(x) = self.pin_page() else { return };
        let Some(Ok(s)) = &mut x.setup else { return };
        x.said = Some(match s.take_chip_file(&from, &root) {
            Ok(()) => Said::Good(format!("{}.xml is in the project now.", s.chip)),
            Err(e) => Said::Refused(e),
        });
        cx.notify();
    }

    // ---------- drawing

    pub fn pins_page(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let Some(x) = &p.pins else { return div().into_any_element() };
        let s = match &x.setup {
            None => return message(t, "sliders", "Reading pins and clocks", &[], None).into_any_element(),
            Some(Err(e)) => return message(t, "alert", "This file cannot be shown", std::slice::from_ref(e), Some(button(t, "pins-again", "Read again", Some("refresh-cw"), Kind::Quiet, cx.listener(|k, _, _, cx| k.read_pins(cx))).into_any_element())).into_any_element(),
            Some(Ok(s)) => s,
        };
        let changed = s.is_changed();
        let head = div().flex().flex_none().flex_wrap().items_center().gap_2().px_4().py_3()
            .child(
                div().flex().flex_col().flex_1().min_w(px(180.))
                    .child(div().truncate().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(s.part.clone()))
                    .child(div().truncate().text_size(px(12.)).text_color(c(t.ink_3)).child(x.file.clone())),
            )
            .when(!s.has_chip_file(), |d| d.child(button(t, "pins-chip", "Choose the pin file…", Some("folder-open"), Kind::Quiet, cx.listener(|k, _, _, cx| k.ask_chip_file(cx)))))
            .when(s.can_undo(), |d| d.child(button(t, "pins-undo", "Undo", Some("undo-2"), Kind::Quiet, cx.listener(|k, _, _, cx| k.undo_pins(cx))).debug_selector(|| "pins-undo".into())))
            .child(button(t, "pins-read", if changed { "Drop changes" } else { "Read again" }, Some("refresh-cw"), Kind::Quiet, cx.listener(|k, _, _, cx| k.drop_pins(cx))))
            .when(changed, |d| d.child(button(t, "pins-save", "Save", Some("save"), Kind::Primary, cx.listener(|k, _, _, cx| k.save_pins(cx))).debug_selector(|| "pins-save".into())));
        let others = (x.files.len() > 1).then(|| {
            div().flex().flex_none().flex_wrap().gap_2().px_4().pb_2().children(x.files.iter().map(|f| {
                let name = f.clone();
                chip(t, SharedString::from(format!("ioc {f}")), f.clone(), *f == x.file).on_click(cx.listener(move |k, _, _, cx| k.open_pins(Some(name.clone()), cx)))
            }))
        });
        let said = x.said.as_ref().map(|s| {
            let (words, bg, ink, seen) = match s {
                Said::Good(w) => (w, t.action_soft, t.ink, "pins-said"),
                Said::Refused(w) | Said::Taken(w, ..) => (w, t.removed_bg, t.removed_ink, "pins-refused"),
            };
            div().flex().flex_none().items_center().gap_3().mx_4().mb_2().px_3().py_2().rounded_lg().bg(c(bg)).text_color(c(ink)).debug_selector(move || seen.into())
                .child(div().flex_1().min_w_0().child(words.clone()))
                .children(match s {
                    Said::Taken(_, _, signal) => {
                        let signal = signal.clone();
                        Some(button(t, "pins-move", "Move it here", Some("arrow-right"), Kind::Quiet, cx.listener(move |k, _, _, cx| k.take_function(&signal, cx))).debug_selector(|| "pins-move".into()))
                    }
                    _ => None,
                })
        });
        let source = div().flex().flex_col().flex_none().gap_1().px_4().pb_2().text_size(px(12.)).text_color(c(t.ink_3)).child(s.source()).children(s.left.iter().map(|l| div().text_color(c(t.changed_ink)).child(format!("Not used: {l}"))));
        let rows: Vec<AnyElement> = s.pins().into_iter().enumerate().map(|(i, pin)| self.pin_row(i, &pin, x.picked.as_ref() == Some(&pin.name), cx)).collect();
        div().flex().flex_col().flex_1().min_h_0()
            .child(head)
            .children(others)
            .children(said)
            .child(source)
            .child(
                div().flex().flex_1().min_h_0()
                    .child(div().id("pins").role(Role::List).aria_label("Pins").flex().flex_col().flex_1().min_w_0().min_h_0().overflow_y_scroll().follows_focus().px_2().pb_4().children(rows))
                    .child(
                        div().id("pins-side").flex().flex_col().flex_none().w(relative(0.46)).min_h_0().overflow_y_scroll().follows_focus().gap_4().px_4().pb_4()
                            .child(self.pin_part(x, s, cx))
                            .child(self.clock_part(x, s, cx)),
                    ),
            )
            .into_any_element()
    }

    fn pin_row(&self, i: usize, pin: &Pin, on: bool, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let used = !pin.signal.is_empty();
        let what = pin_config::words(&pin.signal);
        let name = pin.name.clone();
        let seen = format!("pin {} {}", pin.name, if used { pin.signal.as_str() } else { "free" });
        quarter_kit::reach(t, div().id(("pin", i))).debug_selector(move || seen).role(Role::ListItem).aria_label(SharedString::from(format!("{} {what} {} {}", pin.name, pin.signal, pin.label)))
            .flex().flex_none().items_center().gap_3().h(px(28.)).px_2().rounded_md().cursor_pointer()
            .when(on, |d| d.bg(c(t.surface_selected)))
            .when(!on, |d| d.hover(|h| h.bg(c(t.surface_hover))))
            .child(div().flex_none().w(px(44.)).font_family(t.font_mono).font_weight(FontWeight::MEDIUM).child(pin.name.clone()))
            .child(div().flex_none().w(px(104.)).truncate().text_color(c(if used { t.ink } else { t.ink_3 })).child(what))
            .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(c(t.ink_3)).child(pin.signal.clone()))
            .child(div().flex_1().min_w_0().truncate().text_color(c(t.ink_2)).child(pin.label.clone()))
            .when(pin.fixed.is_some(), |d| d.child(icon("lock", 13., c(t.ink_3))))
            .on_click(cx.listener(move |k, _, _, cx| k.pick_pin(&name, cx)))
            .into_any_element()
    }

    /// The pin that is picked: its functions, its name, and what else it can have.
    fn pin_part(&self, x: &PinPage, s: &Setup, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let box_ = div().flex().flex_col().flex_none().gap_2();
        let Some(pin) = x.picked.as_ref().and_then(|p| s.pin(p)) else {
            return box_.child(small_title(t, "Pin")).child(div().text_color(c(t.ink_2)).child("Press a pin to change what it does."));
        };
        let box_ = box_.child(small_title(t, pin.name.clone()));
        if let Some(why) = pin.fixed {
            return box_.child(div().text_color(c(t.ink_2)).child(format!("{}. It stays as it is: {why}.", pin.signal)));
        }
        let now = if pin.signal.is_empty() { "free".to_string() } else { pin.signal.clone() };
        let functions = s.choices(&pin.name).into_iter().map(|f| {
            let on = f.word == now || matches!((f.word.as_str(), now.as_str()), ("input", "GPIO_Input") | ("output", "GPIO_Output") | ("analog", "GPIO_Analog"));
            let words = match f.word.as_str() {
                "free" => "Not used",
                "input" => "Input",
                "output" => "Output",
                "analog" => "Analog",
                w => w,
            };
            let (seen, word) = (format!("function {}", f.word), f.word.clone());
            chip(t, SharedString::from(seen.clone()), words.to_string(), on).debug_selector(move || seen)
                // It can still be pressed: the answer says why not.
                .when(f.refused.is_some(), |d| d.text_color(c(t.ink_3)))
                .on_click(cx.listener(move |k, _, _, cx| k.set_pin(&word, cx)))
        });
        let line = |title: &'static str| div().flex().items_center().gap_2().child(div().flex_none().w(px(84.)).text_color(c(t.ink_2)).child(title));
        box_.child(div().flex().flex_wrap().gap_1p5().children(functions))
            .when(!pin.signal.is_empty(), |d| {
                d.child(line("Name").child(field(t, x.label.clone(), "", false)).child(button(t, "pin-name", "Set", None, Kind::Quiet, cx.listener(|k, _, _, cx| k.name_pin(cx)))))
            })
            .children(pin.pull.map(|now| {
                line("Pull").children([(Pull::None, "None"), (Pull::Up, "Up"), (Pull::Down, "Down")].map(|(pull, words)| {
                    chip(t, SharedString::from(format!("pull {words}")), words, now == pull).on_click(cx.listener(move |k, _, _, cx| k.change_pin("", cx, |s, pin| s.set_pull(pin, pull).map(|()| String::new()))))
                }))
            }))
            .children(pin.start.map(|now| {
                line("Starts").children([(false, "Low"), (true, "High")].map(|(high, words)| {
                    chip(t, SharedString::from(format!("start {words}")), words, now == high).on_click(cx.listener(move |k, _, _, cx| k.change_pin("", cx, |s, pin| s.set_start(pin, high).map(|()| String::new()))))
                }))
            }))
    }

    /// The clock tree: its choices, and what comes out as they are typed.
    fn clock_part(&self, x: &PinPage, s: &Setup, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let line = |title: &str| div().flex().items_center().gap_2().child(div().flex_none().w(px(124.)).text_color(c(t.ink_2)).child(title.to_string()));
        let rate = |name: &str, v: u64| line(name).child(div().font_family(t.font_mono).debug_selector({ let seen = format!("rate {name} {}", mhz(v)); move || seen }).child(mhz(v)));
        let part = div().flex().flex_col().flex_none().gap_2().child(small_title(t, "Clocks"));
        let was = match s.clock() {
            Ok(k) => k,
            Err(e) => return part.child(div().text_color(c(t.ink_2)).child(format!("{e}."))).children(s.stated().into_iter().map(|(n, v)| rate(n, v))),
        };
        let pick = |id: &'static str, words: &'static str, on: bool, source: Option<Source>, hse: Option<bool>| {
            chip(t, id, words, on).on_click(cx.listener(move |k, _, _, cx| {
                if let Some(x) = k.pin_page() {
                    x.source = source.unwrap_or(x.source);
                    x.pll_hse = hse.unwrap_or(x.pll_hse);
                }
                cx.notify();
            }))
        };
        let pll = x.source == Source::Pll;
        let part = part
            .child(line("System clock").child(pick("clock-hsi", "Internal", x.source == Source::Hsi, Some(Source::Hsi), None)).child(pick("clock-hse", "Crystal", x.source == Source::Hse, Some(Source::Hse), None)).child(pick("clock-pll", "PLL", pll, Some(Source::Pll), None)))
            .when(pll, |d| d.child(line("PLL runs from").child(pick("pll-hsi", "Internal", !x.pll_hse, None, Some(false))).child(pick("pll-hse", "Crystal", x.pll_hse, None, Some(true)))))
            .children(NUMBERS.iter().zip(&x.numbers).filter(|((key, _), _)| x.shows(key)).map(|((_, words), i)| line(*words).child(field(t, i.clone(), "", false))));
        let bad = |words: Vec<String>| div().flex().flex_col().gap_1().text_color(c(t.removed_ink)).debug_selector(|| "clock-bad".into()).children(words);
        let draft = match x.draft(cx) {
            Ok(k) => k,
            Err(e) => return part.child(bad(vec![e])),
        };
        let part = match pin_config::rates(&draft) {
            Ok(r) => part.children([("System clock", r.sysclk), ("HCLK", r.hclk), ("APB1", r.apb1), ("APB2", r.apb2)].map(|(n, v)| rate(n, v))).children(r.q.map(|q| rate("PLL output Q", q))),
            Err(_) => part,
        };
        let broken = s.broken(&draft);
        let fine = broken.is_empty();
        let doubt = s.unchecked(&draft).map(|w| div().text_color(c(t.changed_ink)).debug_selector(|| "clock-doubt".into()).child(w));
        part.when(!fine, |d| d.child(bad(broken))).children(doubt).when(fine && draft != was, |d| d.child(div().flex().child(button(t, "clock-use", "Use these clocks", Some("check"), Kind::Primary, cx.listener(|k, _, _, cx| k.use_clock(cx))).debug_selector(|| "clock-use".into()))))
    }

    /// The tab of the page, beside Changes.
    pub fn pins_tab(&self, p: &Project, cx: &Context<Self>) -> Option<AnyElement> {
        let t = &self.theme;
        let x = p.pins.as_ref()?;
        Some(
            quarter_kit::tabs::tab(t, "tab-pins", "Pins and clocks", p.tab == Tab::Pins).child(icon("sliders", 15., c(t.ink_3))).child("Pins and clocks")
                .when(x.is_changed(), |d| d.child(quarter_kit::tabs::unsaved(t)))
                .child(quarter_kit::tabs::close(t, "tab-pins-close").on_click(cx.listener(|k, _, _, cx| {
                    cx.stop_propagation();
                    k.close_pins(cx);
                })))
                .on_click(cx.listener(|k, _, _, cx| k.open_pins(None, cx)))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filejobs::hands::*;
    use gpui::{TestAppContext, VisualTestContext};

    const NODE: &str = include_str!("../../kernel/examples/pins/node.ioc");
    const OTHER: &str = include_str!("../../kernel/examples/pins/bring-up.ioc");

    fn until(cx: &mut VisualTestContext, what: &str, mut is: impl FnMut(&mut VisualTestContext) -> bool) {
        cx.executor().allow_parking();
        for _ in 0..300 {
            cx.run_until_parked();
            if is(cx) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("never: {what}");
    }

    fn page<R>(k: &Entity<Kernel>, cx: &mut VisualTestContext, of: impl FnOnce(&PinPage) -> R) -> R {
        k.read_with(cx, |k, _| of(k.project.as_ref().unwrap().pins.as_ref().expect("the page is open")))
    }

    fn refused(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> String {
        page(k, cx, |x| match &x.said {
            Some(Said::Refused(w) | Said::Taken(w, ..)) => w.clone(),
            _ => String::new(),
        })
    }

    /// The example, from the overview to the saved file: a pin and the clocks are changed, what does not fit is refused, and every
    /// other line keeps its bytes.
    /// Driven: the page as it is drawn, its Save button, and the calls that the pins and the choices end in.
    #[gpui::test]
    fn a_person_changes_a_pin_and_the_clocks_and_saves(cx: &mut TestAppContext) {
        let dir = project("pins");
        std::fs::write(dir.join("node.ioc"), NODE).unwrap();
        std::fs::write(dir.join("bring-up.ioc"), OTHER).unwrap();
        let (k, cx) = open(cx, &dir);
        until(cx, "the overview offers the page", |cx| drawn(cx, "ov-pins"));
        k.update(cx, |k, cx| k.open_pins(Some("node.ioc".into()), cx));
        until(cx, "the pins are drawn", |cx| drawn(cx, "pin PA5 GPIO_Output"));
        assert!(drawn(cx, "pin PA2 USART2_TX") && drawn(cx, "pin PC6 free") && drawn(cx, "rate System clock 84 MHz") && !drawn(cx, "pins-save"));

        // PA2 has the serial line: it is not taken away by the way.
        k.update(cx, |k, cx| k.pick_pin("PA2", cx));
        k.update(cx, |k, cx| k.set_pin("output", cx));
        cx.run_until_parked();
        assert!(refused(&k, cx).contains("PA2 is used by USART2_TX") && drawn(cx, "pins-refused") && !drawn(cx, "pins-save"));

        k.update(cx, |k, cx| k.pick_pin("PA5", cx));
        k.update(cx, |k, cx| k.set_pin("input", cx));
        page(&k, cx, |x| x.label.clone()).update(cx, |i, cx| i.set_by_automation("DOOR", cx));
        k.update(cx, |k, cx| k.name_pin(cx));
        cx.run_until_parked();
        assert!(drawn(cx, "pin PA5 GPIO_Input") && drawn(cx, "pins-save"));

        // 2 MHz * 168 / 2 is too fast for the chip. With 144 and 4 it is 72 MHz, and 288 / 6 is 48 for Q.
        let put = |cx: &mut VisualTestContext, n: usize, text: &str| {
            page(&k, cx, |x| x.numbers[n].clone()).update(cx, |i, cx| i.set_by_automation(text, cx));
            cx.run_until_parked();
        };
        put(cx, 3, "2");
        assert!(drawn(cx, "rate System clock 168 MHz") && drawn(cx, "clock-bad") && !drawn(cx, "clock-use"));
        k.update(cx, |k, cx| k.use_clock(cx));
        assert!(refused(&k, cx).contains("at most 84 MHz is allowed"));
        for (n, text) in [(3, "4"), (2, "144"), (4, "6")] {
            put(cx, n, text);
        }
        assert!(drawn(cx, "rate System clock 72 MHz") && !drawn(cx, "clock-bad") && drawn(cx, "clock-use"));
        k.update(cx, |k, cx| k.use_clock(cx));

        // The window knows that something is not saved.
        assert!(k.update(cx, |k, cx| k.close_question(cx)).is_some());
        cx.run_until_parked();
        click(cx, "pins-save");
        let now = std::fs::read_to_string(dir.join("node.ioc")).unwrap();
        assert!(now.contains("PA5.GPIO_Label=DOOR\n") && now.contains("PA5.Signal=GPIO_Input\n") && now.contains("RCC.PLLN=144\n") && now.contains("RCC.SYSCLKFreq_VALUE=72000000\n"), "{now}");
        let other = |t: &str| t.lines().filter(|l| !l.starts_with("PA5.") && !l.starts_with("RCC.")).map(String::from).collect::<Vec<_>>();
        assert_eq!(other(&now), other(NODE));
        assert!(!drawn(cx, "pins-save") && drawn(cx, "pins-said") && k.update(cx, |k, cx| k.close_question(cx)).is_none());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// With the chip's own oscillator as the source, what was typed for the PLL and the crystal before is out of sight. It was
    /// written to the file unchecked.
    #[gpui::test]
    fn a_box_that_is_not_shown_changes_nothing_in_the_file(cx: &mut TestAppContext) {
        let dir = project("pins-hidden");
        std::fs::write(dir.join("node.ioc"), NODE).unwrap();
        let (k, cx) = open(cx, &dir);
        until(cx, "the overview offers the page", |cx| drawn(cx, "ov-pins"));
        k.update(cx, |k, cx| k.open_pins(Some("node.ioc".into()), cx));
        until(cx, "the pins are drawn", |cx| drawn(cx, "rate System clock 84 MHz"));
        for (n, text) in [(0, "12 MHz"), (2, "999"), (4, "not a number")] {
            page(&k, cx, |x| x.numbers[n].clone()).update(cx, |i, cx| i.set_by_automation(text, cx));
        }
        k.update(cx, |k, cx| {
            let x = k.pin_page().unwrap();
            (x.source, x.pll_hse) = (Source::Hsi, false);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(drawn(cx, "rate System clock 16 MHz") && !drawn(cx, "clock-bad") && drawn(cx, "clock-use"));
        k.update(cx, |k, cx| k.use_clock(cx));
        assert_eq!(refused(&k, cx), "");
        k.update(cx, |k, cx| k.save_pins(cx));
        let now = std::fs::read_to_string(dir.join("node.ioc")).unwrap();
        assert!(now.contains("RCC.SYSCLKSource=RCC_SYSCLKSOURCE_HSI\n") && now.contains("RCC.SYSCLKFreq_VALUE=16000000\n"), "{now}");
        for kept in ["RCC.HSE_VALUE=8000000\n", "RCC.PLLN=168\n", "RCC.PLLSourceVirtual=RCC_PLLSOURCE_HSE\n"] {
            assert!(now.contains(kept), "{kept}{now}");
        }
        assert!(!now.contains("RCC.PLLQ="), "{now}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// USB needs its 48 MHz from a PLL whose numbers the file does not have. The clocks looked as if all of it was checked.
    #[gpui::test]
    fn usb_that_cannot_be_checked_is_said_as_soon_as_the_file_is_open(cx: &mut TestAppContext) {
        let dir = project("pins-usb");
        let mut ioc = NODE.to_string();
        for (from, to) in [
            ("PA2.Signal=USART2_TX", "PA2.Signal=USB_OTG_FS_DM"),
            ("RCC.PLLM=4\n", ""),
            ("RCC.VCOInputFreq_Value=2000000\n", ""),
            ("RCC_SYSCLKSOURCE_PLLCLK", "RCC_SYSCLKSOURCE_HSE"),
            ("RCC.SYSCLKFreq_VALUE=84000000", "RCC.SYSCLKFreq_VALUE=8000000"),
            ("RCC.HCLKFreq_Value=84000000", "RCC.HCLKFreq_Value=8000000"),
            ("RCC.APB1Freq_Value=42000000", "RCC.APB1Freq_Value=4000000"),
            ("RCC.APB2Freq_Value=84000000", "RCC.APB2Freq_Value=8000000"),
        ] {
            assert!(ioc.contains(from), "{from}");
            ioc = ioc.replace(from, to);
        }
        std::fs::write(dir.join("node.ioc"), ioc).unwrap();
        let (k, cx) = open(cx, &dir);
        until(cx, "the overview offers the page", |cx| drawn(cx, "ov-pins"));
        k.update(cx, |k, cx| k.open_pins(Some("node.ioc".into()), cx));
        until(cx, "the pins are drawn", |cx| drawn(cx, "rate System clock 8 MHz"));
        assert!(drawn(cx, "clock-doubt") && !drawn(cx, "clock-bad") && !drawn(cx, "clock-use"));
        // With the PLL as the source the missing number is named instead.
        k.update(cx, |k, cx| {
            k.pin_page().unwrap().source = Source::Pll;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(drawn(cx, "clock-bad") && !drawn(cx, "clock-doubt"));
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn a_project_without_such_a_file_says_so(cx: &mut TestAppContext) {
        let dir = project("pins-none");
        let (k, cx) = open(cx, &dir);
        k.update_in(cx, |k, w, cx| k.run_command("view.pins", w, cx));
        cx.run_until_parked();
        assert!(!drawn(cx, "ov-pins"));
        k.read_with(cx, |k, _| {
            assert!(k.project.as_ref().unwrap().pins.is_none());
            assert!(k.notice.as_ref().is_some_and(|n| n.text.contains("no .ioc file")));
        });
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
