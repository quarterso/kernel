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
        s.set_clock(&Clock { n: Some(84), p: Some(2), ..was }).unwrap();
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
