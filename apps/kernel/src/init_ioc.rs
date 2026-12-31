//! The project file of STM32CubeMX (`.ioc`) as the list that `init-code` reads (row 21): its clock tree and its pins.
//!
//! CubeMX leaves out what stands at its default, and the defaults are not the same for each chip. So a divider is worked out
//! from the frequencies that the file does have, and held against the divider when that is there too; what neither gives is
//! refused. The number of an alternate function is not in the file at all. It is known here for the peripherals of the
//! STM32F401 and F405/F407/F415/F417 whose functions are the same on every pin (tables "Alternate function mapping" of their
//! data sheets); any other one is given with `--af PB3=9`. Other chips are refused.
//!
//! Only clocks and pins are taken: what CubeMX would write for a peripheral itself, or for an interrupt, is said and not made.

use std::collections::BTreeMap;

use crate::field;

/// Chips by the beginning of their name, with the most of sysclk, APB1 and APB2 in MHz.
pub(crate) const CHIPS: [(&str, [u32; 3]); 5] = [("STM32F401", [84, 42, 84]), ("STM32F405", [168, 42, 84]), ("STM32F407", [168, 42, 84]), ("STM32F415", [168, 42, 84]), ("STM32F417", [168, 42, 84])];

/// `key=value` lines. A backslash stands before a sign that means something else, such as the colon.
fn properties(text: &str) -> BTreeMap<String, String> {
    let plain = |t: &str| {
        let mut out = String::new();
        let mut signs = t.chars();
        while let Some(c) = signs.next() {
            out.extend(if c == '\\' { signs.next() } else { Some(c) });
        }
        out
    };
    text.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('=')).map(|(k, v)| (plain(k.trim()), plain(v.trim()))).collect()
}

/// The alternate function of a signal, where it is the same on every pin of these chips.
fn function(signal: &str, chip: &str, pin: &str) -> Option<u32> {
    let block = signal.split('_').next()?;
    let f401 = chip == "STM32F401";
    Some(match block {
        // On two pins of the F401 these lie on another function.
        "I2C2" | "I2C3" if f401 && matches!(pin, "PB3" | "PB4") => 9,
        "TIM1" | "TIM2" => 1,
        "TIM3" | "TIM4" | "TIM5" => 2,
        "TIM8" | "TIM9" | "TIM10" | "TIM11" => 3,
        "I2C1" | "I2C2" | "I2C3" => 4,
        "SPI1" | "SPI2" => 5,
        "SPI4" if f401 => 5,
        "SPI3" => 6,
        "USART1" | "USART2" | "USART3" => 7,
        "UART4" | "UART5" | "USART6" => 8,
        "CAN1" | "CAN2" | "TIM12" | "TIM13" | "TIM14" if !f401 => 9,
        "ETH" if !f401 => 11,
        "SDIO" => 12,
        _ if signal.starts_with("USB_OTG_FS_") => 10,
        _ => return None,
    })
}

/// A name for C out of a label such as "LD2 [Green Led]".
pub(crate) fn name(label: &str) -> String {
    let t: String = label.split('[').next().unwrap_or_default().trim().chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect();
    if t.starts_with(|c: char| c.is_ascii_alphabetic()) { t } else { format!("PIN_{t}") }
}

/// The clock line: each divider from the file, from two frequencies, or from both when they agree.
fn clock(p: &BTreeMap<String, String>) -> Result<String, String> {
    let get = |k: &str| p.get(&format!("RCC.{k}")).map(String::as_str);
    let rate = |k: &str| get(k).map(|v| field::fixed(v, 3).map_err(|e| format!("RCC.{k}: {e}"))).transpose();
    if get("SYSCLKSource") != Some("RCC_SYSCLKSOURCE_PLLCLK") {
        return Err("sysclk does not come from the PLL there, and that is what this code sets".into());
    }
    let hse = match get("PLLSourceVirtual") {
        Some("RCC_PLLSOURCE_HSE") => Some(rate("HSE_VALUE")?.ok_or("RCC.HSE_VALUE is not there: the crystal is not known")?),
        None | Some("RCC_PLLSOURCE_HSI") => None,
        Some(x) => return Err(format!("the source of the PLL is {x}, which is not known")),
    };
    let source = hse.unwrap_or(16_000_000_000);
    let (input, vco, pll) = (rate("VCOInputFreq_Value")?, rate("VCOOutputFreq_Value")?, rate("PLLCLKFreq_Value")?);
    let (sys, usb) = (rate("SYSCLKFreq_VALUE")?, rate("48MHZClocksFreq_Value")?);
    let (ahb, apb1, apb2) = (rate("HCLKFreq_Value")?, rate("APB1Freq_Value")?, rate("APB2Freq_Value")?);
    let number = |k: &str| -> Result<Option<i128>, String> {
        let Some(v) = get(k) else { return Ok(None) };
        // "7", "RCC_PLLP_DIV4", "RCC_HCLK_DIV2"
        v.rsplit("DIV").next().and_then(|n| n.parse::<i128>().ok()).map(Some).ok_or_else(|| format!("RCC.{k}={v} is not understood"))
    };
    let divider = |k: &str, above: Option<i128>, below: Option<i128>| -> Result<i128, String> {
        let worked = match above.zip(below) {
            Some((a, b)) if b > 0 && a % b == 0 => Some(a / b),
            Some(_) => return Err(format!("the frequencies around {k} are not a whole number of times each other")),
            None => None,
        };
        match (number(k)?, worked) {
            (Some(a), Some(b)) if a != b => Err(format!("RCC.{k} is {a}, and the frequencies of the file say {b}: save it again in CubeMX")),
            (Some(a), _) | (None, Some(a)) => Ok(a),
            (None, None) => Err(format!("neither RCC.{k} nor the frequencies for it are in the file: save it again in CubeMX")),
        }
    };
    let m = divider("PLLM", Some(source), input)?;
    let n = divider("PLLN", vco, input)?;
    let (pp, q) = (divider("PLLP", vco, pll)?, divider("PLLQ", vco, usb)?);
    let (a, b, c) = (divider("AHBCLKDivider", sys, ahb)?, divider("APB1CLKDivider", ahb, apb1)?, divider("APB2CLKDivider", ahb, apb2)?);
    // One wait state for each 30 MHz is enough for every one of these chips at 2.7 to 3.6 V.
    let hclk = source * n / (m.max(1) * pp.max(1) * a.max(1));
    let latency = (hclk - 1).max(0) / 30_000_000_000;
    let from = hse.map_or_else(|| "hsi".to_string(), |f| format!("hse={}Hz", f / 1000));
    if sys.is_some_and(|s| s != source * n / (m.max(1) * pp.max(1))) {
        return Err("RCC.SYSCLKFreq_VALUE is not what the PLL of the file gives: save it again in CubeMX".into());
    }
    Ok(format!("clock {from} pllm={m} plln={n} pllp={pp} pllq={q} ahb={a} apb1={b} apb2={c} latency={latency}\n"))
}

/// The list, and what of the file is not in it. `more` are functions that the person gives: `PB3=9`.
pub(crate) fn list(text: &str, more: &[&str]) -> Result<(String, Vec<String>), String> {
    let p = properties(text);
    let get = |k: &str| p.get(k).map_or("", String::as_str);
    let part = [get("Mcu.CPN"), get("Mcu.Name"), get("Mcu.UserName")].into_iter().find(|n| !n.is_empty()).ok_or("it names no chip (Mcu.Name): this is no project of STM32CubeMX")?;
    let (chip, most) = CHIPS.iter().find(|c| part.starts_with(c.0)).ok_or_else(|| format!("{part}: only the STM32F401, F405, F407, F415 and F417 are read out of an .ioc. For another STM32F4 write the list yourself"))?;
    if get("PCC.Vdd").parse::<f64>().is_ok_and(|v| v < 2.7) {
        return Err(format!("the chip runs at {} V: below 2.7 V its flash needs more wait states, which are not known here", get("PCC.Vdd")));
    }
    let mut given: BTreeMap<&str, u32> = BTreeMap::new();
    for m in more {
        let (pin, af) = m.split_once('=').and_then(|(a, b)| Some((a, b.parse::<u32>().ok().filter(|n| *n < 16)?))).ok_or_else(|| format!("--af {m}: write PB3=9"))?;
        given.insert(pin, af);
    }
    let mut out = clock(&p)?;
    out += &format!("limit sysclk={}MHz apb1={}MHz apb2={}MHz\n", most[0], most[1], most[2]);
    let mut notes = vec![];
    let mut pins: Vec<(u32, &str)> = p.iter().filter_map(|(k, v)| Some((k.strip_prefix("Mcu.Pin")?.parse::<u32>().ok()?, v.as_str()))).collect();
    pins.sort_unstable();
    for (_, full) in pins {
        // VP_ is no pin, but what CubeMX keeps for a function without one.
        if full.starts_with("VP_") {
            continue;
        }
        let end = full.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(full.len());
        let pin = &full[..end];
        let own = |k: &str| get(&format!("{full}.{k}")).to_string();
        let signal = own("Signal");
        if signal.starts_with("SYS_J") || signal.starts_with("RCC_OSC") {
            notes.push(format!("{pin} ({signal}) is left as the chip has it after a reset"));
            continue;
        }
        let ends = |v: &str, all: &[(&str, &'static str)]| -> Result<&'static str, String> {
            if v.is_empty() {
                return Ok("");
            }
            all.iter().find(|a| v == a.0).map(|a| a.1).ok_or_else(|| format!("{pin}: {v} is not known"))
        };
        let pull = ends(&own("GPIO_PuPd"), &[("GPIO_NOPULL", ""), ("GPIO_PULLUP", " pull=up"), ("GPIO_PULLDOWN", " pull=down")])?;
        let speed = ends(&own("GPIO_Speed"), &[("GPIO_SPEED_FREQ_LOW", " speed=low"), ("GPIO_SPEED_FREQ_MEDIUM", " speed=medium"), ("GPIO_SPEED_FREQ_HIGH", " speed=high"), ("GPIO_SPEED_FREQ_VERY_HIGH", " speed=very-high")])?;
        let label = own("GPIO_Label");
        let called = |other: &str| if label.is_empty() { name(other) } else { name(&label) };
        let analog = signal.starts_with("ADC") || signal.starts_with("DAC") || signal.starts_with("COMP_DAC") || signal == "GPIO_Analog";
        out += &match signal.as_str() {
            "" => return Err(format!("{pin} has no signal in the file")),
            "GPIO_Output" => {
                let open = ends(&own("GPIO_ModeDefaultOutputPP"), &[("GPIO_MODE_OUTPUT_PP", ""), ("GPIO_MODE_OUTPUT_OD", " type=open-drain")])?;
                let start = ends(&own("PinState"), &[("GPIO_PIN_RESET", ""), ("GPIO_PIN_SET", " start=1")])?;
                format!("pin {pin} output {}{pull}{open}{speed}{start}\n", called(pin))
            }
            "GPIO_Input" => format!("pin {pin} input {}{pull}\n", called(pin)),
            s if s.starts_with("GPXTI") => {
                notes.push(format!("{pin} is set as an input: its interrupt is not switched on here"));
                format!("pin {pin} input {}{pull}\n", called(pin))
            }
            s if analog => format!("pin {pin} analog {}\n", called(s)),
            s => {
                // S_ is a signal that two modes of a timer share.
                let s = s.strip_prefix("S_").unwrap_or(s);
                let af = given.remove(pin).or_else(|| function(s, chip, pin)).ok_or_else(|| format!("{pin}: which alternate function {s} has is not known here. Take it from the data sheet: --af {pin}=NUMBER"))?;
                let open = ends(&own("GPIO_Mode"), &[("GPIO_MODE_AF_PP", ""), ("GPIO_MODE_AF_OD", " type=open-drain")])?;
                // As CubeMX sets them when nothing is said: I2C open drain, and all but timers at full speed.
                let open = if open.is_empty() && s.starts_with("I2C") { " type=open-drain" } else { open };
                let speed = if speed.is_empty() && !s.starts_with("TIM") { " speed=very-high" } else { speed };
                notes.push(format!("{pin} is given to {s}: the peripheral itself is not set up here"));
                format!("pin {pin} af{af} {}{pull}{open}{speed}\n", called(s))
            }
        };
    }
    if let Some(p) = given.keys().next() {
        return Err(format!("--af {p}: that pin has no alternate function in the file"));
    }
    Ok((out, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_escapes_become_plain_names() {
        assert_eq!([name("LD2 [Green Led]"), name("B1"), name("3V3_EN"), name("usart rx")], ["LD2", "B1", "PIN_3V3_EN", "USART_RX"]);
        assert_eq!(properties("#a\nPH0\\ -\\ OSC_IN.Signal=RCC_OSC_IN\nx=a\\:b\n"), BTreeMap::from([("PH0 - OSC_IN.Signal".to_string(), "RCC_OSC_IN".to_string()), ("x".to_string(), "a:b".to_string())]));
    }

    #[test]
    fn a_function_that_is_not_the_same_everywhere_is_not_guessed() {
        assert_eq!([function("I2C2_SDA", "STM32F401", "PB3"), function("I2C2_SDA", "STM32F407", "PB11"), function("USART6_TX", "STM32F401", "PC6"), function("USB_OTG_FS_DM", "STM32F407", "PA11")], [Some(9), Some(4), Some(8), Some(10)]);
        assert_eq!([function("I2S2_ext_SD", "STM32F407", "PC2"), function("DCMI_D0", "STM32F407", "PC6"), function("CAN1_RX", "STM32F401", "PA11")], [None, None, None]);
    }
}
