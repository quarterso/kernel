//! Voltage: PlatformIO config, SocketCAN candump logs, Kconfig .config.

use std::collections::BTreeMap;

use crate::util::strip_comment;
use crate::{bad, Format, ReadError, Summary};

// ---------- platformio.ini ----------

pub fn looks_platformio(text: &str) -> bool {
    text.lines().any(|l| l.trim_start().starts_with("[env:")) && text.contains("platform")
}

/// Envs with platform, board and framework; library count per env; the
/// default envs. `${...}` references are kept as written.
pub fn read_platformio(text: &str) -> Result<Summary, ReadError> {
    let mut s = Summary::new(Format::PlatformioIni);
    let mut section = String::new();
    let mut key = String::new();
    let mut sections: Vec<(String, BTreeMap<String, Vec<String>>)> = Vec::new();
    for raw in text.lines() {
        if raw.trim().is_empty() || raw.trim_start().starts_with([';', '#']) {
            continue;
        }
        let indented = raw.starts_with([' ', '\t']);
        let line = strip_comment(raw);
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            sections.push((section.clone(), BTreeMap::new()));
            key.clear();
            continue;
        }
        let Some((_, map)) = sections.last_mut() else { continue };
        if indented && !key.is_empty() && !line.contains('=') {
            // A continuation line of a multi-line value (lib_deps, build_flags).
            if !line.is_empty() {
                map.entry(key.clone()).or_default().push(line.to_string());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            key = k.trim().to_string();
            let v = v.trim();
            let vals = map.entry(key.clone()).or_default();
            if !v.is_empty() {
                vals.extend(v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()));
            }
        }
    }
    let _ = section;
    if !sections.iter().any(|(n, _)| n.starts_with("env")) {
        return Err(bad("no [env] or [env:NAME] section"));
    }
    let common = sections.iter().find(|(n, _)| n == "env").map(|(_, m)| m.clone()).unwrap_or_default();
    let mut envs = 0u64;
    for (name, map) in &sections {
        if let Some(env) = name.strip_prefix("env:") {
            envs += 1;
            s.columns.push(env.to_string());
            let pick = |k: &str| {
                map.get(k).or_else(|| common.get(k)).map(|v| v.join(",")).unwrap_or_default()
            };
            s.set(&format!("env.{env}.platform"), pick("platform"));
            s.set(&format!("env.{env}.board"), pick("board"));
            s.set(&format!("env.{env}.framework"), pick("framework"));
            let libs = map.get("lib_deps").or_else(|| common.get("lib_deps")).map(|v| v.len()).unwrap_or(0);
            s.set(&format!("env.{env}.lib_deps"), libs);
        }
    }
    if let Some((_, p)) = sections.iter().find(|(n, _)| n == "platformio") {
        if let Some(d) = p.get("default_envs") {
            s.set("default_envs", d.join(","));
        }
    }
    s.records = Some(envs);
    Ok(s)
}

// ---------- candump -l ----------

struct Frame<'a> {
    ts: f64,
    iface: &'a str,
    id: u32,
    extended: bool,
    fd: bool,
    rtr: bool,
    len: usize,
}

fn parse_candump_line(line: &str) -> Option<Frame<'_>> {
    let line = line.trim();
    let rest = line.strip_prefix('(')?;
    let (ts, rest) = rest.split_once(')')?;
    let ts: f64 = ts.trim().parse().ok()?;
    let mut parts = rest.split_whitespace();
    let iface = parts.next()?;
    let frame = parts.next()?;
    let (id, data) = frame.split_once('#')?;
    if id.is_empty() || id.len() > 8 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let idv = u32::from_str_radix(id, 16).ok()?;
    let (fd, rtr, payload) = if let Some(d) = data.strip_prefix('#') {
        // CAN FD: one flags nibble, then data.
        (true, false, d.get(1..).unwrap_or(""))
    } else if data.starts_with('R') {
        (false, true, "")
    } else {
        (false, false, data)
    };
    let payload: String = payload.chars().filter(|c| *c != '.').collect();
    if !payload.bytes().all(|c| c.is_ascii_hexdigit()) || payload.len() % 2 != 0 {
        return None;
    }
    Some(Frame { ts, iface, id: idv, extended: id.len() == 8, fd, rtr, len: payload.len() / 2 })
}

pub fn looks_candump(text: &str) -> bool {
    let mut seen = 0;
    for l in text.lines().filter(|l| !l.trim().is_empty()).take(5) {
        if parse_candump_line(l).is_none() {
            return false;
        }
        seen += 1;
    }
    seen > 0
}

/// Frame count, interfaces, distinct IDs (busiest first), error frames,
/// first and last timestamp, duration.
pub fn read_candump(text: &str) -> Result<Summary, ReadError> {
    let mut s = Summary::new(Format::CandumpLog);
    let mut n = 0u64;
    let mut bad_lines = 0u64;
    let (mut first, mut last) = (f64::MAX, f64::MIN);
    let mut ifaces: BTreeMap<String, u64> = BTreeMap::new();
    let mut ids: BTreeMap<u32, u64> = BTreeMap::new();
    let (mut ext, mut fd, mut rtr, mut err, mut bytes) = (0u64, 0u64, 0u64, 0u64, 0u64);
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Some(f) = parse_candump_line(line) else {
            bad_lines += 1;
            continue;
        };
        n += 1;
        first = first.min(f.ts);
        last = last.max(f.ts);
        *ifaces.entry(f.iface.to_string()).or_default() += 1;
        // CAN_ERR_FLAG is 0x20000000 in the 8-digit ID.
        if f.extended && f.id & 0x2000_0000 != 0 {
            err += 1;
            continue;
        }
        *ids.entry(f.id & 0x1FFF_FFFF).or_default() += 1;
        ext += f.extended as u64;
        fd += f.fd as u64;
        rtr += f.rtr as u64;
        bytes += f.len as u64;
    }
    if n == 0 {
        return Err(bad("no candump frames"));
    }
    s.records = Some(n);
    s.columns = ifaces.keys().cloned().collect();
    s.first_time = Some(format!("{first:.6}"));
    s.last_time = Some(format!("{last:.6}"));
    s.set("duration_s", format!("{:.6}", last - first));
    s.set("distinct_ids", ids.len());
    let mut busiest: Vec<(u32, u64)> = ids.into_iter().collect();
    busiest.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let top: Vec<String> = busiest.iter().take(5).map(|(id, c)| format!("{id:03X}:{c}")).collect();
    s.set("top_ids", top.join(","));
    s.set("extended_frames", ext);
    s.set("fd_frames", fd);
    s.set("rtr_frames", rtr);
    s.set("error_frames", err);
    s.set("payload_bytes", bytes);
    s.set("unparsed_lines", bad_lines);
    Ok(s)
}

// ---------- Kconfig .config ----------

pub fn looks_kconfig(base: &str, text: &str) -> bool {
    let hits = text
        .lines()
        .filter(|l| l.starts_with("CONFIG_") && l.contains('=') || (l.starts_with("# CONFIG_") && l.ends_with(" is not set")))
        .count();
    let named = base == ".config" || base.ends_with(".conf") || base.ends_with("defconfig") || base == "autoconf.h";
    (named && hits >= 1) || hits >= 5
}

/// Header line (which kernel or project), counts by kind, board and SoC.
/// Option values other than y/n/m are not returned: strings can hold secrets.
pub fn read_kconfig(text: &str) -> Result<Summary, ReadError> {
    let mut s = Summary::new(Format::KconfigConfig);
    let (mut y, mut m, mut unset, mut strings, mut numbers) = (0u64, 0u64, 0u64, 0u64, 0u64);
    for line in text.lines().take(6) {
        let t = line.trim_start_matches('#').trim();
        if t.ends_with("Configuration") {
            s.version = Some(t.to_string());
            break;
        }
    }
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("# CONFIG_") {
            if rest.ends_with(" is not set") {
                unset += 1;
            }
            continue;
        }
        let Some(rest) = line.strip_prefix("CONFIG_") else { continue };
        let Some((name, v)) = rest.split_once('=') else { continue };
        s.columns.push(name.to_string());
        match v {
            "y" => y += 1,
            "m" => m += 1,
            "n" => unset += 1,
            v if v.starts_with('"') => {
                strings += 1;
                // Board and SoC names are not secret, and they say what was built.
                if matches!(name, "BOARD" | "SOC" | "SOC_SERIES" | "ARCH" | "KERNEL_BIN_NAME") {
                    s.set(&name.to_ascii_lowercase(), v.trim_matches('"'));
                }
            }
            _ => numbers += 1,
        }
    }
    if s.columns.is_empty() && unset == 0 {
        return Err(bad("no CONFIG_ lines"));
    }
    s.records = Some(y + m + strings + numbers);
    s.set("enabled_y", y);
    s.set("module_m", m);
    s.set("not_set", unset);
    s.set("strings", strings);
    s.set("numbers", numbers);
    Ok(s)
}
