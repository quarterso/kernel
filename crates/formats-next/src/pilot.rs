//! Pilot: ArduPilot DataFlash logs, MAVLink .tlog, OpenMDAO case recorder.

use std::collections::BTreeMap;

use crate::sqlite::{Db, Value};
use crate::util::{cstr, get, u64be, u64le};
use crate::{bad, Format, ReadError, Summary};

// ---------- ArduPilot DataFlash ----------

const HEAD1: u8 = 0xA3;
const HEAD2: u8 = 0x95;
const FMT_TYPE: u8 = 0x80;

struct Fmt {
    name: String,
    len: usize,
    format: String,
    labels: Vec<String>,
}

/// Message types (from the FMT messages), message count per type, first and
/// last TimeUS, the firmware banner from the first MSG text, bytes skipped.
pub fn read_dataflash(b: &[u8]) -> Result<Summary, ReadError> {
    let mut s = Summary::new(Format::DataflashBin);
    let mut fmts: BTreeMap<u8, Fmt> = BTreeMap::new();
    fmts.insert(FMT_TYPE, Fmt { name: "FMT".into(), len: 89, format: "BBnNZ".into(), labels: vec![] });
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    let (mut first_us, mut last_us) = (u64::MAX, 0u64);
    let (mut at, mut skipped, mut total) = (0usize, 0u64, 0u64);
    let mut banner: Option<String> = None;
    while at + 3 <= b.len() {
        if b[at] != HEAD1 || b[at + 1] != HEAD2 {
            at += 1;
            skipped += 1;
            continue;
        }
        let t = b[at + 2];
        let Some(f) = fmts.get(&t) else {
            at += 1;
            skipped += 1;
            continue;
        };
        let len = f.len;
        if len < 3 || at + len > b.len() {
            break;
        }
        let body = &b[at + 3..at + len];
        if t == FMT_TYPE {
            let ty = body[0];
            let flen = body[1] as usize;
            let name = cstr(&body[2..6]);
            let format = cstr(&body[6..22]);
            let labels = cstr(&body[22..86]).split(',').map(|x| x.to_string()).collect();
            fmts.insert(ty, Fmt { name, len: flen, format, labels });
        }
        let f = &fmts[&t];
        *counts.entry(f.name.clone()).or_default() += 1;
        total += 1;
        if f.format.starts_with('Q') && f.labels.first().map(|l| l == "TimeUS").unwrap_or(false) && body.len() >= 8 {
            let us = u64le(body, 0)?;
            if us > 0 {
                first_us = first_us.min(us);
                last_us = last_us.max(us);
            }
        }
        if f.name == "MSG" && banner.is_none() && f.format == "QZ" && body.len() >= 72 {
            banner = Some(cstr(&body[8..72]));
        }
        at += len;
    }
    if total <= 1 {
        return Err(bad("no DataFlash messages after the header"));
    }
    s.records = Some(total);
    s.columns = fmts.values().map(|f| f.name.clone()).collect();
    s.version = banner;
    if first_us != u64::MAX {
        s.first_time = Some(format!("{:.6}", first_us as f64 / 1e6));
        s.last_time = Some(format!("{:.6}", last_us as f64 / 1e6));
    }
    let mut busiest: Vec<(&String, &u64)> = counts.iter().collect();
    busiest.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    s.set("message_types", fmts.len());
    s.set("top_messages", busiest.iter().take(5).map(|(n, c)| format!("{n}:{c}")).collect::<Vec<_>>().join(","));
    s.set("skipped_bytes", skipped);
    s.set("trailing_bytes", b.len().saturating_sub(at));
    Ok(s)
}

// ---------- MAVLink .tlog ----------

/// A plausible tlog: 8-byte big-endian microsecond time (2005 to 2100) then
/// a MAVLink v1 (0xFE) or v2 (0xFD) start byte.
pub fn looks_tlog(head: &[u8]) -> bool {
    if head.len() < 10 {
        return false;
    }
    let ts = u64::from_be_bytes(head[0..8].try_into().unwrap());
    (1_100_000_000_000_000..4_100_000_000_000_000).contains(&ts) && (head[8] == 0xFE || head[8] == 0xFD)
}

/// Packets, MAVLink v1 and v2 split, distinct message IDs and systems, first
/// and last log time, and the first HEARTBEAT's vehicle type and autopilot.
/// CRCs are not checked: that needs each message's CRC_EXTRA from its XML.
pub fn read_tlog(b: &[u8]) -> Result<Summary, ReadError> {
    let mut s = Summary::new(Format::MavlinkTlog);
    let (mut at, mut n, mut v1, mut v2, mut signed) = (0usize, 0u64, 0u64, 0u64, 0u64);
    let (mut first, mut last) = (u64::MAX, 0u64);
    let mut ids: BTreeMap<u32, u64> = BTreeMap::new();
    let mut systems: BTreeMap<u8, u64> = BTreeMap::new();
    let mut heartbeat: Option<(u8, u8, u8)> = None;
    while at + 9 <= b.len() {
        let ts = u64be(b, at)?;
        let p = at + 8;
        let (len, sys, msgid, payload_at, total) = match b[p] {
            0xFE => {
                let h = get(b, p, 6)?;
                let len = h[1] as usize;
                (len, h[3], h[5] as u32, p + 6, 6 + len + 2)
            }
            0xFD => {
                let h = get(b, p, 10)?;
                let len = h[1] as usize;
                let sig = if h[2] & 1 != 0 { 13 } else { 0 };
                let id = h[7] as u32 | (h[8] as u32) << 8 | (h[9] as u32) << 16;
                (len, h[5], id, p + 10, 10 + len + 2 + sig)
            }
            x => return Err(bad(format!("byte {p}: {x:#04x} is not a MAVLink start byte"))),
        };
        if p + total > b.len() {
            s.set("cut_short_at", p);
            break;
        }
        if b[p] == 0xFE {
            v1 += 1;
        } else {
            v2 += 1;
            signed += (b[p + 2] & 1) as u64;
        }
        n += 1;
        first = first.min(ts);
        last = last.max(ts);
        *ids.entry(msgid).or_default() += 1;
        *systems.entry(sys).or_default() += 1;
        if msgid == 0 && heartbeat.is_none() {
            // HEARTBEAT: custom_mode u32, type u8, autopilot u8, base_mode u8,
            // system_status u8, mavlink_version u8. v2 may trim trailing zeros.
            let pl = &b[payload_at..payload_at + len];
            let byte = |i: usize| pl.get(i).copied().unwrap_or(0);
            heartbeat = Some((byte(4), byte(5), byte(8)));
        }
        at = p + total;
    }
    if n == 0 {
        return Err(bad("no MAVLink packets"));
    }
    s.records = Some(n);
    s.first_time = Some(format!("{:.6}", first as f64 / 1e6));
    s.last_time = Some(format!("{:.6}", last as f64 / 1e6));
    s.columns = ids.keys().map(|k| k.to_string()).collect();
    s.version = Some(if v2 > 0 { "MAVLink 2".into() } else { "MAVLink 1".into() });
    s.set("v1_packets", v1);
    s.set("v2_packets", v2);
    s.set("signed_packets", signed);
    s.set("systems", systems.keys().map(|k| k.to_string()).collect::<Vec<_>>().join(","));
    if let Some((ty, ap, status)) = heartbeat {
        s.set("heartbeat_type", ty);
        s.set("heartbeat_autopilot", ap);
        s.set("heartbeat_system_status", status);
    }
    Ok(s)
}

// ---------- OpenMDAO case recorder ----------

/// The SQLite case recorder writes these tables (OpenMDAO docs, case reader).
const OPENMDAO_TABLES: [&str; 4] = ["driver_iterations", "driver_metadata", "system_iterations", "solver_iterations"];

pub fn looks_openmdao(head: &[u8]) -> bool {
    // The schema lives on page 1, so its table names are in the head.
    let t = String::from_utf8_lossy(head);
    t.contains("driver_iterations") && t.contains("metadata")
}

/// Record format version and OpenMDAO version from `metadata`, iteration
/// counts per table, first and last driver timestamp.
pub fn read_openmdao(b: &[u8]) -> Result<Summary, ReadError> {
    let db = Db::open(b)?;
    let schema = db.schema()?;
    let mut s = Summary::new(Format::OpenmdaoCases);
    let tables: Vec<_> = schema.iter().filter(|e| e.kind == "table").collect();
    if !tables.iter().any(|t| t.name == "driver_iterations") {
        return Err(bad("no driver_iterations table"));
    }
    let mut total = 0u64;
    for t in &tables {
        let n = db.count(t.root)?;
        s.columns.push(t.name.clone());
        s.set(&format!("rows.{}", t.name), n);
        if OPENMDAO_TABLES.contains(&t.name.as_str()) && t.name.ends_with("_iterations") {
            total += n;
        }
    }
    if let Some(meta) = tables.iter().find(|t| t.name == "metadata") {
        if let Some(row) = db.rows(meta.root, 1)?.first() {
            // CREATE TABLE metadata(format_version INT, openmdao_version TEXT, ...)
            if let Some(Value::Int(v)) = row.first() {
                s.version = Some(format!("format {v}"));
            }
            if let Some(Value::Text(v)) = row.get(1) {
                s.set("openmdao_version", v);
            }
        }
    }
    if let Some(it) = tables.iter().find(|t| t.name == "driver_iterations") {
        // driver_iterations(id, counter, iteration_coordinate, timestamp, ...)
        let rows = db.rows(it.root, usize::MAX)?;
        let ts: Vec<f64> = rows
            .iter()
            .filter_map(|r| match r.get(3) {
                Some(Value::Real(x)) => Some(*x),
                Some(Value::Int(x)) => Some(*x as f64),
                _ => None,
            })
            .collect();
        if let (Some(a), Some(z)) = (ts.iter().cloned().reduce(f64::min), ts.iter().cloned().reduce(f64::max)) {
            s.first_time = Some(format!("{a:.6}"));
            s.last_time = Some(format!("{z:.6}"));
        }
    }
    if db.wal {
        s.set("wal_mode", "true (rows still in the -wal file are not counted)");
    }
    s.records = Some(total);
    Ok(s)
}
