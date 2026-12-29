//! Exported BLE and USB sniffer files: `kernel-cli sniff FILE`.
//!
//! BLE: btsnoop of the host's side (Android "HCI snoop log", BlueZ `btmon -w`), pcap or pcapng with HCI H4 (187, 201),
//! and over the air with LE link layer (251, 256) or the nRF Sniffer (272). Shown: commands and events, advertisers and
//! their names, connections and disconnections, ATT reads, writes and notifications. Over the air the CRC of each packet
//! is worked (the CRC start of a connection is taken from its CONNECT_IND, when the file has it).
//!
//! USB: pcap or pcapng from Linux usbmon (189, 220) and from USBPcap on Windows (249). Shown: each transfer, the setup
//! requests, the vendor and product of each device, and the transfers that failed.
//!
//! FAIL: a command or event status that is not success, a disconnection that no side asked for, an ATT error (other than
//! "attribute not found", which ends every discovery), a wrong CRC, a USB stall or error. A file that is cut, a packet
//! that cannot be read and a CRC whose start is not known are Not checked. Encrypted data is not read.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::{BTreeMap, BTreeSet};

use crate::capfile::{self, BTSNOOP_H1, BTSNOOP_H4, BTSNOOP_MONITOR, Packet};
use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli sniff FILE [--list N] [--only TEXT] [--json]\n\n  FILE   btsnoop, or pcap/pcapng of HCI (187, 201), BLE link layer (251, 256, 272) or USB (189, 220, 249)\n  --list N     show the first N records (40)\n  --only TEXT  show only the records that hold this text\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Default)]
struct State {
    /// What each record says, with its number.
    records: Vec<(usize, i128, String)>,
    /// Failures: what, and the record numbers.
    bad: BTreeMap<String, Vec<usize>>,
    unread: BTreeMap<String, usize>,
    /// Advertisers and USB devices: address, and what is known of it.
    devices: BTreeMap<String, BTreeSet<String>>,
    /// L2CAP PDUs that came in pieces, by connection handle and direction.
    parts: BTreeMap<(u16, bool), Vec<u8>>,
    /// CRC start of each access address, from CONNECT_IND.
    crc_init: BTreeMap<u32, u32>,
    crc_right: usize,
    crc_unknown: usize,
    /// Connections (access addresses) whose encryption was asked for: what follows is not plain text.
    encrypted: BTreeSet<u32>,
    unread_encrypted: usize,
    /// Data of channels whose protocol is not read, and signalling commands that are not.
    unread_channels: usize,
    unread_signals: usize,
    /// Data packets of a connection whose start is not in the file.
    unread_unseen: usize,
    /// HCI events whose meaning is not read, so that a failure in them is not seen.
    unread_events: BTreeMap<u8, usize>,
    /// USB transfers waiting for their answer: id to the setup bytes.
    setups: BTreeMap<u64, [u8; 8]>,
}

impl State {
    fn fail(&mut self, what: String, n: usize) {
        self.bad.entry(what).or_default().push(n);
    }
}

fn le16(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

fn le32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from(le16(b, i)?) | u32::from(le16(b, i + 2)?) << 16)
}

fn hex(b: &[u8]) -> String {
    let mut s = b.iter().take(32).map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ");
    if b.len() > 32 {
        s += &format!(" ... ({} bytes)", b.len());
    }
    s
}

/// A Bluetooth address is sent low byte first and written high byte first.
fn address(b: &[u8]) -> String {
    b.iter().rev().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(":")
}

/// The local name in advertising data.
fn ad_name(mut d: &[u8]) -> Option<String> {
    while d.len() >= 2 {
        let n = usize::from(d[0]);
        if n == 0 || n >= d.len() {
            break;
        }
        if matches!(d[1], 8 | 9) {
            return Some(String::from_utf8_lossy(&d[2..=n]).chars().filter(|c| !c.is_control()).collect());
        }
        d = &d[n + 1..];
    }
    None
}

fn reason(c: u8) -> &'static str {
    match c {
        0x00 => "success",
        0x02 => "unknown connection",
        0x05 => "authentication failure",
        0x06 => "PIN or key missing",
        0x07 => "memory exceeded",
        0x08 => "supervision timeout",
        0x0C => "command disallowed",
        0x11 => "unsupported feature",
        0x12 => "invalid parameters",
        0x13 => "the other side ended the connection",
        0x14 => "the other side is low on resources",
        0x15 => "the other side is powering off",
        0x16 => "this side ended the connection",
        0x1A => "unsupported remote feature",
        0x22 => "link layer response timeout",
        0x28 => "instant passed",
        0x3B => "unacceptable connection parameters",
        0x3D => "MIC failure (wrong key)",
        0x3E => "the connection was never established",
        _ => "another error",
    }
}

fn asked_for(c: u8) -> bool {
    matches!(c, 0x13 | 0x14 | 0x15 | 0x16)
}

fn command(op: u16) -> String {
    let name = match op {
        0x0406 => "Disconnect",
        0x0C01 => "Set Event Mask",
        0x0C03 => "Reset",
        0x1001 => "Read Local Version",
        0x1009 => "Read BD_ADDR",
        0x2001 => "LE Set Event Mask",
        0x2002 => "LE Read Buffer Size",
        0x2006 => "LE Set Advertising Parameters",
        0x2008 => "LE Set Advertising Data",
        0x2009 => "LE Set Scan Response Data",
        0x200A => "LE Set Advertising Enable",
        0x200B => "LE Set Scan Parameters",
        0x200C => "LE Set Scan Enable",
        0x200D => "LE Create Connection",
        0x2013 => "LE Connection Update",
        0x2016 => "LE Read Remote Features",
        0x2019 => "LE Start Encryption",
        _ => return format!("command 0x{op:04X}"),
    };
    name.to_string()
}

fn att(p: &[u8], n: usize, s: &mut State) -> String {
    let Some(&op) = p.first() else { return "ATT, empty".into() };
    let handle = || le16(p, 1).map_or_else(String::new, |h| format!(" handle 0x{h:04X}"));
    let value = |from: usize| p.get(from..).map_or_else(String::new, |v| format!(" value {}", hex(v)));
    match op {
        0x01 => {
            let (req, h, code) = (p.get(1).copied().unwrap_or(0), le16(p, 2).unwrap_or(0), p.get(4).copied().unwrap_or(0));
            let why = match code {
                1 => "invalid handle",
                2 => "read not permitted",
                3 => "write not permitted",
                5 => "insufficient authentication",
                6 => "request not supported",
                8 => "insufficient authorization",
                0x0A => "attribute not found",
                0x0D => "invalid value length",
                0x0F => "insufficient encryption",
                _ => "another error",
            };
            if code != 0x0A {
                s.fail(format!("ATT error {why} (request 0x{req:02X}, handle 0x{h:04X})"), n);
            }
            format!("ATT error to request 0x{req:02X} handle 0x{h:04X}: {why} (0x{code:02X})")
        }
        0x02 => format!("ATT MTU request {}", le16(p, 1).unwrap_or(0)),
        0x03 => format!("ATT MTU response {}", le16(p, 1).unwrap_or(0)),
        0x04 => "ATT find information request".into(),
        0x05 => "ATT find information response".into(),
        0x08 => "ATT read by type request".into(),
        0x09 => "ATT read by type response".into(),
        0x0A => format!("ATT read request{}", handle()),
        0x0B => format!("ATT read response{}", value(1)),
        0x10 => "ATT read by group type request".into(),
        0x11 => "ATT read by group type response".into(),
        0x12 => format!("ATT write request{}{}", handle(), value(3)),
        0x13 => "ATT write response".into(),
        0x52 => format!("ATT write command{}{}", handle(), value(3)),
        0x1B => format!("ATT notification{}{}", handle(), value(3)),
        0x1D => format!("ATT indication{}{}", handle(), value(3)),
        0x1E => "ATT indication confirmed".into(),
        v => format!("ATT opcode 0x{v:02X}: {}", hex(&p[1..])),
    }
}

/// The signalling commands of one frame: each is code, id, length and data.
fn signalling(mut p: &[u8], n: usize, s: &mut State) -> String {
    let mut said = vec![];
    while !p.is_empty() {
        let (Some(&code), Some(len)) = (p.first(), le16(p, 2)) else {
            s.unread_signals += 1;
            said.push("a cut command".to_string());
            break;
        };
        let Some(data) = p.get(4..4 + usize::from(len)) else {
            s.unread_signals += 1;
            said.push("a cut command".to_string());
            break;
        };
        // Where the result of an answer stands in its data.
        let answer = match code {
            0x03 => Some(("connection", 4)),
            0x05 => Some(("configuration", 4)),
            0x0D => Some(("channel creation", 4)),
            0x13 => Some(("connection parameter update", 0)),
            0x15 => Some(("credit based connection", 8)),
            0x18 => Some(("enhanced credit based connection", 6)),
            0x1A => Some(("reconfiguration", 0)),
            _ => None,
        };
        match answer {
            Some((what, at)) => match le16(data, at) {
                // A connection answer of 1 says that the outcome comes later.
                Some(r) if r != 0 && !(code == 0x03 && r == 1) => {
                    s.fail(format!("L2CAP {what} refused (result 0x{r:04X})"), n);
                    said.push(format!("{what} refused, result 0x{r:04X}"));
                }
                Some(_) => said.push(format!("{what} answered")),
                None => {
                    s.unread_signals += 1;
                    said.push(format!("a cut {what} answer"));
                }
            },
            None if code == 0x01 => {
                s.fail("L2CAP command rejected".into(), n);
                said.push("command rejected".into());
            }
            None if matches!(code, 0x02 | 0x04 | 0x06..=0x0C | 0x0E..=0x12 | 0x14 | 0x16 | 0x17 | 0x19) => said.push(format!("command 0x{code:02X}")),
            None => {
                s.unread_signals += 1;
                said.push(format!("command 0x{code:02X}, not read"));
            }
        }
        p = &p[4 + usize::from(len)..];
    }
    format!("L2CAP signalling: {}", said.join(", "))
}

/// An L2CAP frame, or a piece of one. `first` says that the frame starts here.
fn l2cap(handle: u16, sent: bool, first: bool, d: &[u8], n: usize, s: &mut State) -> String {
    let mut buf = if first { vec![] } else { s.parts.remove(&(handle, sent)).unwrap_or_default() };
    if !first && buf.is_empty() {
        return "a later piece of a frame whose start is not in the file".into();
    }
    buf.extend_from_slice(d);
    let Some(len) = le16(&buf, 0).map(usize::from) else {
        s.parts.insert((handle, sent), buf);
        return "the first bytes of a frame".into();
    };
    if buf.len() < len + 4 {
        let t = format!("a piece of a frame, {} of {} bytes", buf.len(), len + 4);
        s.parts.insert((handle, sent), buf);
        return t;
    }
    let (cid, p) = (le16(&buf, 2).unwrap_or(0), &buf[4..len + 4]);
    match cid {
        4 => att(p, n, s),
        // Signalling: channel 1 of classic Bluetooth, channel 5 of low energy.
        1 | 5 => signalling(p, n, s),
        6 | 7 => {
            let op = p.first().copied().unwrap_or(0);
            if op == 0x05 {
                let why = p.get(1).copied().unwrap_or(0);
                s.fail(format!("pairing failed (reason 0x{why:02X})"), n);
                format!("pairing failed, reason 0x{why:02X}")
            } else {
                format!("security manager (pairing) opcode 0x{op:02X}")
            }
        }
        v => {
            s.unread_channels += 1;
            format!("L2CAP channel 0x{v:04X}, not read: {}", hex(p))
        }
    }
}

fn event(d: &[u8], n: usize, s: &mut State) -> Option<String> {
    let code = *d.first()?;
    let p = d.get(2..2 + usize::from(*d.get(1)?))?;
    Some(match code {
        0x05 => {
            let (status, h, why) = (*p.first()?, le16(p, 1)?, *p.get(3)?);
            if status == 0 && !asked_for(why) {
                s.fail(format!("disconnected: {}", reason(why)), n);
            }
            format!("disconnected handle {h}: {} (0x{why:02X})", reason(why))
        }
        0x0E => {
            let (op, status) = (le16(p, 1)?, p.get(3).copied().unwrap_or(0));
            if status != 0 {
                s.fail(format!("{} failed: {}", command(op), reason(status)), n);
            }
            format!("complete: {}, {} (0x{status:02X})", command(op), reason(status))
        }
        0x0F => {
            let (status, op) = (*p.first()?, le16(p, 2)?);
            if status != 0 {
                s.fail(format!("{} failed: {}", command(op), reason(status)), n);
            }
            format!("status: {}, {} (0x{status:02X})", command(op), reason(status))
        }
        // Events that carry the outcome of something as their first byte.
        0x03 | 0x06 | 0x07 | 0x0B | 0x0C | 0x30 | 0x36 | 0x59 => {
            let status = *p.first()?;
            let name = match code {
                0x03 => "connection",
                0x06 => "authentication",
                0x07 => "remote name request",
                0x0B => "read remote features",
                0x0C => "read remote version",
                0x30 => "encryption key refresh",
                0x36 => "simple pairing",
                _ => "encryption change",
            };
            if status != 0 {
                s.fail(format!("{name} failed: {}", reason(status)), n);
            }
            format!("{name}: {} (0x{status:02X})", reason(status))
        }
        0x10 => {
            s.fail("hardware error".into(), n);
            format!("hardware error 0x{:02X}", p.first().copied().unwrap_or(0))
        }
        0x3E => match *p.first()? {
            0x01 | 0x0A => {
                let (status, h, role, a) = (*p.get(1)?, le16(p, 2)?, *p.get(4)?, p.get(6..12)?);
                if status != 0 {
                    s.fail(format!("connection failed: {}", reason(status)), n);
                    format!("connection to {} failed: {}", address(a), reason(status))
                } else {
                    s.devices.entry(address(a)).or_default().insert("connected".into());
                    format!("connected to {} handle {h} as {}", address(a), if role == 0 { "central" } else { "peripheral" })
                }
            }
            0x02 => {
                // One report to an event is what controllers send; more are told and not split.
                let (count, a, len) = (*p.get(1)?, p.get(4..10)?, usize::from(*p.get(10)?));
                let data = p.get(11..11 + len)?;
                let rssi = p.get(11 + len).map(|&v| v as i8);
                let dev = s.devices.entry(address(a)).or_default();
                let name = ad_name(data);
                if let Some(nm) = &name {
                    dev.insert(format!("name \"{nm}\""));
                }
                dev.insert("advertises".into());
                let more = if count > 1 { format!(" (and {} more reports)", count - 1) } else { String::new() };
                format!("advertising report {}{}{}{more}", address(a), name.map_or_else(String::new, |v| format!(" \"{v}\"")), rssi.map_or_else(String::new, |r| format!(" {r} dBm")))
            }
            sub @ (0x03 | 0x04 | 0x08 | 0x09 | 0x0C) => {
                let status = *p.get(1)?;
                if status != 0 {
                    s.fail(format!("LE operation 0x{sub:02X} failed: {}", reason(status)), n);
                }
                format!("LE event 0x{sub:02X}: {} (0x{status:02X})", reason(status))
            }
            // These carry no outcome.
            sub @ (0x05 | 0x06 | 0x07 | 0x0B | 0x14) => format!("LE event 0x{sub:02X}"),
            sub => {
                *s.unread_events.entry(0x3E).or_default() += 1;
                format!("LE event 0x{sub:02X}, not read")
            }
        },
        0x13 => "packets completed".into(),
        0x08 => {
            let status = *p.first()?;
            if status != 0 {
                s.fail(format!("encryption failed: {}", reason(status)), n);
            }
            format!("encryption change: {}", reason(status))
        }
        v => {
            *s.unread_events.entry(v).or_default() += 1;
            format!("event 0x{v:02X}, not read: {}", hex(p))
        }
    })
}

/// One HCI packet of a kind (1 command, 2 ACL data, 4 event) in the direction given.
fn hci(kind: u8, sent: bool, d: &[u8], n: usize, s: &mut State) -> Option<String> {
    let way = if sent { "host >" } else { "host <" };
    let what = match kind {
        1 => {
            let op = le16(d, 0)?;
            format!("{}: {}", command(op), hex(d.get(3..3 + usize::from(*d.get(2)?))?))
        }
        2 => {
            let (h, len) = (le16(d, 0)?, usize::from(le16(d, 2)?));
            let body = d.get(4..4 + len)?;
            format!("handle {} {}", h & 0x0FFF, l2cap(h & 0x0FFF, sent, h >> 12 & 3 != 1, body, n, s))
        }
        4 => event(d, n, s)?,
        v => {
            s.unread_channels += 1;
            format!("HCI packet of kind {v}, not read")
        }
    };
    Some(format!("{way} {what}"))
}

/// The CRC of a link layer packet as the three bytes that follow it on the air (read low byte first). `init` is 0x555555
/// for advertising channels and the CRCInit of the connection for data.
pub fn crc24(init: u32, pdu: &[u8]) -> u32 {
    // The reflected form of x^24 + x^10 + x^9 + x^6 + x^4 + x^3 + x + 1.
    let mut crc = (0..24).fold(0u32, |v, i| v | (init >> i & 1) << (23 - i));
    for &byte in pdu {
        for i in 0..8 {
            let feed = (crc ^ u32::from(byte >> i)) & 1;
            crc >>= 1;
            if feed != 0 {
                crc ^= 0x00DA_6000;
            }
        }
    }
    crc
}

const ADVERTISING: u32 = 0x8E89_BED6;

/// A link layer packet: access address, header, payload, CRC. `crc_said` is what the sniffer says of the CRC.
fn ll(d: &[u8], crc_said: Option<bool>, plain: Option<bool>, n: usize, s: &mut State) -> Option<String> {
    let aa = le32(d, 0)?;
    let head = *d.get(4)?;
    let len = usize::from(*d.get(5)?);
    let p = d.get(6..6 + len)?;
    let adv = aa == ADVERTISING;
    let init = if adv { Some(0x0055_5555) } else { s.crc_init.get(&aa).copied() };
    let on_air = d.get(6 + len..9 + len).map(|c| u32::from(c[0]) | u32::from(c[1]) << 8 | u32::from(c[2]) << 16);
    let right = match (init, on_air, crc_said) {
        (Some(i), Some(c), _) => Some(crc24(i, &d[4..6 + len]) == c),
        (_, _, said) => said,
    };
    match right {
        Some(true) => s.crc_right += 1,
        Some(false) => s.fail("wrong CRC".into(), n),
        None => s.crc_unknown += 1,
    }
    if right == Some(false) {
        return Some("a packet with a wrong CRC, not read".into());
    }
    if adv {
        let kind = head & 0x0F;
        let name_of = ["ADV_IND", "ADV_DIRECT_IND", "ADV_NONCONN_IND", "SCAN_REQ", "SCAN_RSP", "CONNECT_IND", "ADV_SCAN_IND", "ADV_EXT_IND"].get(usize::from(kind)).copied().unwrap_or("unknown");
        return Some(match kind {
            0 | 1 | 2 | 4 | 6 => {
                let a = p.get(..6)?;
                let name = if kind == 1 { None } else { ad_name(&p[6..]) };
                let dev = s.devices.entry(address(a)).or_default();
                dev.insert("advertises".into());
                if let Some(nm) = &name {
                    dev.insert(format!("name \"{nm}\""));
                }
                format!("{name_of} {}{}", address(a), name.map_or_else(String::new, |v| format!(" \"{v}\"")))
            }
            3 => format!("SCAN_REQ from {} to {}", address(p.get(..6)?), address(p.get(6..12)?)),
            5 => {
                let (from, to, a) = (p.get(..6)?, p.get(6..12)?, le32(p, 12)?);
                let ci = p.get(16..19)?;
                s.crc_init.insert(a, u32::from(ci[0]) | u32::from(ci[1]) << 8 | u32::from(ci[2]) << 16);
                s.devices.entry(address(to)).or_default().insert("connected".into());
                format!("CONNECT_IND from {} to {}, access address {a:08X}", address(from), address(to))
            }
            _ => format!("{name_of}: {}", hex(p)),
        });
    }
    let control = if head & 3 == 3 { p.first().copied() } else { None };
    // A sniffer that says what it decrypted is believed; else the connection must have been seen from its start.
    if !p.is_empty() {
        match plain {
            Some(false) => {
                s.unread_encrypted += 1;
                return Some(format!("encrypted data, {} bytes, not read", p.len()));
            }
            None if !s.crc_init.contains_key(&aa) => {
                s.unread_unseen += 1;
                return Some(format!("data of a connection whose start is not in the file, {} bytes, not read", p.len()));
            }
            // Between the request to encrypt and its answer only these are plain.
            None if s.encrypted.contains(&aa) && !matches!(control, Some(0x04 | 0x05 | 0x0D | 0x11)) => {
                s.unread_encrypted += 1;
                return Some(format!("encrypted data, {} bytes, not read", p.len()));
            }
            _ => {}
        }
    }
    match control {
        Some(0x03) => {
            s.encrypted.insert(aa);
        }
        Some(0x0D | 0x11) => {
            s.encrypted.remove(&aa);
            let why = p.get(if control == Some(0x11) { 2 } else { 1 }).copied().unwrap_or(0);
            s.fail(format!("link layer request rejected: {}", reason(why)), n);
        }
        _ => {}
    }
    Some(match head & 3 {
        1 if p.is_empty() => "empty data packet".into(),
        3 => {
            let op = p.first().copied().unwrap_or(0xFF);
            match op {
                0x02 => {
                    let why = p.get(1).copied().unwrap_or(0);
                    if !asked_for(why) {
                        s.fail(format!("disconnected: {}", reason(why)), n);
                    }
                    format!("LL terminate: {} (0x{why:02X})", reason(why))
                }
                0x00 => "LL connection update".into(),
                0x01 => "LL channel map".into(),
                0x03 => "LL encryption request".into(),
                0x05 => "LL start encryption".into(),
                0x0C => "LL version".into(),
                0x14 => "LL length request".into(),
                v => format!("LL control 0x{v:02X}"),
            }
        }
        llid => l2cap(0, false, llid == 2, p, n, s),
    })
}

// ---- USB

fn utf16(d: &[u8]) -> String {
    let units: Vec<u16> = d.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units).chars().filter(|c| !c.is_control()).collect()
}

fn request(sp: &[u8; 8]) -> String {
    let (kind, req, value, index, len) = (sp[0], sp[1], u16::from_le_bytes([sp[2], sp[3]]), u16::from_le_bytes([sp[4], sp[5]]), u16::from_le_bytes([sp[6], sp[7]]));
    if kind & 0x60 != 0 {
        return format!("{} request 0x{req:02X} value 0x{value:04X} index 0x{index:04X} length {len}", if kind & 0x60 == 0x20 { "class" } else { "vendor" });
    }
    let name = match req {
        0 => "GET_STATUS",
        1 => "CLEAR_FEATURE",
        3 => "SET_FEATURE",
        5 => return format!("SET_ADDRESS {value}"),
        6 => {
            let what = match value >> 8 {
                1 => "device",
                2 => "configuration",
                3 => "string",
                6 => "device qualifier",
                0x0F => "BOS",
                0x22 => "HID report",
                _ => "other",
            };
            return format!("GET_DESCRIPTOR {what} {} length {len}", value & 0xFF);
        }
        9 => return format!("SET_CONFIGURATION {value}"),
        11 => return format!("SET_INTERFACE {index} alternate {value}"),
        _ => return format!("standard request 0x{req:02X}"),
    };
    name.to_string()
}

struct Urb {
    id: u64,
    done: bool,
    kind: u8,
    endpoint: u8,
    bus: u16,
    device: u16,
    status: i64,
    setup: Option<[u8; 8]>,
    data: Vec<u8>,
}

fn urb(p: &Packet) -> Option<Urb> {
    let d = &p.data;
    if p.link == 249 {
        // USBPcap: a header of its own length, the stage of a control transfer at byte 27.
        let head = usize::from(le16(d, 0)?);
        let id = u64::from(le32(d, 2)?) | u64::from(le32(d, 6)?) << 32;
        let status = i64::from(le32(d, 10)?);
        let (done, bus, device, endpoint, kind) = (*d.get(16)? & 1 == 1, le16(d, 17)?, le16(d, 19)?, *d.get(21)?, *d.get(22)?);
        let len = usize::try_from(le32(d, 23)?).ok()?;
        let data = d.get(head..head.checked_add(len)?)?.to_vec();
        let setup_stage = kind == 2 && !done && head >= 28 && d.get(27) == Some(&0);
        let setup = if setup_stage { data.get(..8).and_then(|v| v.try_into().ok()) } else { None };
        let data = if setup_stage { data.get(8..).unwrap_or(&[]).to_vec() } else { data };
        return Some(Urb { id, done, kind, endpoint, bus, device, status, setup, data });
    }
    // usbmon: 48 bytes of header, 64 for the memory-mapped form.
    let head = if p.link == 220 { 64 } else { 48 };
    if d.len() < head {
        return None;
    }
    let id = u64::from(le32(d, 0)?) | u64::from(le32(d, 4)?) << 32;
    let done = d[8] != b'S';
    // usbmon numbers isochronous 0, interrupt 1, control 2, bulk 3, as USBPcap does.
    let setup = (d[14] == 0).then(|| d[40..48].try_into().unwrap_or_default());
    let status = if done { i64::from(le32(d, 28)? as i32) } else { 0 };
    Some(Urb { id, done, kind: d[9], endpoint: d[10], bus: le16(d, 12)?, device: u16::from(d[11]), status, setup, data: d[head..].to_vec() })
}

fn usb(p: &Packet, n: usize, s: &mut State) -> Option<String> {
    let u = urb(p)?;
    let dev = format!("{}.{}", u.bus, u.device);
    let kind = ["isochronous", "interrupt", "control", "bulk"].get(usize::from(u.kind)).copied().unwrap_or("other");
    let way = if u.endpoint & 0x80 != 0 { "in" } else { "out" };
    let mut t = format!("device {dev} endpoint {} {kind} {way}", u.endpoint & 0x7F);
    if !u.done {
        // An id is used again for the next request: what was asked before under it is over.
        s.setups.remove(&u.id);
    }
    if let Some(sp) = u.setup.filter(|_| u.kind == 2) {
        s.setups.insert(u.id, sp);
        t += &format!(": {}", request(&sp));
    }
    // -2 and -104 are a transfer the driver took back; -115 is one still going.
    let gone = p.link != 249 && matches!(u.status, -2 | -104 | -115);
    if u.status != 0 && !gone {
        let why = if p.link == 249 {
            if u.status == 0xC000_0004 { "stall".to_string() } else { format!("USBD status 0x{:08X}", u.status) }
        } else {
            match u.status {
                -32 => "stall".to_string(),
                -71 => "protocol error".into(),
                -75 => "babble (too much data)".into(),
                -84 => "CRC or timeout error".into(),
                -110 => "timed out".into(),
                -19 | -108 => "the device is gone".into(),
                v => format!("error {v}"),
            }
        };
        s.fail(format!("USB device {dev} endpoint 0x{:02X}: {why}", u.endpoint), n);
        t += &format!("  FAILED: {why}");
    } else if gone && u.done {
        t += "  (taken back)";
    }
    if !u.data.is_empty() {
        let asked = if u.done && u.kind == 2 { s.setups.remove(&u.id) } else { None };
        match asked {
            Some(sp) if sp[0] == 0x80 && sp[1] == 6 && sp[3] == 1 && u.data.len() >= 12 => {
                let (vid, pid) = (le16(&u.data, 8)?, le16(&u.data, 10)?);
                s.devices.entry(format!("USB {dev}")).or_default().insert(format!("vendor 0x{vid:04X} product 0x{pid:04X}"));
                t += &format!(": device descriptor, vendor 0x{vid:04X} product 0x{pid:04X}");
            }
            Some(sp) if sp[0] == 0x80 && sp[1] == 6 && sp[3] == 3 && sp[2] != 0 => {
                let text = utf16(u.data.get(2..)?);
                s.devices.entry(format!("USB {dev}")).or_default().insert(format!("string {} \"{text}\"", sp[2]));
                t += &format!(": string \"{text}\"");
            }
            _ => t += &format!(": {}", hex(&u.data)),
        }
    }
    let stage = if u.done { "done " } else { "ask  " };
    Some(format!("{stage}{t}"))
}

fn one(p: &Packet, n: usize, s: &mut State) -> Result<String, String> {
    let d = &p.data;
    let cut = || "a packet is too short for its kind".to_string();
    let said = match p.link {
        BTSNOOP_H4 | 187 => hci(*d.first().ok_or_else(cut)?, if p.link == 187 { matches!(d.first(), Some(1)) } else { p.flags & 1 == 0 }, d.get(1..).ok_or_else(cut)?, n, s),
        201 => {
            let sent = d.get(..4).ok_or_else(cut)?.iter().all(|&b| b == 0);
            hci(*d.get(4).ok_or_else(cut)?, sent, d.get(5..).ok_or_else(cut)?, n, s)
        }
        BTSNOOP_H1 => {
            let sent = p.flags & 1 == 0;
            let kind = if p.flags & 2 == 0 { 2 } else if sent { 1 } else { 4 };
            hci(kind, sent, d, n, s)
        }
        BTSNOOP_MONITOR => match p.flags & 0xFFFF {
            2 => hci(1, true, d, n, s),
            3 => hci(4, false, d, n, s),
            4 => hci(2, true, d, n, s),
            5 => hci(2, false, d, n, s),
            v => Some(format!("monitor record of kind {v}")),
        },
        251 => ll(d, None, None, n, s),
        256 => {
            let flags = le16(d, 8).ok_or_else(cut)?;
            ll(d.get(10..).ok_or_else(cut)?, (flags & 0x0400 != 0).then_some(flags & 0x0800 != 0), (flags & 0x0008 != 0).then_some(true), n, s)
        }
        272 => {
            // Board, payload length, version, counter, kind; then header length, flags, channel, signal, counter, time.
            let (version, id) = (*d.get(3).ok_or_else(cut)?, *d.get(6).ok_or_else(cut)?);
            if !matches!(version, 2 | 3) {
                return Err(format!("nRF Sniffer protocol version {version} is not read (2 and 3 are)"));
            }
            if !matches!(id, 0x02 | 0x06) {
                return Ok("a message of the sniffer itself".into());
            }
            let flags = *d.get(8).ok_or_else(cut)?;
            let ok = flags & 1 != 0;
            // In a data packet, bit 2 says encrypted and bit 3 that the sniffer decrypted it and the MIC was right.
            let plain = (id == 0x06 && flags & 0x04 != 0).then_some(flags & 0x08 != 0);
            // The sniffer's own CRC verdict stands: it saw the bytes of the air.
            let frame = d.get(17..).ok_or_else(cut)?;
            if ok { ll(frame, Some(true), plain, n, s) } else { s.fail("wrong CRC".into(), n); Some("a packet with a wrong CRC, not read".into()) }
        }
        189 | 220 | 249 => usb(p, n, s),
        v => return Err(format!("link type {v} is not a BLE or USB capture")),
    };
    said.ok_or_else(cut)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["list", "only"], &["json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let list = o.one("list")?.map_or(Ok(40), |v| v.parse::<usize>().map_err(|_| format!("--list: {v} is not a whole number")))?;
    let only = o.one("only")?;
    let cap = capfile::open(path)?;
    if let Some(p) = cap.packets.first() {
        if !matches!(p.link, BTSNOOP_H1 | BTSNOOP_H4 | BTSNOOP_MONITOR | 187 | 201 | 251 | 256 | 272 | 189 | 220 | 249) {
            return Err(format!("link type {} is not a BLE or USB capture. For network captures use kernel-cli packets", p.link));
        }
    }
    let mut s = State::default();
    let t0 = cap.packets.first().map_or(0, |p| p.ns);
    for (i, p) in cap.packets.iter().enumerate() {
        if p.data.len() < p.orig {
            *s.unread.entry("a packet was cut to the capture's size limit".into()).or_default() += 1;
        }
        match one(p, i + 1, &mut s) {
            Ok(t) => s.records.push((i + 1, p.ns - t0, t)),
            Err(e) => *s.unread.entry(e).or_default() += 1,
        }
    }
    let shown: Vec<String> = s.records.iter().filter(|r| only.is_none_or(|w| r.2.contains(w))).map(|(n, t, x)| format!("{n:>6} {:>11.6} {x}", *t as f64 / 1e9)).collect();
    let mut facts = vec![("records".to_string(), format!("{} in the file", cap.packets.len()))];
    for (a, what) in &s.devices {
        facts.push((format!("device {a}"), what.iter().cloned().collect::<Vec<_>>().join(", ")));
    }
    if s.crc_right > 0 {
        facts.push(("packets with a right CRC".into(), s.crc_right.to_string()));
    }
    let mut lines = vec![];
    match &cap.cut {
        Some(why) => lines.push(Line::open("The file is whole", why.clone())),
        None => lines.push(Line::new(verdict("The file is whole", None, format!("{} {} records", cap.packets.len(), cap.kind), None, None, "", answer(true)), "")),
    }
    if s.unread_encrypted > 0 {
        lines.push(Line::open("Encrypted data", format!("{} packets are encrypted: what they did is not seen", s.unread_encrypted)));
    }
    if s.unread_channels > 0 {
        lines.push(Line::open("Every channel is read", format!("{} packets of protocols that are not read: a failure in them would not be seen", s.unread_channels)));
    }
    if s.unread_signals > 0 {
        lines.push(Line::open("Every signalling command is read", format!("{} commands are not read", s.unread_signals)));
    }
    if s.unread_unseen > 0 {
        lines.push(Line::open("Data of connections not seen from the start", format!("{} packets are not read: whether they are encrypted is not known", s.unread_unseen)));
    }
    for (code, n) in &s.unread_events {
        lines.push(Line::open("Every event is read", format!("{n} events of kind 0x{code:02X} are not read: a failure in them would not be seen")));
    }
    for (why, n) in &s.unread {
        lines.push(Line::open("Every record is read", format!("{n} records: {why}")));
    }
    if s.crc_unknown > 0 {
        lines.push(Line::open("CRC of data packets", format!("{} packets of a connection whose CONNECT_IND is not in the file", s.crc_unknown)));
    }
    if s.bad.is_empty() {
        let what = "No failed operation in the capture";
        // What was cut, encrypted or not read can hold one.
        let whole = lines.iter().all(|l| l.v.answer.word() == "PASS");
        lines.push(if whole { Line::new(verdict(what, None, "none seen".into(), None, None, "", answer(true)), "") } else { Line::open(what, "none was seen, and not all of the capture was read") });
    }
    for (what, at) in &s.bad {
        let found = format!("{} times: record {}", at.len(), at.iter().take(10).map(ToString::to_string).collect::<Vec<_>>().join(", "));
        lines.push(Line::new(verdict(what, None, found, None, None, "", answer(false)), ""));
    }
    let out = Out { title: format!("Sniffer capture {}", field::name_of(path)), head: vec![], facts, lines, notes: vec!["what is in the file is read; encrypted data is not read".into()], differs: false };
    if o.flag("json") {
        return Ok(field::finish_with(&out, true, vec![("records", serde_json::json!(shown.iter().take(list).collect::<Vec<_>>()))]));
    }
    let (text, code) = field::finish(&out, false);
    let mut body = shown.iter().take(list).map(|x| format!("{x}\n")).collect::<String>();
    if shown.len() > list {
        body += &format!("  ... {} more (--list N shows more)\n", shown.len() - list);
    }
    Ok((format!("{body}{text}"), code))
}
