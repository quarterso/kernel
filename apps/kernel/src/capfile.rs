//! The capture files that `packets` and `sniff` read: pcap (either byte order, microseconds or nanoseconds), pcapng and
//! btsnoop. A file that ends inside a record keeps what was whole and says where it stopped: it is never passed as whole.

use std::io::Read;

const MAX_FILE: u64 = 512 * 1024 * 1024;
const MAX_PACKETS: usize = 2_000_000;

pub struct Packet {
    /// The link type of the interface it came from (the pcap numbers; btsnoop files are given their own, see `BTSNOOP_*`).
    pub link: u32,
    /// Nanoseconds since 1970, 0 when the file holds no time for it.
    pub ns: i128,
    pub data: Vec<u8>,
    /// How long it was on the wire.
    pub orig: usize,
    /// btsnoop only: bit 0 is received, bit 1 is a command or an event. For monitor files, the opcode.
    pub flags: u32,
}

/// Link numbers given to btsnoop files, above any pcap link type.
pub const BTSNOOP_H1: u32 = 0x1_0000 + 1001;
pub const BTSNOOP_H4: u32 = 0x1_0000 + 1002;
pub const BTSNOOP_MONITOR: u32 = 0x1_0000 + 2001;

pub struct Capture {
    pub kind: &'static str,
    pub packets: Vec<Packet>,
    /// Why the file was not read to its end.
    pub cut: Option<String>,
}

pub fn open(path: &str) -> Result<Capture, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{path} cannot be read: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{path} is not a file"));
    }
    if meta.len() > MAX_FILE {
        return Err(format!("{path} is larger than 512 MiB"));
    }
    let mut b = vec![];
    std::fs::File::open(path).and_then(|f| f.take(MAX_FILE).read_to_end(&mut b)).map_err(|e| format!("{path} cannot be read: {e}"))?;
    parse(&b).map_err(|e| format!("{path}: {e}"))
}

fn u16_at(b: &[u8], i: usize, be: bool) -> u16 {
    let a = [b[i], b[i + 1]];
    if be { u16::from_be_bytes(a) } else { u16::from_le_bytes(a) }
}

fn u32_at(b: &[u8], i: usize, be: bool) -> u32 {
    let a = [b[i], b[i + 1], b[i + 2], b[i + 3]];
    if be { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) }
}

pub fn parse(b: &[u8]) -> Result<Capture, String> {
    if b.len() < 4 {
        return Err("it is too short to be a capture".into());
    }
    let cap = if b.starts_with(b"btsnoop\0") {
        btsnoop(b)?
    } else if b[..4] == [0x0A, 0x0D, 0x0D, 0x0A] {
        pcapng(b)?
    } else {
        pcap(b)?
    };
    if cap.packets.is_empty() && cap.cut.is_none() {
        return Err("the capture holds no packet".into());
    }
    Ok(cap)
}

fn pcap(b: &[u8]) -> Result<Capture, String> {
    let (be, nano) = match b[..4] {
        [0xD4, 0xC3, 0xB2, 0xA1] => (false, false),
        [0xA1, 0xB2, 0xC3, 0xD4] => (true, false),
        [0x4D, 0x3C, 0xB2, 0xA1] => (false, true),
        [0xA1, 0xB2, 0x3C, 0x4D] => (true, true),
        _ => return Err("it is not a pcap, pcapng or btsnoop file".into()),
    };
    if b.len() < 24 {
        return Err("the pcap header is cut".into());
    }
    let link = u32_at(b, 20, be) & 0xFFFF;
    let mut cap = Capture { kind: "pcap", packets: vec![], cut: None };
    let mut i = 24;
    while i < b.len() {
        if cap.packets.len() >= MAX_PACKETS {
            cap.cut = Some(format!("only the first {MAX_PACKETS} packets were read"));
            break;
        }
        let have = if i + 16 <= b.len() { u32_at(b, i + 8, be) as usize } else { usize::MAX };
        if have > b.len().saturating_sub(i + 16) {
            cap.cut = Some(format!("the file ends inside packet {}", cap.packets.len() + 1));
            break;
        }
        let ns = i128::from(u32_at(b, i, be)) * 1_000_000_000 + i128::from(u32_at(b, i + 4, be)) * if nano { 1 } else { 1000 };
        cap.packets.push(Packet { link, ns, data: b[i + 16..i + 16 + have].to_vec(), orig: u32_at(b, i + 12, be) as usize, flags: 0 });
        i += 16 + have;
    }
    Ok(cap)
}

fn pcapng(b: &[u8]) -> Result<Capture, String> {
    let mut cap = Capture { kind: "pcapng", packets: vec![], cut: None };
    // Each interface: link type and time units in a second.
    let mut ifaces: Vec<(u32, u128)> = vec![];
    let (mut i, mut be) = (0usize, false);
    while i < b.len() {
        let cut = |cap: &mut Capture| cap.cut = Some(format!("the file ends inside a block after packet {}", cap.packets.len()));
        if i + 12 > b.len() {
            cut(&mut cap);
            break;
        }
        if b[i..i + 4] == [0x0A, 0x0D, 0x0D, 0x0A] {
            be = match b[i + 8..i + 12] {
                [0x1A, 0x2B, 0x3C, 0x4D] => true,
                [0x4D, 0x3C, 0x2B, 0x1A] => false,
                _ => return Err("a pcapng section has no byte order mark".into()),
            };
            ifaces.clear();
        }
        let kind = u32_at(b, i, be);
        let len = u32_at(b, i + 4, be) as usize;
        if len < 12 || len % 4 != 0 || len > b.len() - i {
            cut(&mut cap);
            break;
        }
        let body = &b[i + 8..i + len - 4];
        match kind {
            1 if body.len() >= 8 => {
                let mut per_second = 1_000_000u128;
                let mut o = 8;
                while o + 4 <= body.len() {
                    let (code, n) = (u16_at(body, o, be), usize::from(u16_at(body, o + 2, be)));
                    if code == 0 || o + 4 + n > body.len() {
                        break;
                    }
                    if code == 9 && n >= 1 {
                        let v = body[o + 4];
                        per_second = if v & 0x80 != 0 { 1u128 << (v & 0x7F).min(64) } else { 10u128.pow(u32::from(v.min(18))) };
                    }
                    o += 4 + n.div_ceil(4) * 4;
                }
                ifaces.push((u32::from(u16_at(body, 0, be)), per_second));
            }
            // Enhanced packet block.
            6 if body.len() >= 20 => {
                let id = u32_at(body, 0, be) as usize;
                let Some(&(link, per_second)) = ifaces.get(id) else { return Err(format!("a packet names interface {id}, which the file does not describe")) };
                let have = u32_at(body, 12, be) as usize;
                if have > body.len() - 20 {
                    cut(&mut cap);
                    break;
                }
                let ticks = u128::from(u32_at(body, 4, be)) << 32 | u128::from(u32_at(body, 8, be));
                let ns = (ticks.saturating_mul(1_000_000_000) / per_second) as i128;
                cap.packets.push(Packet { link, ns, data: body[20..20 + have].to_vec(), orig: u32_at(body, 16, be) as usize, flags: 0 });
            }
            // Simple packet block.
            3 if body.len() >= 4 => {
                let Some(&(link, _)) = ifaces.first() else { return Err("a packet comes before any interface".into()) };
                let orig = u32_at(body, 0, be) as usize;
                let have = orig.min(body.len() - 4);
                cap.packets.push(Packet { link, ns: 0, data: body[4..4 + have].to_vec(), orig, flags: 0 });
            }
            _ => {}
        }
        if cap.packets.len() >= MAX_PACKETS {
            cap.cut = Some(format!("only the first {MAX_PACKETS} packets were read"));
            break;
        }
        i += len;
    }
    Ok(cap)
}

fn btsnoop(b: &[u8]) -> Result<Capture, String> {
    if b.len() < 16 || u32_at(b, 8, true) != 1 {
        return Err("the btsnoop header is cut or of another version".into());
    }
    let link = match u32_at(b, 12, true) {
        1001 => BTSNOOP_H1,
        1002 => BTSNOOP_H4,
        2001 => BTSNOOP_MONITOR,
        v => return Err(format!("btsnoop datalink {v} is not read (1001, 1002 and 2001 are)")),
    };
    let mut cap = Capture { kind: "btsnoop", packets: vec![], cut: None };
    let mut i = 16;
    while i < b.len() {
        let have = if i + 24 <= b.len() { u32_at(b, i + 4, true) as usize } else { usize::MAX };
        if have > b.len().saturating_sub(i + 24) || cap.packets.len() >= MAX_PACKETS {
            cap.cut = Some(format!("the file ends inside record {}", cap.packets.len() + 1));
            break;
        }
        let ts = u64::from(u32_at(b, i + 16, true)) << 32 | u64::from(u32_at(b, i + 20, true));
        // Microseconds since the year 0; 0x00DCDDB30F2F8000 of them had passed at 1970.
        let ns = (i128::from(ts) - 0x00DC_DDB3_0F2F_8000) * 1000;
        cap.packets.push(Packet { link, ns, data: b[i + 24..i + 24 + have].to_vec(), orig: u32_at(b, i, true) as usize, flags: u32_at(b, i + 8, true) });
        i += 24 + have;
    }
    Ok(cap)
}
