//! Kernel: SQLite databases, Terraform plan and state JSON, Kubernetes YAML.

use std::collections::BTreeMap;

use serde_json::Value as J;

use crate::sqlite::Db;
use crate::util::unquote;
use crate::{bad, Format, ReadError, Summary};

// ---------- SQLite ----------

/// Header facts (page size and count, encoding, user_version, application
/// id, the SQLite version that last wrote it, WAL mode), every table with
/// its row count, and index, view and trigger counts.
pub fn read_sqlite(b: &[u8]) -> Result<Summary, ReadError> {
    let db = Db::open(b)?;
    let mut s = Summary::new(Format::Sqlite);
    let v = db.sqlite_version;
    if v > 0 {
        s.version = Some(format!("{}.{}.{}", v / 1_000_000, (v / 1000) % 1000, v % 1000));
    }
    s.set("page_size", db.page_size);
    s.set("page_count", db.page_count);
    s.set("encoding", match db.text_encoding {
        1 => "utf-8",
        2 => "utf-16le",
        3 => "utf-16be",
        _ => "unset",
    });
    s.set("user_version", db.user_version);
    s.set("application_id", db.application_id);
    s.set("wal_mode", db.wal);
    let schema = db.schema()?;
    let mut kinds: BTreeMap<&str, u64> = BTreeMap::new();
    let mut total = 0u64;
    for e in &schema {
        *kinds.entry(e.kind.as_str()).or_default() += 1;
        if e.kind == "table" && e.root > 0 {
            let n = db.count(e.root)?;
            total += n;
            s.columns.push(e.name.clone());
            s.set(&format!("rows.{}", e.name), n);
        }
    }
    for k in ["table", "index", "view", "trigger"] {
        s.set(&format!("{k}s"), kinds.get(k).copied().unwrap_or(0));
    }
    s.records = Some(total);
    Ok(s)
}

// ---------- Terraform ----------

pub fn looks_terraform(text: &str) -> bool {
    text.trim_start().starts_with('{') && text.contains("\"terraform_version\"")
}

/// Plan (`terraform show -json plan`): actions per resource change.
/// State (`terraform show -json`): resources by module.
/// Raw .tfstate (version 4): serial, lineage, resources and instances.
/// Attribute values are never returned.
pub fn read_terraform(b: &[u8]) -> Result<Summary, ReadError> {
    let v: J = serde_json::from_slice(b).map_err(|e| bad(format!("JSON: {e}")))?;
    let mut s = Summary::new(Format::TerraformJson);
    let tf = v.get("terraform_version").and_then(J::as_str).unwrap_or("").to_string();
    s.set("terraform_version", &tf);
    if let Some(changes) = v.get("resource_changes").and_then(J::as_array) {
        s.version = v.get("format_version").and_then(J::as_str).map(|x| format!("plan format {x}"));
        let mut acts: BTreeMap<&str, u64> = BTreeMap::new();
        for c in changes {
            let a: Vec<&str> = c
                .pointer("/change/actions")
                .and_then(J::as_array)
                .map(|x| x.iter().filter_map(J::as_str).collect())
                .unwrap_or_default();
            let kind = match a.as_slice() {
                ["no-op"] => "no-op",
                ["create"] => "create",
                ["read"] => "read",
                ["update"] => "update",
                ["delete"] => "delete",
                ["delete", "create"] | ["create", "delete"] => "replace",
                _ => "other",
            };
            *acts.entry(kind).or_default() += 1;
            if kind != "no-op" {
                if let Some(addr) = c.get("address").and_then(J::as_str) {
                    s.columns.push(format!("{kind} {addr}"));
                }
            }
        }
        s.set("kind", "plan");
        for k in ["create", "update", "replace", "delete", "read", "no-op", "other"] {
            s.set(k, acts.get(k).copied().unwrap_or(0));
        }
        s.records = Some(changes.len() as u64);
        if let Some(ts) = v.get("timestamp").and_then(J::as_str) {
            s.first_time = Some(ts.to_string());
        }
        return Ok(s);
    }
    if let Some(root) = v.pointer("/values/root_module") {
        s.version = v.get("format_version").and_then(J::as_str).map(|x| format!("state format {x}"));
        let mut addrs = Vec::new();
        collect_module(root, &mut addrs);
        s.set("kind", "state (show -json)");
        s.records = Some(addrs.len() as u64);
        s.columns = addrs;
        return Ok(s);
    }
    if let Some(res) = v.get("resources").and_then(J::as_array) {
        s.version = v.get("version").and_then(J::as_u64).map(|x| format!("tfstate {x}"));
        s.set("kind", "tfstate");
        if let Some(serial) = v.get("serial").and_then(J::as_u64) {
            s.set("serial", serial);
        }
        if let Some(l) = v.get("lineage").and_then(J::as_str) {
            s.set("lineage", l);
        }
        let mut instances = 0u64;
        for r in res {
            let module = r.get("module").and_then(J::as_str).map(|m| format!("{m}.")).unwrap_or_default();
            let mode = r.get("mode").and_then(J::as_str).unwrap_or("managed");
            let prefix = if mode == "data" { "data." } else { "" };
            let t = r.get("type").and_then(J::as_str).unwrap_or("?");
            let n = r.get("name").and_then(J::as_str).unwrap_or("?");
            s.columns.push(format!("{module}{prefix}{t}.{n}"));
            instances += r.get("instances").and_then(J::as_array).map(|a| a.len() as u64).unwrap_or(0);
        }
        s.set("instances", instances);
        s.records = Some(res.len() as u64);
        return Ok(s);
    }
    Err(bad("JSON with terraform_version but no resource_changes, values.root_module or resources"))
}

fn collect_module(m: &J, out: &mut Vec<String>) {
    if let Some(rs) = m.get("resources").and_then(J::as_array) {
        out.extend(rs.iter().filter_map(|r| r.get("address").and_then(J::as_str).map(String::from)));
    }
    if let Some(children) = m.get("child_modules").and_then(J::as_array) {
        for c in children {
            collect_module(c, out);
        }
    }
}

// ---------- Kubernetes ----------

pub fn looks_kubernetes(text: &str) -> bool {
    text.lines().any(|l| l.starts_with("apiVersion:")) && text.lines().any(|l| l.starts_with("kind:"))
}

/// Objects per document: apiVersion, kind, namespace/name; counts by kind.
/// A small line reader, not a YAML parser: it reads top-level `apiVersion`
/// and `kind` and the `metadata` block's `name` and `namespace`. Flow style
/// (`metadata: {name: x}`) and anchors are not read.
pub fn read_kubernetes(text: &str) -> Result<Summary, ReadError> {
    let mut s = Summary::new(Format::KubernetesYaml);
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let mut api: BTreeMap<String, u64> = BTreeMap::new();
    let (mut docs, mut empty) = (0u64, 0u64);
    for doc in split_docs(text) {
        let (mut a, mut k, mut name, mut ns) = (None, None, None, None);
        let mut in_meta = false;
        let mut meta_indent = None::<usize>;
        for line in doc.lines() {
            if line.trim().is_empty() || line.trim_start().starts_with('#') {
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            if indent == 0 {
                in_meta = line.trim_end() == "metadata:";
                meta_indent = None;
                if let Some(v) = line.strip_prefix("apiVersion:") {
                    a = Some(unquote(v));
                } else if let Some(v) = line.strip_prefix("kind:") {
                    k = Some(unquote(v));
                }
                continue;
            }
            if in_meta {
                let mi = *meta_indent.get_or_insert(indent);
                if indent == mi {
                    let t = line.trim_start();
                    if let Some(v) = t.strip_prefix("name:") {
                        name = Some(unquote(v));
                    } else if let Some(v) = t.strip_prefix("namespace:") {
                        ns = Some(unquote(v));
                    }
                }
            }
        }
        match (a, k) {
            (Some(a), Some(k)) => {
                docs += 1;
                *kinds.entry(k.clone()).or_default() += 1;
                *api.entry(a).or_default() += 1;
                let id = match (ns, name) {
                    (Some(ns), Some(n)) => format!("{k} {ns}/{n}"),
                    (None, Some(n)) => format!("{k} {n}"),
                    _ => format!("{k} (no name)"),
                };
                s.columns.push(id);
            }
            _ => empty += 1,
        }
    }
    if docs == 0 {
        return Err(bad("no document with apiVersion and kind"));
    }
    s.records = Some(docs);
    s.set("kinds", kinds.iter().map(|(k, n)| format!("{k}:{n}")).collect::<Vec<_>>().join(","));
    s.set("api_versions", api.keys().cloned().collect::<Vec<_>>().join(","));
    s.set("other_documents", empty);
    Ok(s)
}

fn split_docs(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for line in text.lines() {
        if line.starts_with("---") {
            out.push(String::new());
            continue;
        }
        if line.starts_with("...") {
            continue;
        }
        let cur = out.last_mut().unwrap();
        cur.push_str(line);
        cur.push('\n');
    }
    out.retain(|d| !d.trim().is_empty());
    out
}
