//! Statics: STL meshes, OpenFOAM dictionaries and postProcessing tables, HDF5.

use std::collections::HashMap;

use crate::util::{f32le, get, u32le, uint_le};
use crate::{bad, Format, ReadError, Summary};

// ---------- STL ----------

pub fn looks_stl(head: &[u8], size: Option<u64>) -> bool {
    if let (Some(size), true) = (size, head.len() >= 84) {
        let n = u32::from_le_bytes(head[80..84].try_into().unwrap()) as u64;
        if size == 84 + 50 * n {
            return true;
        }
    }
    let t = String::from_utf8_lossy(&head[..head.len().min(1024)]).to_ascii_lowercase();
    t.trim_start().starts_with("solid") && t.contains("facet")
}

/// Triangle count, ASCII or binary, solid name, bounding box, and whether the
/// mesh is closed (every edge shared by exactly two triangles, vertices
/// matched exactly as written).
pub fn read_stl(b: &[u8]) -> Result<Summary, ReadError> {
    let mut s = Summary::new(Format::Stl);
    let mut tris: Vec<[[f32; 3]; 3]> = Vec::new();
    let binary_size_ok = b.len() >= 84 && b.len() as u64 == 84 + 50 * u32le(b, 80)? as u64;
    if binary_size_ok {
        let n = u32le(b, 80)? as usize;
        s.version = Some("binary".into());
        let header = String::from_utf8_lossy(&b[..80]).trim_matches(char::from(0)).trim().to_string();
        if !header.is_empty() {
            s.set("header", header);
        }
        for i in 0..n {
            let at = 84 + 50 * i + 12;
            let mut t = [[0f32; 3]; 3];
            for (v, tv) in t.iter_mut().enumerate() {
                for (c, tc) in tv.iter_mut().enumerate() {
                    *tc = f32le(b, at + 12 * v + 4 * c)?;
                }
            }
            tris.push(t);
        }
    } else {
        let text = String::from_utf8_lossy(b);
        if !text.trim_start().to_ascii_lowercase().starts_with("solid") {
            return Err(bad("neither binary STL (size does not match the count) nor ASCII (no 'solid')"));
        }
        s.version = Some("ascii".into());
        let first = text.lines().next().unwrap_or("").trim();
        let name = first.get(5..).unwrap_or("").trim();
        if !name.is_empty() {
            s.set("solid_name", name);
        }
        let mut cur: Vec<[f32; 3]> = Vec::new();
        for line in text.lines() {
            let mut w = line.split_whitespace();
            match w.next() {
                Some("vertex") => {
                    let xyz: Vec<f32> = w.filter_map(|x| x.parse().ok()).collect();
                    if xyz.len() != 3 {
                        return Err(bad(format!("bad vertex line: {}", line.trim())));
                    }
                    cur.push([xyz[0], xyz[1], xyz[2]]);
                }
                Some("endfacet") => {
                    if cur.len() != 3 {
                        return Err(bad(format!("facet with {} vertices", cur.len())));
                    }
                    tris.push([cur[0], cur[1], cur[2]]);
                    cur.clear();
                }
                _ => {}
            }
        }
    }
    s.records = Some(tris.len() as u64);
    if tris.is_empty() {
        s.set("closed", false);
        return Ok(s);
    }
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    let mut edges: HashMap<([u32; 3], [u32; 3]), u32> = HashMap::new();
    let key = |v: [f32; 3]| [v[0].to_bits(), v[1].to_bits(), v[2].to_bits()];
    for t in &tris {
        for v in t {
            for c in 0..3 {
                lo[c] = lo[c].min(v[c]);
                hi[c] = hi[c].max(v[c]);
            }
        }
        for (a, b2) in [(0, 1), (1, 2), (2, 0)] {
            let (p, q) = (key(t[a]), key(t[b2]));
            let e = if p <= q { (p, q) } else { (q, p) };
            *edges.entry(e).or_default() += 1;
        }
    }
    let open = edges.values().filter(|&&c| c != 2).count();
    s.set("bbox_min", format!("{} {} {}", lo[0], lo[1], lo[2]));
    s.set("bbox_max", format!("{} {} {}", hi[0], hi[1], hi[2]));
    s.set("size", format!("{} {} {}", hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]));
    s.set("edges", edges.len());
    s.set("non_manifold_or_open_edges", open);
    s.set("closed", open == 0);
    Ok(s)
}

// ---------- OpenFOAM ----------

pub fn looks_openfoam(lower_path: &str, text: &str) -> bool {
    if text.contains("FoamFile") && text.contains('{') {
        return true;
    }
    lower_path.contains("postprocessing") && text.lines().any(|l| l.trim_start().starts_with("# Time"))
}

/// Dictionaries: FoamFile header (version, format, class, object), top-level
/// keys, and for a controlDict the application and time settings.
/// postProcessing tables: columns from the `# Time` header, row count, first
/// and last time.
pub fn read_openfoam(text: &str) -> Result<Summary, ReadError> {
    let mut s = Summary::new(Format::Openfoam);
    if let Some(start) = text.find("FoamFile") {
        let body = strip_foam_comments(&text[start..]);
        let open = body.find('{').ok_or_else(|| bad("FoamFile without {"))?;
        let close = body[open..].find('}').ok_or_else(|| bad("FoamFile header not closed"))? + open;
        for entry in body[open + 1..close].split(';') {
            let mut w = entry.split_whitespace();
            if let (Some(k), Some(v)) = (w.next(), w.next()) {
                let v = v.trim_matches('"');
                match k {
                    "version" => s.version = Some(v.to_string()),
                    "format" | "class" | "object" | "location" => s.set(k, v),
                    _ => {}
                }
            }
        }
        // Top-level entries after the header: walk with a brace depth.
        let rest = &body[close + 1..];
        let (mut depth, mut tok) = (0i32, String::new());
        let mut at_start = true;
        let mut entries: Vec<(String, String)> = Vec::new();
        let mut cur_key = String::new();
        let mut cur_val = String::new();
        for c in rest.chars() {
            match c {
                '{' | '(' => {
                    if depth == 0 && at_start && !tok.trim().is_empty() {
                        cur_key = tok.trim().to_string();
                        s.columns.push(cur_key.clone());
                        cur_key.clear();
                    }
                    depth += 1;
                    tok.clear();
                    at_start = false;
                }
                '}' | ')' => {
                    depth -= 1;
                    if depth == 0 {
                        at_start = true;
                        tok.clear();
                    }
                }
                ';' if depth == 0 => {
                    let t = tok.trim();
                    if let Some((k, v)) = t.split_once(char::is_whitespace) {
                        cur_key = k.to_string();
                        cur_val = v.trim().to_string();
                        s.columns.push(cur_key.clone());
                        entries.push((cur_key.clone(), cur_val.clone()));
                    }
                    tok.clear();
                    at_start = true;
                }
                _ if depth == 0 => tok.push(c),
                _ => {}
            }
        }
        let _ = (cur_key, cur_val);
        for k in ["application", "startFrom", "startTime", "stopAt", "endTime", "deltaT", "writeControl", "writeInterval"] {
            if let Some((_, v)) = entries.iter().find(|(e, _)| e == k) {
                s.set(k, v);
            }
        }
        s.records = Some(s.columns.len() as u64);
        return Ok(s);
    }
    // postProcessing table: the last '#' line that starts with "# Time" names the columns.
    let mut cols: Vec<String> = Vec::new();
    let (mut rows, mut first, mut last) = (0u64, None::<String>, None::<String>);
    for line in text.lines() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix('#') {
            let h = h.trim();
            if h.starts_with("Time") {
                cols = h.split(['\t', ' ']).filter(|x| !x.is_empty()).map(|x| x.to_string()).collect();
            }
            continue;
        }
        if t.is_empty() {
            continue;
        }
        let time = t.split_whitespace().next().unwrap_or("").to_string();
        if time.parse::<f64>().is_err() {
            continue;
        }
        rows += 1;
        if first.is_none() {
            first = Some(time.clone());
        }
        last = Some(time);
    }
    if cols.is_empty() {
        return Err(bad("no FoamFile header and no '# Time' column line"));
    }
    s.version = Some("postProcessing".into());
    s.columns = cols;
    s.records = Some(rows);
    s.first_time = first;
    s.last_time = last;
    Ok(s)
}

fn strip_foam_comments(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' && chars.peek() == Some(&'/') {
            for d in chars.by_ref() {
                if d == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut prev = ' ';
            for d in chars.by_ref() {
                if prev == '*' && d == '/' {
                    break;
                }
                prev = d;
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

// ---------- HDF5 ----------

pub const HDF5_MAGIC: &[u8] = b"\x89HDF\r\n\x1a\n";

pub fn hdf5_magic_at_start(head: &[u8]) -> bool {
    head.starts_with(HDF5_MAGIC)
}

/// The superblock may sit at 0, 512, 1024, 2048, ... (a user block before it).
fn find_superblock(b: &[u8]) -> Option<usize> {
    let mut at = 0usize;
    while at + 8 <= b.len() {
        if &b[at..at + 8] == HDF5_MAGIC {
            return Some(at);
        }
        at = if at == 0 { 512 } else { at * 2 };
    }
    None
}

/// Superblock version, offset and length sizes, end-of-file address against
/// the real length (a cut-short copy shows here), and the root group's
/// member names: from the root local heap (superblock 0 and 1) or from link
/// messages in the root object header (superblock 2 and 3, compact links).
/// Checksums are not verified.
pub fn read_hdf5(b: &[u8]) -> Result<Summary, ReadError> {
    let mut s = Summary::new(Format::Hdf5);
    let sb = find_superblock(b).ok_or_else(|| bad("no HDF5 signature"))?;
    let ver = get(b, sb + 8, 1)?[0];
    s.version = Some(format!("superblock {ver}"));
    s.set("superblock_at", sb);
    let (osz, lsz, base, eof, root_ohdr, heap) = match ver {
        0 | 1 => {
            let osz = get(b, sb + 13, 1)?[0] as usize;
            let lsz = get(b, sb + 14, 1)?[0] as usize;
            check_size(osz)?;
            check_size(lsz)?;
            let mut at = sb + 24 + if ver == 1 { 4 } else { 0 };
            let base = uint_le(b, at, osz)?;
            at += osz * 2; // base, free-space info
            let eof = uint_le(b, at, osz)?;
            at += osz * 2; // eof, driver info
            // Root group symbol table entry.
            let link_name_off = at;
            let ohdr = uint_le(b, link_name_off + osz, osz)?;
            let cache_type = u32le(b, link_name_off + 2 * osz)?;
            let scratch = link_name_off + 2 * osz + 8;
            let heap = if cache_type == 1 { Some(uint_le(b, scratch + osz, osz)?) } else { None };
            (osz, lsz, base, eof, ohdr, heap)
        }
        2 | 3 => {
            let osz = get(b, sb + 9, 1)?[0] as usize;
            let lsz = get(b, sb + 10, 1)?[0] as usize;
            check_size(osz)?;
            check_size(lsz)?;
            let at = sb + 12;
            let base = uint_le(b, at, osz)?;
            let eof = uint_le(b, at + 2 * osz, osz)?;
            let ohdr = uint_le(b, at + 3 * osz, osz)?;
            (osz, lsz, base, eof, ohdr, None)
        }
        v => return Err(bad(format!("unknown superblock version {v}"))),
    };
    s.set("offset_size", osz);
    s.set("length_size", lsz);
    s.set("eof_address", eof);
    s.set("file_length", b.len());
    let expected = base.saturating_add(eof);
    s.set("truncated", (b.len() as u64) < expected);
    s.set("root_object_header", root_ohdr);
    let addr = |a: u64| (base + a) as usize;
    let mut names = Vec::new();
    if let Some(h) = heap {
        names = local_heap_names(b, addr(h), osz, lsz, base)?;
        s.set("root_links", "symbol table (local heap)");
    } else if ver >= 2 {
        let (n, dense) = ohdr_link_names(b, addr(root_ohdr))?;
        names = n;
        s.set("root_links", if dense { "dense (fractal heap, not read)" } else { "compact (link messages)" });
    }
    s.records = Some(names.len() as u64);
    s.columns = names;
    Ok(s)
}

fn check_size(n: usize) -> Result<(), ReadError> {
    if matches!(n, 2 | 4 | 8) {
        Ok(())
    } else {
        Err(bad(format!("bad offset or length size {n}")))
    }
}

fn local_heap_names(b: &[u8], at: usize, osz: usize, lsz: usize, base: u64) -> Result<Vec<String>, ReadError> {
    if get(b, at, 4)? != b"HEAP" {
        return Err(bad("root local heap signature missing"));
    }
    let size = uint_le(b, at + 8, lsz)? as usize;
    let mut free = uint_le(b, at + 8 + lsz, lsz)?;
    let data = (base + uint_le(b, at + 8 + 2 * lsz, osz)?) as usize;
    let seg = get(b, data, size)?;
    // Mark free blocks so their bytes are not read as names.
    let mut used = vec![true; size];
    let undef = if lsz == 8 { u64::MAX } else { (1u64 << (8 * lsz)) - 1 };
    let mut guard = 0;
    while free != undef && (free as usize) < size && guard < 10_000 {
        guard += 1;
        let f = free as usize;
        let next = uint_le(seg, f, lsz)?;
        let fsize = uint_le(seg, f + lsz, lsz)? as usize;
        for u in used.iter_mut().skip(f).take(fsize) {
            *u = false;
        }
        free = next;
    }
    let mut names = Vec::new();
    let mut i = 0;
    while i < size {
        if !used[i] || seg[i] == 0 {
            i += 1;
            continue;
        }
        let end = seg[i..].iter().position(|&c| c == 0).map(|p| i + p).unwrap_or(size);
        let name = &seg[i..end];
        if name.iter().all(|c| (0x20..0x7F).contains(c) || *c >= 0x80) {
            names.push(String::from_utf8_lossy(name).into_owned());
        }
        i = end + 1;
    }
    Ok(names)
}

/// Link names from a version 2 object header ("OHDR"), first chunk only.
fn ohdr_link_names(b: &[u8], at: usize) -> Result<(Vec<String>, bool), ReadError> {
    if get(b, at, 4)? != b"OHDR" {
        return Err(bad("root object header is not OHDR (v2)"));
    }
    let flags = get(b, at + 5, 1)?[0];
    let mut p = at + 6;
    if flags & 0x20 != 0 {
        p += 16;
    }
    if flags & 0x10 != 0 {
        p += 4;
    }
    let csz = 1usize << (flags & 3);
    let chunk = uint_le(b, p, csz)? as usize;
    p += csz;
    let end = p + chunk;
    let mut names = Vec::new();
    let mut dense = false;
    while p + 4 <= end {
        let mtype = b[p];
        let msize = crate::util::u16le(b, p + 1)? as usize;
        let mflags = b[p + 3];
        p += 4 + if flags & 0x04 != 0 { 2 } else { 0 };
        let data = get(b, p, msize)?;
        let _ = mflags;
        match mtype {
            0x06 => {
                // Link message.
                let lf = *data.get(1).ok_or_else(|| bad("short link message"))?;
                let mut q = 2;
                if lf & 0x08 != 0 {
                    q += 1;
                }
                if lf & 0x04 != 0 {
                    q += 8;
                }
                if lf & 0x10 != 0 {
                    q += 1;
                }
                let lsz = 1usize << (lf & 3);
                let nlen = uint_le(data, q, lsz)? as usize;
                q += lsz;
                names.push(String::from_utf8_lossy(get(data, q, nlen)?).into_owned());
            }
            0x02 => {
                // Link info: a fractal heap address other than UNDEF means dense storage.
                if data.len() >= 10 && data[2..10].iter().any(|&x| x != 0xFF) {
                    dense = true;
                }
            }
            _ => {}
        }
        p += msize;
    }
    Ok((names, dense))
}
