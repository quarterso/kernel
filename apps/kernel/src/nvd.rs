//! Known vulnerabilities out of the National Vulnerability Database (row 129), for `kernel-cli sbom --nvd FOLDER --cpes CPES.csv`.
//!
//! The NVD answers anybody, without a key (https://nvd.nist.gov/developers/vulnerabilities). With `--online` Kernel asks it for
//! each component, which tells it the names of these products and nothing else, and keeps each answer as it came in FOLDER.
//! Without `--online` the answers in FOLDER are read. A product is named as the NVD names it, `a:zlib:zlib`: part, vendor and
//! product of its CPE. The person writes that name, since a guess could ask for another product.
//!
//! A CVE applies when one of its vulnerable entries for the product has the version: the same one, or inside its bounds. An
//! entry that cannot be compared, a CVE that names no versions yet, an answer that is not whole, and a product that the NVD
//! does not know are Not checked. A CVE that needs a second product to be there is a FAIL that says so.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::field::{Line, answer, verdict};
use crate::sbom::{Version, order, version_parts};
use crate::sheet::{self, Sheet};

const CVES: &str = "https://services.nvd.nist.gov/rest/json/cves/2.0?resultsPerPage=2000";
const CPES: &str = "https://services.nvd.nist.gov/rest/json/cpes/2.0?resultsPerPage=1";
/// The NVD asks for six seconds between two questions.
const PAUSE: Duration = Duration::from_secs(6);

pub(crate) struct Nvd {
    folder: PathBuf,
    online: bool,
    asked: usize,
    pub(crate) names: Sheet,
}

/// What a CVE says about one version.
#[derive(Debug, PartialEq)]
enum Says {
    /// With the entry, and whether another product has to be there too.
    Yes(String, bool),
    No,
    Unknown(String),
}

/// The parts of a CPE 2.3 name. A colon behind a backslash is a part of the text.
fn parts(cpe: &str) -> Vec<String> {
    let (mut out, mut quoted) = (vec![String::new()], false);
    for c in cpe.chars() {
        if c == ':' && !quoted {
            out.push(String::new());
        } else if let Some(last) = out.last_mut() {
            last.push(c);
        }
        quoted = c == '\\' && !quoted;
    }
    out
}

/// One entry of a CVE against a version. None: it is of another product, or not of a vulnerable one.
fn entry(m: &Value, product: &[String], v: &Version) -> Option<Says> {
    let p = parts(m["criteria"].as_str()?);
    // cpe, 2.3, part, vendor, product, version, update
    if p.len() < 7 || p[2..5] != *product {
        return None;
    }
    if m["vulnerable"].as_bool() != Some(true) {
        return None;
    }
    let bound = |k: &str| m[k].as_str().map(str::to_string);
    let bounds = [("from", bound("versionStartIncluding")), ("above", bound("versionStartExcluding")), ("up to", bound("versionEndIncluding")), ("before", bound("versionEndExcluding"))];
    let (version, update) = (p[5].as_str(), p[6].as_str());
    if version == "*" {
        let mut said = vec![];
        let mut inside = true;
        for (word, b) in bounds {
            let Some(b) = b else { continue };
            let Some(w) = version_parts(&b) else { return Some(Says::Unknown(format!("its bound {b} cannot be compared"))) };
            let o = order(v, &w);
            inside &= match word {
                "from" => o.is_ge(),
                "above" => o.is_gt(),
                "up to" => o.is_le(),
                _ => o.is_lt(),
            };
            said.push(format!("{word} {b}"));
        }
        return Some(if !inside { Says::No } else { Says::Yes(if said.is_empty() { "all versions".into() } else { said.join(", ") }, false) });
    }
    if version == "-" {
        return Some(Says::Unknown("it names no version".into()));
    }
    let plain = version.replace('\\', "");
    let Some(w) = version_parts(&plain) else { return Some(Says::Unknown(format!("its version {plain} cannot be compared"))) };
    if matches!(update, "*" | "-" | "") {
        return Some(if order(v, &w).is_eq() { Says::Yes(plain, false) } else { Says::No });
    }
    // OpenSSL 1.1.1k is written as version 1.1.1 and update k; an rc or a patch is of a version that cannot be told here.
    let whole = format!("{plain}{update}");
    match version_parts(&whole).filter(|_| update.len() == 1) {
        Some(w) => Some(if order(v, &w).is_eq() { Says::Yes(whole, false) } else { Says::No }),
        None if order(v, &w).is_eq() => Some(Says::Unknown(format!("it names {plain} {update}, and which one this is is not known"))),
        None => Some(Says::No),
    }
}

/// A CVE against a version: one entry that has it is enough, and one that cannot be compared stays open.
fn says(cve: &Value, product: &[String], v: &Version) -> Says {
    let none = vec![];
    let (mut open, mut mine) = (None, false);
    for config in cve["configurations"].as_array().unwrap_or(&none) {
        let nodes = config["nodes"].as_array().unwrap_or(&none);
        for node in nodes {
            let entries = node["cpeMatch"].as_array().unwrap_or(&none);
            for m in entries {
                let Some(s) = entry(m, product, v) else { continue };
                mine = true;
                let turned = node["negate"].as_bool() == Some(true) || config["negate"].as_bool() == Some(true);
                match s {
                    _ if turned => open = Some("it names the versions that are not meant".to_string()),
                    Says::Yes(e, _) => {
                        let and = config["operator"].as_str() == Some("AND") && nodes.len() > 1 || node["operator"].as_str() == Some("AND") && entries.len() > 1;
                        return Says::Yes(e, and);
                    }
                    Says::Unknown(why) => open = Some(why),
                    Says::No => {}
                }
            }
        }
    }
    match open {
        Some(why) => Says::Unknown(why),
        None if mine => Says::No,
        None => Says::Unknown("it names no vulnerable version of this product yet".into()),
    }
}

/// A text cut to one short line.
fn short(t: &str) -> String {
    let one = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 140 { format!("{}...", one.chars().take(140).collect::<String>()) } else { one }
}

impl Nvd {
    pub(crate) fn open(folder: &str, names: &str, online: bool) -> Result<Nvd, String> {
        let names = sheet::read(names, &["component", "cpe"], &[])?;
        for (i, r) in names.rows.iter().enumerate() {
            let cpe = names.get(r, "cpe");
            let good = cpe.split(':').count() == 3 && matches!(cpe.split(':').next(), Some("a" | "o" | "h")) && cpe.split(':').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b)));
            if !good || names.get(r, "component").is_empty() {
                return Err(format!("{}: line {}: write a component, and its product as the NVD names it, such as a:zlib:zlib", names.name, r.line));
            }
            if names.rows[..i].iter().any(|x| names.get(x, "component").eq_ignore_ascii_case(names.get(r, "component"))) {
                return Err(format!("{}: line {}: {} is there twice", names.name, r.line, names.get(r, "component")));
            }
        }
        let folder = PathBuf::from(folder);
        if online {
            std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        }
        Ok(Nvd { folder, online, asked: 0, names })
    }

    /// One answer of the NVD: from the network and then kept, or from the folder. An error is a reason for Not checked.
    fn page(&mut self, file: &str, address: &str) -> Result<Value, String> {
        let at = self.folder.join(file);
        if self.online {
            if self.asked > 0 {
                std::thread::sleep(PAUSE);
            }
            self.asked += 1;
            let part = self.folder.join(format!("{file}.part"));
            let out = Command::new(crate::tools::absolute("curl")?).args(["--fail", "--silent", "--show-error", "--max-time", "120", "--proto", "=https", "--output"]).arg(&part).args(["--", address]).stdin(Stdio::null()).output().map_err(|e| format!("curl: {e}"))?;
            if !out.status.success() {
                let _ = std::fs::remove_file(&part);
                return Err(format!("the NVD did not answer: {}", String::from_utf8_lossy(&out.stderr).trim()));
            }
            read(&part)?;
            std::fs::rename(&part, &at).map_err(|e| format!("{}: {e}", at.display()))?;
        }
        if !at.is_file() {
            return Err(format!("{} is not there: --online asks the NVD", at.display()));
        }
        read(&at)
    }

    /// All CVEs of a product, and the day of the oldest answer.
    fn cves(&mut self, cpe: &str) -> Result<(Vec<Value>, String), String> {
        let name = cpe.replace(':', "_");
        let (mut all, mut day): (Vec<Value>, Option<String>) = (vec![], None);
        loop {
            let start = all.len();
            let v = self.page(&format!("{name}-{start}.json"), &format!("{CVES}&startIndex={start}&virtualMatchString=cpe:2.3:{cpe}"))?;
            let (Some(total), Some(from), Some(list), Some(at)) = (v["totalResults"].as_u64(), v["startIndex"].as_u64(), v["vulnerabilities"].as_array(), v["timestamp"].as_str().and_then(|t| t.get(..10))) else {
                return Err(format!("{name}-{start}.json is no answer of the NVD about CVEs"));
            };
            if from != start as u64 {
                return Err(format!("{name}-{start}.json begins at {from}"));
            }
            if day.as_deref().is_none_or(|d| at < d) {
                day = Some(at.to_string());
            }
            all.extend(list.iter().cloned());
            if all.len() as u64 >= total {
                break;
            }
            if list.is_empty() {
                return Err(format!("the answers hold {} of {total} CVEs", all.len()));
            }
        }
        // None for a name that is spelt wrong looks like none for a good library.
        if all.is_empty() {
            let v = self.page(&format!("{name}-name.json"), &format!("{CPES}&cpeMatchString=cpe:2.3:{cpe}"))?;
            if v["totalResults"].as_u64().is_none_or(|n| n == 0) || !v["products"].is_array() {
                return Err(format!("the NVD knows no product {cpe}: check how it is spelt"));
            }
        }
        Ok((all, day.unwrap_or_default()))
    }

    /// The answers for one component. `version` is None when it is not known as a number.
    pub(crate) fn judge(&mut self, name: &str, version: Option<&str>) -> Vec<Line> {
        let cpe = self.names.rows.iter().find(|r| self.names.get(r, "component").eq_ignore_ascii_case(name)).map(|r| self.names.get(r, "cpe").to_string());
        let shown = version.unwrap_or("unknown");
        let Some(cpe) = cpe else { return vec![Line::open(name, format!("linked, version {shown}: it has no product of the NVD in the file of --cpes, so it was not looked up"))] };
        let Some(v) = version.and_then(version_parts) else { return vec![Line::open(name, format!("version {shown} cannot be compared with those of the NVD"))] };
        let (all, day) = match self.cves(&cpe) {
            Ok(x) => x,
            Err(e) => return vec![Line::open(name, format!("not looked up: {e}"))],
        };
        let product: Vec<String> = cpe.split(':').map(String::from).collect();
        let mut out = vec![];
        let mut open = 0usize;
        for c in all.iter().map(|x| &x["cve"]) {
            let id = c["id"].as_str().unwrap_or("a CVE without a number");
            if c["vulnStatus"].as_str() == Some("Rejected") {
                continue;
            }
            match says(c, &product, &v) {
                Says::No => {}
                Says::Yes(entry, and) => {
                    let none = vec![];
                    let text = c["descriptions"].as_array().unwrap_or(&none).iter().find(|d| d["lang"].as_str() == Some("en")).and_then(|d| d["value"].as_str()).map(short).unwrap_or_default();
                    let with = if and { ". It applies only together with another product that the CVE names" } else { "" };
                    out.push(Line::new(verdict(&format!("{name} {id}"), None, format!("version {shown} is vulnerable ({entry}){with}"), None, None, "", answer(false)), text));
                }
                Says::Unknown(why) => {
                    open += 1;
                    out.push(Line::open(&format!("{name} {id}"), why));
                }
            }
        }
        if out.is_empty() {
            out.push(Line::new(verdict(name, None, format!("linked, version {shown}: none of the {} CVEs that the NVD had for {cpe} on {day} is of this version", all.len()), None, None, "", answer(true)), ""));
        } else if open == out.len() {
            out.push(Line::open(name, format!("linked, version {shown}: no CVE is known to apply, and {open} could not be decided")));
        }
        out
    }
}

fn read(at: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(at).map_err(|e| format!("{}: {e}", at.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{} is cut or no JSON: {e}", at.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn one(m: Value, v: &str) -> Option<Says> {
        entry(&m, &["a".to_string(), "zlib".to_string(), "zlib".to_string()], &version_parts(v).unwrap())
    }

    #[test]
    fn an_entry_has_a_version_at_its_edge_or_not() {
        let range = json!({"vulnerable": true, "criteria": "cpe:2.3:a:zlib:zlib:*:*:*:*:*:*:*:*", "versionStartIncluding": "1.2.2", "versionEndExcluding": "1.2.12"});
        for v in ["1.2.2", "1.2.11"] {
            assert_eq!(one(range.clone(), v), Some(Says::Yes("from 1.2.2, before 1.2.12".into(), false)));
        }
        assert_eq!([one(range.clone(), "1.2.1"), one(range.clone(), "1.2.12")], [Some(Says::No), Some(Says::No)]);
        let mut other = range.clone();
        other["criteria"] = json!("cpe:2.3:a:other:zlib:*:*:*:*:*:*:*:*");
        assert_eq!(one(other, "1.2.11"), None);
        let mut fixed = range;
        fixed["vulnerable"] = json!(false);
        assert_eq!(one(fixed, "1.2.11"), None);
        let letter = json!({"vulnerable": true, "criteria": "cpe:2.3:a:zlib:zlib:1.1.1:k:*:*:*:*:*:*"});
        assert_eq!([one(letter.clone(), "1.1.1k"), one(letter, "1.1.1")], [Some(Says::Yes("1.1.1k".into(), false)), Some(Says::No)]);
        let early = json!({"vulnerable": true, "criteria": "cpe:2.3:a:zlib:zlib:2.0:rc1:*:*:*:*:*:*"});
        assert!(matches!(one(early.clone(), "2.0"), Some(Says::Unknown(_))) && one(early, "2.1") == Some(Says::No));
    }

    #[test]
    fn a_colon_behind_a_backslash_is_text() {
        assert_eq!(parts("cpe:2.3:a:x\\:y:z"), ["cpe", "2.3", "a", "x\\:y", "z"]);
    }
}
