//! Pins and clocks in an `.ioc`: what is not edited keeps its bytes, and what does not fit is refused. The project is the example
//! `examples/pins`, written by hand in the form that STM32CubeMX saves. STM32CubeMX itself was not run on the result.

use std::path::{Path, PathBuf};

use kernel::pin_config::{Clock, Pull, Setup, Source, open, rates};

const NODE: &str = include_str!("../examples/pins/node.ioc");
const OTHER: &str = include_str!("../examples/pins/bring-up.ioc");

/// The form of ST's pin file. The chip is made up, so nothing in it is a claim about a real one.
const MADE_UP: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>
<Mcu xmlns="http://mcd.rou.st.com/modules.php?name=mcu" Family="MADEUP" RefName="MADEUP1" Package="NONE">
  <Pin Name="VDD" Position="1" Type="Power"/>
  <Pin Name="PA1-WAKE" Position="2" Type="I/O">
    <Signal Name="UART9_TX"/><Signal Name="TIM9_CH1"/>
    <Signal IOModes="Input,Output,Analog" Name="GPIO"/>
  </Pin>
  <Pin Name="PA10" Position="3" Type="I/O">
    <Signal Name="UART9_TX"/><Signal Name="SPI9_SCK"/>
    <Signal IOModes="Input,Output,Analog" Name="GPIO"/>
  </Pin>
  <Pin Name="PA2" Position="4" Type="I/O"><Signal Name="UART9_RX"/></Pin>
</Mcu>
"#;
const MADE_UP_IOC: &str = "#MicroXplorer Configuration settings - do not modify\nMcu.IP0=UART9\nMcu.Name=MADEUP1\nMcu.Pin0=PA1-WAKE\nMcu.Pin1=PA2\nMcu.PinsNb=2\nPA1-WAKE.GPIOParameters=GPIO_Label\nPA1-WAKE.GPIO_Label=LOG\nPA1-WAKE.Mode=Asynchronous\nPA1-WAKE.Signal=UART9_TX\nPA2.Mode=Asynchronous\nPA2.Signal=UART9_RX\nRCC.HCLKFreq_Value=32000000\n";

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(tag: &str, files: &[(&str, &str)]) -> Dir {
    let d = std::env::temp_dir().join(format!("kernel-pin-config-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    for (n, t) in files {
        std::fs::write(d.join(n), t).unwrap();
    }
    Dir(d)
}

fn setup(d: &Dir, name: &str) -> Setup {
    open(&d.0.join(name), &d.0).unwrap_or_else(|e| panic!("{e}"))
}

fn text(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

#[test]
fn a_change_there_and_back_keeps_every_byte_and_every_line_end() {
    // Windows line ends, a remark, a line that is no setting, letters outside ASCII and no end at the last line.
    let odd = format!("{}#kept: \u{e4}\r\nno setting\r\nzz\\:y=a\\=b \\u00e4  ", NODE.replace('\n', "\r\n"));
    for (tag, start) in [("plain", NODE.to_string()), ("odd", odd)] {
        let d = dir(tag, &[("node.ioc", &start), ("bring-up.ioc", OTHER)]);
        let at = d.0.join("node.ioc");
        let mut s = setup(&d, "node.ioc");
        assert!(!s.is_changed() && s.changes().is_empty());
        s.save().unwrap();
        assert_eq!(text(&at), start, "a save with no change");

        // A pin that is not there yet, and gone again: also the numbers of the list are as before.
        s.set("PB3", "output").unwrap();
        s.set_label("PB3", "LAMP").unwrap();
        s.save().unwrap();
        assert_ne!(text(&at), start);
        let mut s = setup(&d, "node.ioc");
        s.set("PB3", "free").unwrap();
        s.save().unwrap();
        assert_eq!(text(&at), start, "{tag}");

        // A pull, and the clock, there and back.
        s.set_pull("PC13", Pull::Down).unwrap();
        s.set_pull("PC13", Pull::Up).unwrap();
        let was = s.clock().unwrap();
        // 8 MHz / 4 * 192 = 384 MHz, / 6 = 64 MHz and / 8 = 48 MHz.
        s.set_clock(&Clock { n: Some(192), p: Some(6), q: Some(8), ..was }).unwrap();
        s.set_clock(&was).unwrap();
        for _ in 0..4 {
            assert!(s.undo());
        }
        assert!(!s.is_changed());
    }
}

#[test]
fn an_edit_changes_its_own_lines_and_no_other() {
    let d = dir("lines", &[("node.ioc", NODE), ("bring-up.ioc", OTHER)]);
    let mut s = setup(&d, "node.ioc");
    s.set_label("PA5", "LAMP [red: 2]").unwrap();
    assert_eq!(s.changes(), ["-PA5.GPIO_Label=LED [Green]", "+PA5.GPIO_Label=LAMP [red\\: 2]"]);
    s.undo();
    s.set_start("PA5", false).unwrap();
    assert_eq!(s.changes(), ["-PA5.PinState=GPIO_PIN_SET", "+PA5.PinState=GPIO_PIN_RESET"]);
    s.undo();
    // PA5 is the fifth pin (4). It leaves the list, and those after it move up.
    s.set("PA5", "free").unwrap();
    let c = s.changes();
    for want in ["-Mcu.Pin4=PA5", "+Mcu.Pin4=PA13", "+Mcu.Pin5=PB9", "+Mcu.Pin6=VP_SYS_VS_Systick", "-Mcu.PinsNb=8", "+Mcu.PinsNb=7", "-PA5.Locked=true", "-PA5.Signal=GPIO_Output"] {
        assert!(c.iter().any(|l| l == want), "{want}: {c:?}");
    }
    assert!(c.iter().all(|l| l[1..].starts_with("Mcu.Pin") || l.starts_with("-PA5.")), "{c:?}");
    s.undo();
    // The entry that belongs to the interrupt goes with it, and the name of the pin stays.
    let said = s.set("PC13", "input").unwrap();
    assert!(said.contains("pull"), "{said}");
    s.save().unwrap();
    let t = text(&d.0.join("node.ioc"));
    assert!(t.contains("PC13-ANTI_TAMP.GPIO_Label=BUTTON\nPC13-ANTI_TAMP.Locked=true\nPC13-ANTI_TAMP.Signal=GPIO_Input\n") && t.contains("PC13-ANTI_TAMP.GPIOParameters=GPIO_Label\n"), "{t}");
    assert!(!t.contains("GPXTI13") && t.contains("SH.ADCx_IN0.0=ADC1_IN0,IN0\n"), "{t}");
}

#[test]
fn what_does_not_fit_is_refused_and_changes_nothing() {
    let d = dir("refuse", &[("node.ioc", NODE), ("bring-up.ioc", OTHER)]);
    let mut s = setup(&d, "node.ioc");
    for (pin, to, why) in [
        ("PA2", "output", "PA2 is used by USART2_TX"),
        ("PA13", "output", "the debugger uses it"),
        ("PH0", "free", "a crystal or a clock is on it"),
        ("PA5", "I2C1_SDA", "is not known: the pin file of the chip is not in this project"),
        ("PD12", "output", "PD12 is in no file that tells of this chip"),
        ("PB9", "I2C2_SDA", "is not known"),
    ] {
        let e = s.set(pin, to).unwrap_err();
        assert!(e.why.contains(why), "{pin} {to}: {}", e.why);
    }
    for (pin, name, why) in [("PA5", "BUTTON", "PC13 has the name BUTTON already"), ("PA5", "3V3", "does not begin with a digit"), ("PA5", "a b", "letters, digits"), ("PA13", "SWD", "stays as it is")] {
        let e = s.set_label(pin, name).unwrap_err();
        assert!(e.why.contains(why), "{pin} {name}: {}", e.why);
    }
    assert!(s.set_pull("PA2", Pull::Up).is_err() && s.set_start("PC13", true).is_err());
    assert!(!s.is_changed() && !s.can_undo());
    assert!(s.source().contains("STM32F401R(D-E)Tx.xml, is not in this project"), "{}", s.source());

    // A function that only the other project names. USART6 is not switched on here, and that is said.
    let said = s.set("PC6", "USART6_TX").unwrap();
    assert!(said.contains("USART6 is not switched on in this project"), "{said}");
    // I2C1 is on, and the other pin of it says the mode.
    assert_eq!(s.set("PB6", "I2C1_SCL").unwrap(), "");
    s.save().unwrap();
    assert!(text(&d.0.join("node.ioc")).contains("PB6.Locked=true\nPB6.Mode=I2C\nPB6.Signal=I2C1_SCL\n"));
}

#[test]
fn the_pin_file_of_the_chip_gives_the_functions_and_one_function_is_on_one_pin() {
    let d = dir("chip", &[("a.ioc", MADE_UP_IOC)]);
    let mut s = setup(&d, "a.ioc");
    assert!(!s.has_chip_file() && s.pin("PA10").is_none());
    assert!(s.set("PA2", "free").is_ok() && s.set("PA2", "input").is_ok(), "without the file of the chip a pin of the project is a plain pin");
    // It is picked elsewhere, held against the chip, and put beside the project.
    let from = dir("chip-from", &[("other.xml", &MADE_UP.replace("MADEUP1", "MADEUP2")), ("MADEUP1.xml", MADE_UP), ("bad.xml", "<Mcu")]);
    assert!(s.take_chip_file(&from.0.join("other.xml"), &d.0).unwrap_err().contains("is for MADEUP2, and this project is for MADEUP1"));
    assert!(s.take_chip_file(&from.0.join("bad.xml"), &d.0).is_err());
    s.take_chip_file(&from.0.join("MADEUP1.xml"), &d.0).unwrap();
    assert!(s.has_chip_file() && text(&d.0.join("MADEUP1.xml")) == MADE_UP);
    let mut s = setup(&d, "a.ioc");
    assert!(s.has_chip_file());
    assert!(s.set("PA2", "input").unwrap_err().why.contains("cannot be a plain input"), "the file of the chip counts");
    assert_eq!(s.pins().iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["PA1", "PA2", "PA10"]);
    let words = |s: &Setup, p: &str| s.choices(p).into_iter().map(|c| c.word).collect::<Vec<_>>();
    assert_eq!(words(&s, "PA10"), ["free", "input", "output", "analog", "SPI9_SCK", "UART9_TX"]);

    let e = s.set("PA10", "UART9_TX").unwrap_err();
    assert_eq!((e.why.as_str(), e.holder.as_deref()), ("UART9_TX is on PA1 already", Some("PA1")));
    assert!(s.set("PA10", "TIM9_CH1").unwrap_err().why.contains("has no function TIM9_CH1 in MADEUP1.xml"));
    assert!(s.set("PA1", "free").is_ok() && s.set("PA1", "TIM9_CH1").unwrap_err().why.contains("UART, I2C, SPI and CAN so far"));
    s.undo();
    // Moved with its mode and its name. The other pin is free, and has no line of its own any more.
    s.move_here("PA10", "UART9_TX").unwrap();
    s.save().unwrap();
    let t = text(&d.0.join("a.ioc"));
    assert!(t.contains("Mcu.Pin0=PA10\nMcu.Pin1=PA2\nMcu.PinsNb=2\n") && t.contains("PA10.GPIOParameters=GPIO_Label\nPA10.GPIO_Label=LOG\nPA10.Locked=true\nPA10.Mode=Asynchronous\nPA10.Signal=UART9_TX\n") && !t.contains("PA1-WAKE"), "{t}");
    // Given free and set again, it takes its mode from the other pin of the serial line.
    s.set("PA10", "free").unwrap();
    assert_eq!(s.set("PA1", "UART9_TX").unwrap(), "");
    assert!(s.changes().contains(&"+PA1-WAKE.Mode=Asynchronous".to_string()), "{:?}", s.changes());

    // Of this chip Kernel has no limits: its clocks are shown and not set.
    assert!(s.clock().unwrap_err().contains("does not have the clock limits of MADEUP1"));
    assert_eq!(s.stated(), [("HCLK", 32_000_000)]);
}

#[test]
fn a_function_that_moves_here_keeps_the_name_of_the_pin_or_says_what_is_gone() {
    let unnamed = MADE_UP_IOC.replace("PA1-WAKE.GPIOParameters=GPIO_Label\nPA1-WAKE.GPIO_Label=LOG\n", "");
    let d = dir("move", &[("named.ioc", MADE_UP_IOC), ("unnamed.ioc", &unnamed), ("MADEUP1.xml", MADE_UP)]);
    let target = |name: &str| {
        let mut s = setup(&d, name);
        s.set("PA10", "output").unwrap();
        s.set_label("PA10", "DOOR").unwrap();
        s
    };
    // The function has no name of its own: the pin keeps its name.
    let mut s = target("unnamed.ioc");
    assert_eq!(s.move_here("PA10", "UART9_TX").unwrap(), "UART9_TX is on PA10 now, and PA1 is not used.");
    assert_eq!(s.pin("PA10").unwrap().label, "DOOR");
    s.save().unwrap();
    let t = text(&d.0.join("unnamed.ioc"));
    assert!(t.contains("PA10.GPIOParameters=GPIO_Label\nPA10.GPIO_Label=DOOR\nPA10.Locked=true\nPA10.Mode=Asynchronous\nPA10.Signal=UART9_TX\n"), "{t}");

    // It brings its own name, and no pull and no start level.
    let mut s = target("named.ioc");
    s.set_pull("PA10", Pull::Up).unwrap();
    s.set_start("PA10", true).unwrap();
    let said = s.move_here("PA10", "UART9_TX").unwrap();
    assert_eq!(said, "UART9_TX is on PA10 now, and PA1 is not used. PA10 has the name LOG now, and its own name DOOR is gone. The settings that PA10 had before are gone: pull, start level.");
    assert_eq!(s.pin("PA10").unwrap().label, "LOG");
    assert!(s.undo() && s.pin("PA10").unwrap().label == "DOOR" && s.pin("PA1").unwrap().label == "LOG");
}

#[test]
fn the_clock_tree_is_worked_out_and_held_against_the_limits() {
    let d = dir("clock", &[("node.ioc", NODE)]);
    let mut s = setup(&d, "node.ioc");
    let k = s.clock().unwrap();
    // PLLQ is not in the file: 336 MHz over 48 MHz.
    assert_eq!(k, Clock { source: Source::Pll, pll_hse: true, hse: Some(8_000_000), m: Some(4), n: Some(168), p: Some(4), q: Some(7), ahb: Some(1), apb1: Some(2), apb2: Some(1) });
    let r = rates(&k).unwrap();
    assert_eq!((r.sysclk, r.hclk, r.apb1, r.apb2, r.q), (84_000_000, 84_000_000, 42_000_000, 84_000_000, Some(48_000_000)));
    assert!(s.broken(&k).is_empty(), "{:?}", s.broken(&k));
    for (bad, why) in [
        (Clock { p: Some(2), ..k }, "sysclk is 168 MHz, at most 84 MHz is allowed"),
        (Clock { apb1: Some(1), ..k }, "apb1 is 84 MHz, at most 42 MHz is allowed"),
        (Clock { m: Some(3), ..k }, "is not a whole number of hertz"),
        (Clock { m: Some(16), ..k }, "needs 1 to 2 MHz"),
        // 8 MHz / 4 * 90 = 180 MHz. The datasheet of the STM32F401 has 192 MHz as the least.
        (Clock { n: Some(90), q: Some(6), ..k }, "the PLL runs at 180 MHz, and a chip of at most 84 MHz (STM32F401) needs 192 to 432 MHz"),
        (Clock { p: Some(3), ..k }, "pllp=3 is not a value that it can have"),
        (Clock { hse: None, ..k }, "crystal is not set"),
        (Clock { source: Source::Hse, apb1: Some(3), hse: Some(12_000_000), ..k }, "not a divider"),
    ] {
        let e = s.set_clock(&bad).unwrap_err();
        assert!(e.why.contains(why), "{bad:?}: {}", e.why);
    }
    assert!(!s.is_changed());

    // 8 MHz / 4 * 144 / 4 = 72 MHz; 288 / 6 = 48.
    s.set_clock(&Clock { n: Some(144), q: Some(6), ..k }).unwrap();
    let c = s.changes();
    for want in ["+RCC.PLLN=144", "+RCC.PLLQ=6", "+RCC.SYSCLKFreq_VALUE=72000000", "+RCC.HCLKFreq_Value=72000000", "+RCC.APB1Freq_Value=36000000", "+RCC.APB2Freq_Value=72000000", "+RCC.VCOOutputFreq_Value=288000000"] {
        assert!(c.iter().any(|l| l == want), "{want}: {c:?}");
    }
    assert!(c.iter().all(|l| l[1..].starts_with("RCC.")) && c.iter().any(|l| l.starts_with("+RCC.IPParameters=") && l.contains("PLLP,PLLQ,PLLSourceVirtual")), "{c:?}");
    s.save().unwrap();
    // Read again it is the same, also for the command that makes the C code from it.
    let again = setup(&d, "node.ioc");
    assert_eq!(again.clock().unwrap(), Clock { n: Some(144), q: Some(6), ..k });
    let out = d.0.join("made");
    let (said, err, code) = kernel::init_code::cli(&[d.0.join("node.ioc").display().to_string(), "--out".into(), out.display().to_string()]);
    assert!(code == 0 && said.contains("sysclk 72 MHz, APB1 36 MHz, APB2 72 MHz"), "{said}{err}");

    // From the chip's own oscillator, with no PLL.
    s.set_clock(&Clock { source: Source::Hsi, ..s.clock().unwrap() }).unwrap();
    assert!(s.changes().contains(&"+RCC.SYSCLKFreq_VALUE=16000000".to_string()) && s.changes().contains(&"+RCC.SYSCLKSource=RCC_SYSCLKSOURCE_HSI".to_string()), "{:?}", s.changes());
    // Without its pins the crystal cannot be chosen.
    let none = dir("no-crystal", &[("node.ioc", &NODE.replace("Signal=RCC_OSC_IN", "Signal=GPIO_Input"))]);
    let mut s = setup(&none, "node.ioc");
    assert!(s.set_clock(&Clock { n: Some(144), q: Some(6), ..k }).unwrap_err().why.contains("No pin of this project has the crystal"));
}

#[test]
fn the_pll_is_not_changed_unchecked_while_the_system_clock_runs_from_elsewhere() {
    let d = dir("pll", &[("node.ioc", NODE)]);
    let mut s = setup(&d, "node.ioc");
    let k = Clock { source: Source::Hsi, ..s.clock().unwrap() };
    for (bad, names) in [
        (Clock { m: Some(1), ..k }, "pllm: "),
        (Clock { n: Some(999), ..k }, "plln: "),
        (Clock { p: Some(3), ..k }, "pllp: "),
        (Clock { q: None, ..k }, "pllq: "),
        (Clock { pll_hse: false, q: Some(99), ..k }, "pll, pllq: "),
    ] {
        let e = s.set_clock(&bad).unwrap_err();
        assert!(e.why.starts_with(names) && e.why.contains("Set it with sysclk=pll first"), "{bad:?}: {}", e.why);
    }
    assert!(!s.is_changed());
    // The way that the answer names: with the PLL as the source, and then the other source again.
    s.set_clock(&Clock { source: Source::Pll, n: Some(144), q: Some(6), ..k }).unwrap();
    s.set_clock(&Clock { source: Source::Hsi, ..s.clock().unwrap() }).unwrap();
    assert_eq!(s.clock().unwrap(), Clock { n: Some(144), q: Some(6), ..k });

    // A file that has such a value already is taken, and keeps it.
    let odd = NODE.replace("RCC_SYSCLKSOURCE_PLLCLK", "RCC_SYSCLKSOURCE_HSE").replace("RCC.PLLN=168", "RCC.PLLN=999");
    let d = dir("pll-odd", &[("node.ioc", &odd)]);
    let mut s = setup(&d, "node.ioc");
    let k = s.clock().unwrap();
    s.set_clock(&Clock { apb1: Some(4), ..k }).unwrap();
    s.save().unwrap();
    assert!(text(&d.0.join("node.ioc")).contains("RCC.PLLN=999\n"));
}

#[test]
fn the_crystal_is_not_changed_unchecked_while_the_system_clock_does_not_run_from_it() {
    let d = dir("crystal", &[("node.ioc", NODE)]);
    let at = d.0.join("node.ioc");
    let clocks = |choices: &[&str]| {
        let mut args = vec![at.display().to_string()];
        for c in choices {
            args.extend(["--clock".to_string(), c.to_string()]);
        }
        kernel::pin_config::cli(&args)
    };
    for (choices, way) in [
        // No crystal of this chip, and one that the PLL cannot take with its M.
        (&["sysclk=hsi", "hse=100MHz"][..], "Set it with sysclk=pll first"),
        (&["sysclk=hsi", "hse=26MHz"][..], "Set it with sysclk=pll first"),
        (&["pll=hsi", "pllm=8", "hse=100MHz"][..], "Set it with sysclk=hse first"),
    ] {
        let (said, err, code) = clocks(choices);
        assert!(code == 3 && said.contains("REFUSED     hse: the crystal is checked") && said.contains(way), "{choices:?}: {said}{err}");
        assert_eq!(text(&at), NODE);
    }
    // The way that the answer names.
    for choices in [&["hse=12MHz", "pllm=6"][..], &["sysclk=hsi"][..]] {
        let (said, err, code) = clocks(choices);
        assert_eq!(code, 0, "{choices:?}: {said}{err}");
    }
    let now = text(&at);
    assert!(now.contains("RCC.HSE_VALUE=12000000\n") && now.contains("RCC.PLLM=6\n") && now.contains("RCC.SYSCLKSource=RCC_SYSCLKSOURCE_HSI\n"), "{now}");

    // A file that has such a value already is taken, and keeps it.
    std::fs::write(&at, NODE.replace("RCC.HSE_VALUE=8000000", "RCC.HSE_VALUE=100000000")).unwrap();
    let (said, err, code) = clocks(&["sysclk=hsi"]);
    assert!(code == 0 && text(&at).contains("RCC.HSE_VALUE=100000000\n"), "{said}{err}");
}

#[test]
fn usb_needs_its_48_mhz_also_when_the_system_clock_does_not_run_from_the_pll() {
    let usb = NODE.replace("PA2.Signal=USART2_TX", "PA2.Signal=USB_OTG_FS_DM");
    // 336 MHz / 7 = 48 MHz for Q, and / 8 = 42 MHz.
    let wrong = usb.replace("RCC.PLLP=RCC_PLLP_DIV4\n", "RCC.PLLP=RCC_PLLP_DIV4\nRCC.PLLQ=8\n");
    let unknown = usb.replace("RCC.PLLM=4\n", "").replace("RCC.VCOInputFreq_Value=2000000\n", "");
    let d = dir("usb", &[("good.ioc", &usb), ("wrong.ioc", &wrong), ("unknown.ioc", &unknown)]);
    let crystal = |s: &Setup| Clock { source: Source::Hse, ..s.clock().unwrap() };

    let mut s = setup(&d, "wrong.ioc");
    let e = s.set_clock(&crystal(&s)).unwrap_err();
    assert!(e.why.contains("USB needs 48 MHz from the output Q of the PLL, and gets 42 MHz"), "{}", e.why);

    let mut s = setup(&d, "good.ioc");
    // The crystal feeds the PLL too: 12 MHz / 4 * 168 / 7 = 72 MHz.
    let e = s.set_clock(&Clock { hse: Some(12_000_000), ..crystal(&s) }).unwrap_err();
    assert!(e.why.contains("and gets 72 MHz"), "{}", e.why);
    let said = s.set_clock(&crystal(&s)).unwrap();
    assert!(!said.contains("USB"), "{said}");

    // A number of the PLL that the file does not have is no reason to refuse, and it is said.
    let mut s = setup(&d, "unknown.ioc");
    let said = s.set_clock(&crystal(&s)).unwrap();
    assert!(said.contains("USB is not checked"), "{said}");
}

#[test]
fn a_list_says_that_usb_is_not_checked_when_the_file_does_not_have_every_number_of_the_pll() {
    let usb = NODE.replace("PA2.Signal=USART2_TX", "PA2.Signal=USB_OTG_FS_DM");
    let less = |t: &str| t.replace("RCC.PLLM=4\n", "").replace("RCC.VCOInputFreq_Value=2000000\n", "");
    let d = dir("usb-list", &[("good.ioc", &usb), ("unknown.ioc", &less(&usb)), ("no-usb.ioc", &less(NODE))]);
    for (name, doubt) in [("good.ioc", false), ("unknown.ioc", true), ("no-usb.ioc", false)] {
        // The file as it is after the crystal was chosen and saved, opened again.
        let mut s = setup(&d, name);
        s.set_clock(&Clock { source: Source::Hse, ..s.clock().unwrap() }).unwrap();
        s.save().unwrap();
        let (said, err, code) = kernel::pin_config::cli(&[d.0.join(name).display().to_string()]);
        assert!(code == 0 && said.contains("sysclk 8 MHz, HCLK 8 MHz, APB1 4 MHz, APB2 8 MHz\n") && !said.contains("Now wrong"), "{name}: {said}{err}");
        assert_eq!(said.contains("USB is not checked: it needs 48 MHz"), doubt, "{name}: {said}");
    }
}

#[test]
fn a_file_that_another_program_changed_is_not_written_over() {
    let d = dir("other", &[("node.ioc", NODE)]);
    let mut s = setup(&d, "node.ioc");
    s.set("PA5", "input").unwrap();
    let theirs = NODE.replace("board=custom", "board=theirs");
    std::fs::write(d.0.join("node.ioc"), &theirs).unwrap();
    assert!(s.save().unwrap_err().contains("changed by another program"));
    assert_eq!(text(&d.0.join("node.ioc")), theirs);
    // No project of CubeMX, and one where a line stands twice.
    for (n, t, why) in [("x.ioc", "a=b\n".to_string(), "names no chip"), ("y.ioc", format!("{NODE}Mcu.Name=other\n"), "is there twice")] {
        std::fs::write(d.0.join(n), t).unwrap();
        assert!(open(&d.0.join(n), &d.0).err().unwrap().contains(why), "{n}");
    }
}
