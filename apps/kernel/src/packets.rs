//! Packet captures of a networked device: `kernel-cli packets FILE`. Reads pcap, pcapng (Ethernet, Linux cooked, raw IP
//! and loopback links) and shows what the device did: each packet in one line, the conversations, the names it asked DNS
//! for, and what went wrong (TCP resets and retransmissions, DNS errors, ICMP unreachable, wrong IPv4 header checksums).
//!
//! `--only tcp|udp|dns|arp|icmp|mqtt|http|dhcp`, `--host ADDRESS` and `--port N` show a part of it; `--packet N` shows
//! one packet with its bytes. `--fail-on reset,retransmission,dns-error,unreachable` makes those a FAIL, for a test run.
//!
//! A file that is cut, a packet kept short by the capture's size limit and a link type that is not read are Not checked.
//! TCP and UDP checksums are not checked: a computer that captures its own packets often leaves them to the network card.
//!
//! Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, Ipv6Addr};

use crate::capfile::{self, Packet};
use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli packets FILE.pcap|FILE.pcapng [--only tcp|udp|dns|arp|icmp|mqtt|http|dhcp] [--host ADDRESS] [--port N] [--list N] [--packet N] [--fail-on reset,retransmission,dns-error,unreachable] [--json]\n\nExit 0 all pass, 3 one failed, 5 one not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Default)]
struct Seen {
    /// What the packet is, such as "tcp" or "dns"; `tcp` and `udp` stay in `under` when a higher one is named.
    proto: &'static str,
    under: &'static str,
    src: String,
    dst: String,
    ports: Option<(u16, u16)>,
    info: String,
    /// reset, retransmission, dns-error, unreachable, bad-checksum
    events: Vec<&'static str>,
    name: Option<String>,
    /// TCP: sequence number and payload length, for retransmissions.
    tcp: Option<(u32, usize, u8)>,
}

fn be16(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

fn be32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from(be16(b, i)?) << 16 | u32::from(be16(b, i + 2)?))
}

fn mac(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(":")
}

/// The ethertype and where the network layer starts.
fn link(p: &Packet) -> Result<(u16, usize), String> {
    let d = &p.data;
    let short = || "the packet is too short".to_string();
    match p.link {
        1 => {
            let mut at = 12;
            let mut ty = be16(d, at).ok_or_else(short)?;
            while ty == 0x8100 || ty == 0x88A8 {
                at += 4;
                ty = be16(d, at).ok_or_else(short)?;
            }
            Ok((ty, at + 2))
        }
        113 => Ok((be16(d, 14).ok_or_else(short)?, 16)),
        276 => Ok((be16(d, 0).ok_or_else(short)?, 20)),
        12 | 101 | 228 | 229 => Ok((if d.first().ok_or_else(short)? >> 4 == 6 { 0x86DD } else { 0x0800 }, 0)),
        0 | 108 => Ok((if d.get(4).ok_or_else(short)? >> 4 == 6 { 0x86DD } else { 0x0800 }, 4)),
        v => Err(format!("link type {v} is not read")),
    }
}

fn checksum(b: &[u8]) -> u16 {
    let mut s: u32 = b.chunks(2).map(|c| u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]))).sum();
    while s >> 16 != 0 {
        s = (s & 0xFFFF) + (s >> 16);
    }
    !(s as u16)
}

fn decode(p: &Packet) -> Result<Seen, String> {
    let (ty, at) = link(p)?;
    let d = p.data.get(at..).ok_or("the packet is too short")?;
    let mut s = Seen::default();
    let short = || "the packet is too short".to_string();
    let (next, body) = match ty {
        0x0806 => {
            if d.len() < 28 {
                return Err(short());
            }
            let ip = |i: usize| Ipv4Addr::new(d[i], d[i + 1], d[i + 2], d[i + 3]).to_string();
            s.proto = "arp";
            (s.src, s.dst) = (ip(14), ip(24));
            s.info = match be16(d, 6) {
                Some(1) => format!("who has {}? tell {}", s.dst, s.src),
                Some(2) => format!("{} is at {}", s.src, mac(&d[8..14])),
                _ => "another ARP operation".into(),
            };
            return Ok(s);
        }
        0x0800 => {
            let ihl = usize::from(d.first().ok_or_else(short)? & 0xF) * 4;
            if d[0] >> 4 != 4 || ihl < 20 || d.len() < ihl {
                return Err("the IPv4 header is broken".into());
            }
            let total = usize::from(be16(d, 2).ok_or_else(short)?);
            let ip = |i: usize| Ipv4Addr::new(d[i], d[i + 1], d[i + 2], d[i + 3]).to_string();
            (s.src, s.dst) = (ip(12), ip(16));
            // A checksum of 0 is one the sender's network card was to fill in.
            if be16(d, 10) != Some(0) && checksum(&d[..ihl]) != 0 {
                s.events.push("bad-checksum");
            }
            if be16(d, 6).ok_or_else(short)? & 0x1FFF != 0 {
                s.proto = "ipv4";
                s.info = "a later fragment".into();
                return Ok(s);
            }
            let end = if total >= ihl { total.min(d.len()) } else { d.len() };
            (d[9], &d[ihl..end])
        }
        0x86DD => {
            if d.len() < 40 {
                return Err(short());
            }
            let ip = |i: usize| Ipv6Addr::from(<[u8; 16]>::try_from(&d[i..i + 16]).unwrap_or_default()).to_string();
            (s.src, s.dst) = (ip(8), ip(24));
            let end = (40 + usize::from(be16(d, 4).unwrap_or(0))).min(d.len());
            let (mut next, mut i) = (d[6], 40);
            while matches!(next, 0 | 43 | 60) && i + 8 <= end {
                (next, i) = (d[i], i + (usize::from(d[i + 1]) + 1) * 8);
            }
            (next, d.get(i..end).unwrap_or(&[]))
        }
        v => {
            s.proto = "other";
            s.info = format!("ethertype 0x{v:04x}");
            return Ok(s);
        }
    };
    match next {
        6 => {
            let off = usize::from(body.get(12).ok_or_else(short)? >> 4) * 4;
            if off < 20 || body.len() < off {
                return Err("the TCP header is broken".into());
            }
            let ports = (be16(body, 0).ok_or_else(short)?, be16(body, 2).ok_or_else(short)?);
            let (seq, ack, flags) = (be32(body, 4).ok_or_else(short)?, be32(body, 8).ok_or_else(short)?, body[13]);
            let pay = &body[off..];
            (s.proto, s.under, s.ports) = ("tcp", "tcp", Some(ports));
            let names: Vec<&str> = [(2, "SYN"), (16, "ACK"), (8, "PSH"), (1, "FIN"), (4, "RST")].iter().filter(|(m, _)| flags & m != 0).map(|(_, n)| *n).collect();
            s.info = format!("{} seq {seq} ack {ack} len {}", names.join(","), pay.len());
            if flags & 4 != 0 {
                s.events.push("reset");
            }
            s.tcp = Some((seq, pay.len(), flags));
            application(&mut s, ports, pay);
        }
        17 => {
            let ports = (be16(body, 0).ok_or_else(short)?, be16(body, 2).ok_or_else(short)?);
            let pay = body.get(8..).ok_or_else(short)?;
            (s.proto, s.under, s.ports) = ("udp", "udp", Some(ports));
            s.info = format!("len {}", pay.len());
            application(&mut s, ports, pay);
        }
        1 | 58 => {
            let (t, c) = (*body.first().ok_or_else(short)?, *body.get(1).ok_or_else(short)?);
            s.proto = "icmp";
            let v6 = next == 58;
            let word = match (v6, t) {
                (false, 0) | (true, 129) => "echo reply",
                (false, 8) | (true, 128) => "echo request",
                (false, 3) | (true, 1) => "destination unreachable",
                (false, 11) | (true, 3) => "time exceeded",
                _ => "message",
            };
            if word == "destination unreachable" {
                s.events.push("unreachable");
            }
            s.info = format!("{word} (type {t}, code {c})");
        }
        v => {
            s.proto = "other";
            s.info = format!("IP protocol {v}");
        }
    }
    Ok(s)
}

fn dns_name(b: &[u8], mut i: usize) -> Option<String> {
    let mut parts = vec![];
    for _ in 0..64 {
        let n = usize::from(*b.get(i)?);
        if n == 0 {
            return Some(parts.join("."));
        }
        if n & 0xC0 == 0xC0 {
            i = (n & 0x3F) << 8 | usize::from(*b.get(i + 1)?);
            continue;
        }
        parts.push(b.get(i + 1..i + 1 + n)?.iter().map(|&c| if c.is_ascii_graphic() { char::from(c) } else { '?' }).collect::<String>());
        i += 1 + n;
    }
    None
}

fn first_line(b: &[u8]) -> String {
    b.iter().take(120).take_while(|&&c| c != b'\r' && c != b'\n').map(|&c| if (0x20..0x7F).contains(&c) { char::from(c) } else { '.' }).collect()
}

fn application(s: &mut Seen, ports: (u16, u16), pay: &[u8]) {
    if pay.is_empty() {
        return;
    }
    let on = |p: u16| ports.0 == p || ports.1 == p;
    // DNS over TCP has a length in front; only UDP is read.
    if s.under == "udp" && (on(53) || on(5353)) && pay.len() >= 12 {
        let flags = u16::from_be_bytes([pay[2], pay[3]]);
        let asked = u16::from_be_bytes([pay[4], pay[5]]);
        let name = (asked > 0).then(|| dns_name(pay, 12)).flatten();
        let rcode = flags & 0xF;
        s.proto = "dns";
        let what = name.clone().unwrap_or_default();
        s.info = if flags & 0x8000 == 0 {
            format!("query {what}")
        } else {
            let e = match rcode {
                0 => format!("{} answers", u16::from_be_bytes([pay[6], pay[7]])),
                2 => "server failure".into(),
                3 => "no such name".into(),
                5 => "refused".into(),
                v => format!("error {v}"),
            };
            if rcode != 0 {
                s.events.push("dns-error");
            }
            format!("reply {what}: {e}")
        };
        s.name = name;
    } else if s.under == "udp" && (on(67) || on(68)) && pay.len() > 240 {
        s.proto = "dhcp";
        let mut i = 240;
        while i + 2 <= pay.len() && pay[i] != 255 {
            if pay[i] == 0 {
                i += 1;
                continue;
            }
            if pay[i] == 53 && i + 2 < pay.len() {
                let names = ["?", "DISCOVER", "OFFER", "REQUEST", "DECLINE", "ACK", "NAK", "RELEASE", "INFORM"];
                s.info = format!("DHCP {}", names.get(usize::from(pay[i + 2])).unwrap_or(&"?"));
                break;
            }
            i += 2 + usize::from(pay[i + 1]);
        }
    } else if s.under == "tcp" && on(1883) {
        let names = ["?", "CONNECT", "CONNACK", "PUBLISH", "PUBACK", "PUBREC", "PUBREL", "PUBCOMP", "SUBSCRIBE", "SUBACK", "UNSUBSCRIBE", "UNSUBACK", "PINGREQ", "PINGRESP", "DISCONNECT", "AUTH"];
        s.proto = "mqtt";
        let kind = pay[0] >> 4;
        s.info = format!("MQTT {} len {}", names[usize::from(kind)], pay.len());
        // The topic of a PUBLISH stands after the remaining length, which is 1 to 4 bytes.
        let head = 2 + pay.iter().skip(1).take(3).take_while(|&&b| b & 0x80 != 0).count();
        if kind == 3 {
            if let Some(n) = be16(pay, head) {
                if let Some(t) = pay.get(head + 2..head + 2 + usize::from(n)) {
                    s.info += &format!(", topic {}", String::from_utf8_lossy(t));
                }
            }
        }
    } else if s.under == "tcp" && ["GET ", "POST ", "PUT ", "DELETE ", "HEAD ", "HTTP/"].iter().any(|m| pay.starts_with(m.as_bytes())) {
        s.proto = "http";
        s.info = first_line(pay);
    }
}

fn end(port: Option<u16>, host: &str) -> String {
    match port {
        Some(p) if host.contains(':') => format!("[{host}]:{p}"),
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    }
}

fn line_of(n: usize, t0: i128, p: &Packet, s: &Seen) -> String {
    let t = (p.ns - t0) as f64 / 1e9;
    let (a, b) = (end(s.ports.map(|x| x.0), &s.src), end(s.ports.map(|x| x.1), &s.dst));
    let mark = if s.events.is_empty() { String::new() } else { format!("  [{}]", s.events.join(", ")) };
    format!("{n:>6} {t:>11.6} {:<5} {a} -> {b}  {}{mark}", s.proto, s.info)
}

fn dump(d: &[u8]) -> String {
    d.chunks(16)
        .enumerate()
        .map(|(i, c)| {
            let hex = c.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ");
            let text: String = c.iter().map(|&b| if (0x20..0x7F).contains(&b) { char::from(b) } else { '.' }).collect();
            format!("  {:04x}  {hex:<47}  {text}\n", i * 16)
        })
        .collect()
}

const FAIL_ON: [&str; 4] = ["reset", "retransmission", "dns-error", "unreachable"];
const ONLY: [&str; 8] = ["tcp", "udp", "dns", "arp", "icmp", "mqtt", "http", "dhcp"];

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["only", "host", "port", "list", "packet", "fail-on"], &["json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let number = |name: &str| o.one(name)?.map(|v| v.parse::<usize>().map_err(|_| format!("--{name}: {v} is not a whole number"))).transpose();
    let (only, host) = (o.one("only")?, o.one("host")?);
    if only.is_some_and(|v| !ONLY.contains(&v)) {
        return Err(format!("--only is one of {}", ONLY.join(", ")));
    }
    let port = number("port")?;
    let list = number("list")?.unwrap_or(40);
    let one = number("packet")?;
    let fail_on: Vec<&str> = o.one("fail-on")?.map(|v| v.split(',').collect()).unwrap_or_default();
    if let Some(v) = fail_on.iter().find(|v| !FAIL_ON.contains(v)) {
        return Err(format!("--fail-on {v} is not one of {}", FAIL_ON.join(", ")));
    }
    let cap = capfile::open(path)?;
    let t0 = cap.packets.first().map_or(0, |p| p.ns);
    let (mut unread, mut short) = (BTreeMap::<String, usize>::new(), 0usize);
    let mut shown = vec![];
    let (mut protos, mut names) = (BTreeMap::<&str, usize>::new(), BTreeSet::new());
    let mut talks: BTreeMap<(&str, String, String), (usize, usize)> = BTreeMap::new();
    // What happened, with the packet numbers.
    let mut events: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut sent: BTreeSet<(String, String, u32, usize, u8)> = BTreeSet::new();
    // `matched` are listed; `judged` are held against the checks. `--only` chooses what is listed and hides no event.
    let (mut matched, mut judged) = (0usize, 0usize);
    // Those with an IPv4 header, whose checksum was looked at.
    let mut v4 = 0usize;
    let mut detail = None;
    for (i, p) in cap.packets.iter().enumerate() {
        let n = i + 1;
        if p.data.len() < p.orig {
            short += 1;
        }
        let mut s = match decode(p) {
            Ok(s) => s,
            Err(e) => {
                *unread.entry(e).or_default() += 1;
                continue;
            }
        };
        if let Some((seq, len, flags)) = s.tcp {
            // The same data, or the same SYN or FIN, a second time in one direction.
            if (len > 0 || flags & 3 != 0) && !sent.insert((end(s.ports.map(|x| x.0), &s.src), end(s.ports.map(|x| x.1), &s.dst), seq, len, flags & 7)) {
                s.events.push("retransmission");
            }
        }
        let scope = host.is_none_or(|h| s.src == h || s.dst == h) && port.is_none_or(|x| s.ports.is_some_and(|(a, b)| usize::from(a) == x || usize::from(b) == x));
        let keep = scope && only.is_none_or(|v| s.proto == v || s.under == v);
        if one == Some(n) {
            detail = Some(format!("{}\n{}", line_of(n, t0, p, &s), dump(&p.data)));
        }
        if scope {
            judged += 1;
            v4 += usize::from(s.proto != "arp" && s.src.parse::<Ipv4Addr>().is_ok());
            for e in &s.events {
                events.entry(e).or_default().push(n);
            }
        }
        if !keep {
            continue;
        }
        matched += 1;
        *protos.entry(s.proto).or_default() += 1;
        if let Some(nm) = &s.name {
            names.insert(nm.clone());
        }
        let (a, b) = (end(s.ports.map(|x| x.0), &s.src), end(s.ports.map(|x| x.1), &s.dst));
        let kind = if s.under.is_empty() { s.proto } else { s.under };
        let e = talks.entry(if a <= b { (kind, a, b) } else { (kind, b, a) }).or_default();
        (e.0, e.1) = (e.0 + 1, e.1 + p.orig);
        if shown.len() < list {
            shown.push(line_of(n, t0, p, &s));
        }
    }
    if let Some(n) = one {
        if detail.is_none() {
            return Err(format!("--packet {n}: the capture has no such packet that could be read ({} packets)", cap.packets.len()));
        }
    }
    let span = cap.packets.last().map_or(0, |p| p.ns - t0) as f64 / 1e9;
    let mut facts = vec![
        ("packets".to_string(), format!("{} in the file, {matched} shown here, over {span:.6} s", cap.packets.len())),
        ("protocols".to_string(), protos.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ")),
    ];
    let mut talks: Vec<_> = talks.into_iter().collect();
    talks.sort_by(|a, b| b.1.1.cmp(&a.1.1).then_with(|| a.0.cmp(&b.0)));
    for (k, ((kind, a, b), (n, bytes))) in talks.iter().take(20).enumerate() {
        facts.push((format!("conversation {}", k + 1), format!("{kind} {a} and {b}: {n} packets, {bytes} bytes")));
    }
    if talks.len() > 20 {
        facts.push(("more conversations".into(), (talks.len() - 20).to_string()));
    }
    if !names.is_empty() {
        facts.push(("DNS names".into(), names.iter().take(50).cloned().collect::<Vec<_>>().join(", ")));
    }
    let mut lines = vec![];
    let check = |what: &str, found: String, ok: bool| Line::new(verdict(what, None, found, None, None, "", answer(ok)), "");
    match &cap.cut {
        Some(why) => lines.push(Line::open("The file is whole", why.clone())),
        None => lines.push(check("The file is whole", format!("{} {} packets", cap.packets.len(), cap.kind), true)),
    }
    if short > 0 {
        lines.push(Line::open("Every packet is kept whole", format!("{short} packets were cut to the capture's size limit")));
    }
    for (why, n) in &unread {
        lines.push(Line::open("Every packet is read", format!("{n} packets: {why}")));
    }
    // With nothing shown, no check of what is shown can pass.
    if matched == 0 {
        lines.push(Line::open("Packets shown", "no packet matches --only, --host or --port"));
    }
    let numbers = |v: &[usize]| format!("packet {}{}", v.iter().take(10).map(ToString::to_string).collect::<Vec<_>>().join(", "), if v.len() > 10 { format!(" and {} more", v.len() - 10) } else { String::new() });
    match events.get("bad-checksum") {
        Some(v) => lines.push(check("IPv4 header checksums", format!("wrong in {}", numbers(v)), false)),
        None if v4 > 0 => lines.push(check("IPv4 header checksums", "none wrong".into(), true)),
        None => {}
    }
    // What was cut off or not read can hold one.
    let whole = cap.cut.is_none() && short == 0 && unread.is_empty();
    for e in fail_on.iter().filter(|_| judged > 0) {
        match events.get(e) {
            Some(v) => lines.push(check(&format!("No {e}"), format!("{} times: {}", v.len(), numbers(v)), false)),
            None if whole => lines.push(check(&format!("No {e}"), "none".into(), true)),
            None => lines.push(Line::open(&format!("No {e}"), "none was seen, and not all of the capture was read")),
        }
    }
    for e in FAIL_ON.iter().filter(|e| !fail_on.contains(*e)) {
        if let Some(v) = events.get(e) {
            facts.push((format!("seen: {e}"), format!("{} times: {}", v.len(), numbers(v))));
        }
    }
    let out = Out { title: format!("Packet capture {}", field::name_of(path)), head: vec![], facts, lines, notes: vec!["TCP and UDP checksums are not checked; a retransmission is the same data, SYN or FIN sent again in one direction".into(), "--only changes what is listed; the checks look at every packet that --host and --port leave".into()], differs: false };
    let (text, code) = field::finish(&out, o.flag("json"));
    if o.flag("json") {
        let extra = vec![("packets", serde_json::json!(shown))];
        return Ok(field::finish_with(&out, true, extra));
    }
    let mut body = String::new();
    if let Some(d) = detail {
        body += &d;
    } else if !shown.is_empty() {
        body += &format!("{}\n", shown.join("\n"));
        if matched > shown.len() {
            body += &format!("  ... {} more (--list N shows more)\n", matched - shown.len());
        }
    }
    Ok((format!("{body}{text}"), code))
}
