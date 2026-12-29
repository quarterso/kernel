//! Entropy: DuckDB files, Arrow IPC (file and stream), MLflow run folders.

use std::fs;
use std::path::Path;

use crate::flatbuf::Table;
use crate::util::{cstr, get, i32le, i64le, u32le, u64le};
use crate::{bad, Format, ReadError, Summary};

// ---------- DuckDB ----------

/// Storage version to the DuckDB releases that write it, from DuckDB's
/// storage_info.cpp. Only versions up to 64 are listed; newer numbers are
/// shown as the raw number.
fn duckdb_release(v: u64) -> Option<&'static str> {
    Some(match v {
        64 => "v0.9.0 to v1.1.x",
        51 => "v0.8.x",
        43 => "v0.7.x",
        39 => "v0.6.x",
        38 => "v0.5.x",
        33 => "v0.3.3 to v0.4.0",
        _ => return None,
    })
}

/// Main header: storage version, flags, and (newer files) the library
/// version string. Database headers 1 and 2: the newer one's checkpoint
/// iteration and block count. Layout from DuckDB's storage source
/// (MainHeader, DatabaseHeader); every block starts with an 8-byte checksum.
pub fn read_duckdb(b: &[u8]) -> Result<Summary, ReadError> {
    if get(b, 8, 4)? != b"DUCK" {
        return Err(bad("no DUCK magic at byte 8"));
    }
    let mut s = Summary::new(Format::Duckdb);
    let storage = u64le(b, 12)?;
    s.version = Some(format!("storage {storage}"));
    if let Some(r) = duckdb_release(storage) {
        s.set("written_by", r);
    }
    // flags[4] follow at 20..52; then library_git_desc[32] and library_git_hash[32].
    if let Ok(desc) = get(b, 52, 32) {
        let d = cstr(desc);
        if !d.is_empty() && d.bytes().all(|c| c.is_ascii_graphic()) {
            s.set("library_version", d);
        }
    }
    if let Ok(hash) = get(b, 84, 32) {
        let h = cstr(hash);
        if !h.is_empty() && h.bytes().all(|c| c.is_ascii_hexdigit()) {
            s.set("library_git_hash", h);
        }
    }
    const BLOCK: usize = 4096;
    let header = |at: usize| -> Option<(u64, u64, u64, u64)> {
        let it = u64le(b, at + 8).ok()?;
        let meta = u64le(b, at + 16).ok()?;
        let free = u64le(b, at + 24).ok()?;
        let blocks = u64le(b, at + 32).ok()?;
        Some((it, meta, free, blocks))
    };
    let h1 = header(BLOCK);
    let h2 = header(2 * BLOCK);
    let newest = match (h1, h2) {
        (Some(a), Some(b2)) => Some(if b2.0 > a.0 { (2, b2) } else { (1, a) }),
        (Some(a), None) => Some((1, a)),
        _ => None,
    };
    match newest {
        Some((which, (it, meta, _free, blocks))) => {
            s.set("active_header", which);
            s.set("checkpoint_iteration", it);
            s.set("block_count", blocks);
            s.set("has_tables", meta != u64::MAX);
            s.records = Some(blocks);
        }
        None => s.set("truncated", true),
    }
    s.set("file_length", b.len());
    Ok(s)
}

// ---------- Arrow IPC ----------

const CONT: [u8; 4] = [0xFF; 4];

pub fn looks_arrow_stream(head: &[u8]) -> bool {
    // A stream starts with the continuation marker and a Schema message.
    head.len() >= 8 && head[0..4] == CONT && i32::from_le_bytes(head[4..8].try_into().unwrap()) > 0
}

fn type_name(tag: u8) -> &'static str {
    match tag {
        1 => "null",
        2 => "int",
        3 => "float",
        4 => "binary",
        5 => "utf8",
        6 => "bool",
        7 => "decimal",
        8 => "date",
        9 => "time",
        10 => "timestamp",
        11 => "interval",
        12 => "list",
        13 => "struct",
        14 => "union",
        15 => "fixed_size_binary",
        16 => "fixed_size_list",
        17 => "map",
        18 => "duration",
        19 => "large_binary",
        20 => "large_utf8",
        21 => "large_list",
        22 => "run_end_encoded",
        23 => "binary_view",
        24 => "utf8_view",
        25 => "list_view",
        26 => "large_list_view",
        _ => "unknown",
    }
}

fn schema_columns(schema: &Table) -> Result<Vec<String>, ReadError> {
    // Schema: 0 endianness, 1 fields. Field: 0 name, 1 nullable, 2 type_type.
    let mut out = Vec::new();
    for f in schema.tables(1)? {
        let name = f.string(0)?.unwrap_or_default();
        out.push(format!("{name}:{}", type_name(f.u8(2, 0)?)));
    }
    Ok(out)
}

/// One encapsulated message at `at`: (Message table, metadata end, body length).
fn message(b: &[u8], at: usize) -> Result<Option<(Table<'_>, usize, i64)>, ReadError> {
    let mut p = at;
    let mut len = i32le(b, p)?;
    if len == -1 {
        p += 4;
        len = i32le(b, p)?;
    }
    if len == 0 {
        return Ok(None); // end of stream
    }
    if len < 0 {
        return Err(bad(format!("negative message length at {at}")));
    }
    let meta = get(b, p + 4, len as usize)?;
    let root = Table::root(meta)?;
    // Message: 0 version, 1 header_type, 2 header, 3 bodyLength.
    let body = root.i64(3, 0)?;
    Ok(Some((root, p + 4 + len as usize, body)))
}

/// Column names and types, record batch count, total rows, dictionary
/// batches, metadata version. Reads the file footer (file format) or walks
/// the messages (stream format).
pub fn read_arrow(b: &[u8]) -> Result<Summary, ReadError> {
    let mut s = Summary::new(Format::ArrowIpc);
    let (mut batches, mut rows, mut dicts) = (0u64, 0i64, 0u64);
    if b.starts_with(b"ARROW1") {
        if b.len() < 18 || &b[b.len() - 6..] != b"ARROW1" {
            return Err(bad("Arrow file without the trailing ARROW1 magic (cut short?)"));
        }
        let flen = i32le(b, b.len() - 10)? as usize;
        let fstart = (b.len() - 10).checked_sub(flen).ok_or_else(|| bad("footer length past start"))?;
        let footer_bytes = &b[fstart..b.len() - 10];
        let footer = Table::root(footer_bytes)?;
        // Footer: 0 version, 1 schema, 2 dictionaries, 3 recordBatches.
        s.version = Some(format!("V{}", footer.i16(0, 0)? + 1));
        if let Some(schema) = footer.table(1)? {
            s.columns = schema_columns(&schema)?;
        }
        if let Some((_, n)) = footer.vector(2)? {
            dicts = n as u64;
        }
        if let Some((start, n)) = footer.vector(3)? {
            // Block struct: offset i64, metaDataLength i32, pad, bodyLength i64.
            for k in 0..n {
                let off = i64le(footer_bytes, start + 24 * k)? as usize;
                batches += 1;
                if let Some((m, _, _)) = message(b, off)? {
                    if let Some(rb) = m.table(2)? {
                        rows += rb.i64(0, 0)?;
                    }
                }
            }
        }
        s.set("layout", "file");
    } else {
        let mut at = 0usize;
        while at + 4 <= b.len() {
            let Some((m, meta_end, body)) = message(b, at)? else { break };
            match m.u8(1, 0)? {
                1 => {
                    s.version = Some(format!("V{}", m.i16(0, 0)? + 1));
                    if let Some(schema) = m.table(2)? {
                        s.columns = schema_columns(&schema)?;
                    }
                }
                2 => dicts += 1,
                3 => {
                    batches += 1;
                    if let Some(rb) = m.table(2)? {
                        rows += rb.i64(0, 0)?;
                    }
                }
                _ => {}
            }
            // Message bodies are 8-byte aligned after padded metadata.
            at = meta_end + body.max(0) as usize;
        }
        if s.version.is_none() {
            return Err(bad("stream without a Schema message"));
        }
        s.set("layout", "stream");
    }
    s.records = Some(rows.max(0) as u64);
    s.set("record_batches", batches);
    s.set("dictionary_batches", dicts);
    let _ = u32le;
    Ok(s)
}

// ---------- MLflow ----------

pub fn looks_mlflow_meta(text: &str) -> bool {
    text.contains("run_id:") && text.contains("experiment_id:")
}

fn meta_value(text: &str, key: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(':')))
        .map(crate::util::unquote)
        .filter(|v| !v.is_empty() && v != "null")
}

/// Run id, name, experiment, status, start and end time (ms since epoch, as
/// written), every metric with its point count and last value, and the
/// parameter and tag names (never their values).
pub fn read_mlflow(dir: &Path) -> Result<Summary, ReadError> {
    let meta = fs::read_to_string(dir.join("meta.yaml"))?;
    if !looks_mlflow_meta(&meta) {
        return Err(bad("meta.yaml without run_id and experiment_id"));
    }
    let mut s = Summary::new(Format::MlflowRun);
    for k in ["run_id", "run_name", "experiment_id", "lifecycle_stage", "user_id"] {
        if let Some(v) = meta_value(&meta, k) {
            s.set(k, v);
        }
    }
    if let Some(st) = meta_value(&meta, "status") {
        let named = match st.as_str() {
            "1" => "RUNNING",
            "2" => "SCHEDULED",
            "3" => "FINISHED",
            "4" => "FAILED",
            "5" => "KILLED",
            other => other,
        };
        s.set("status", named);
    }
    s.first_time = meta_value(&meta, "start_time");
    s.last_time = meta_value(&meta, "end_time");
    let mut points = 0u64;
    let mut metrics = Vec::new();
    walk_files(&dir.join("metrics"), "", &mut metrics)?;
    metrics.sort();
    for (name, path) in &metrics {
        let text = fs::read_to_string(path)?;
        let mut n = 0u64;
        let mut last: Option<(i64, String, i64)> = None;
        for line in text.lines() {
            // "<timestamp> <value> <step>"; older files have no step.
            let w: Vec<&str> = line.split_whitespace().collect();
            if w.len() < 2 {
                continue;
            }
            let ts: i64 = w[0].parse().map_err(|_| bad(format!("metric {name}: bad timestamp {}", w[0])))?;
            let step: i64 = w.get(2).and_then(|x| x.parse().ok()).unwrap_or(0);
            n += 1;
            let newer = match &last {
                Some((lts, _, lstep)) => (step, ts) >= (*lstep, *lts),
                None => true,
            };
            if newer {
                last = Some((ts, w[1].to_string(), step));
            }
        }
        points += n;
        s.columns.push(name.clone());
        if let Some((_, v, step)) = last {
            s.set(&format!("metric.{name}"), format!("{v} (step {step}, {n} points)"));
        }
    }
    let mut params = Vec::new();
    walk_files(&dir.join("params"), "", &mut params)?;
    let mut tags = Vec::new();
    walk_files(&dir.join("tags"), "", &mut tags)?;
    s.set("params", params.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>().join(","));
    s.set("tags", tags.len());
    s.records = Some(points);
    Ok(s)
}

/// Files under `dir`, named by their path relative to it with `/` (MLflow
/// keys such as `train/loss` are nested folders).
fn walk_files(dir: &Path, prefix: &str, out: &mut Vec<(String, std::path::PathBuf)>) -> Result<(), ReadError> {
    let Ok(rd) = fs::read_dir(dir) else { return Ok(()) };
    for e in rd {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let full = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        if e.file_type()?.is_dir() {
            walk_files(&e.path(), &full, out)?;
        } else {
            out.push((full, e.path()));
        }
    }
    Ok(())
}
