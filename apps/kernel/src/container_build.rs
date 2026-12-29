//! `kernel-cli container-build --image NAME@sha256:DIGEST [--artifact FILE] --yes -- COMMAND` (row 27): builds a project inside a
//! container whose image is pinned by its digest, so that everybody builds with the same tools.
//!
//! A name with a tag is refused: a tag can mean another image tomorrow. The image has to be on this computer (`--pull` fetches
//! it), and what Docker says of it has to have the digest. The container has no network unless `--network` is given, sees the
//! project's folder and nothing else of the computer, writes as its owner, and is thrown away at the end. Docker or Podman does
//! the work. Only in a folder trusted in the window.

use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::field;

pub const USAGE: &str = "kernel-cli container-build --image NAME@sha256:DIGEST [--artifact FILE ...] [--record FILE] [--repo FOLDER] [--with docker|podman] [--pull] [--network] [--yes] -- COMMAND [ARGUMENTS]\n\n  --image     the image by its digest, or sha256:ID of one that was made here\n  --artifact  a file that the build has to make\n  --record    write down the image, the command and the SHA-256 of each artifact, to a new file\n  --pull      fetch the image when it is not on this computer\n  --network   let the build reach the network\n  --yes       run it; without it the line is shown\n\nExit 0 built, 3 the build failed or an artifact is not new, 5 nothing was run or no --artifact was named, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The digest of a pinned image: `NAME@sha256:...` or `sha256:...`.
fn digest(image: &str) -> Result<&str, String> {
    let (name, d) = image.rsplit_once("sha256:").ok_or_else(|| format!("{image} is not pinned: a tag can mean another image tomorrow. Write NAME@sha256:DIGEST, as docker images --digests shows it"))?;
    let clean = name.is_empty() || name.strip_suffix('@').is_some_and(|n| !n.is_empty() && !n.starts_with('-') && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/:".contains(&b)));
    if !clean || d.len() != 64 || !d.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(format!("{image} is no image with a whole digest (NAME@sha256: and 64 digits)"));
    }
    Ok(d)
}

/// The sum of an artifact. A link that the build made to a file outside of the project is nothing that it built, and a pipe
/// would be waited for without an end.
fn sum(root: &Path, a: &str) -> Option<String> {
    let real = crate::place::real(root.join(a)).ok().filter(|p| p.starts_with(root) && p.is_file())?;
    Some(Sha256::digest(std::fs::read(real).ok()?).iter().map(|x| format!("{x:02x}")).collect())
}

/// Whose files the build makes: the owner of the project's folder.
#[cfg(unix)]
fn owner(root: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    root.metadata().ok().map(|m| format!("{}:{}", m.uid(), m.gid()))
}

#[cfg(not(unix))]
fn owner(_: &Path) -> Option<String> {
    None
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let cut = args.iter().position(|a| a == "--").ok_or_else(|| format!("the command comes after --\n\n{USAGE}"))?;
    let o = field::opts(&args[..cut], &["image", "artifact", "record", "repo", "with"], &["pull", "network", "yes"], USAGE)?;
    o.files(0, USAGE)?;
    let command = &args[cut + 1..];
    if command.is_empty() {
        return Err(USAGE.into());
    }
    let image = o.need("image", USAGE)?;
    let digest = digest(image)?;
    let with = o.one("with")?.unwrap_or("docker");
    if !["docker", "podman"].contains(&with) {
        return Err(format!("--with {with}: docker or podman"));
    }
    let repo = o.one("repo")?.unwrap_or(".");
    let root = std::path::absolute(repo).and_then(crate::place::real).map_err(|e| format!("{repo}: {e}"))?;
    let artifacts = o.many("artifact");
    if let Some(a) = artifacts.iter().find(|a| Path::new(a).is_absolute() || a.split(['/', '\\']).any(|p| p == "..")) {
        return Err(format!("--artifact {a} must be a path inside of the project"));
    }
    let record = o.one("record")?;
    if let Some(r) = record.filter(|r| Path::new(r).symlink_metadata().is_ok()) {
        return Err(format!("{r} is there already: it is not written over"));
    }
    let folder = root.display().to_string();
    // Docker reads commas and quotes in this as its own.
    if folder.contains([',', '"', '\n']) {
        return Err(format!("{folder}: a folder with a comma or a quote in its name cannot be given to a container"));
    }
    let mut words: Vec<String> = ["run", "--rm", "--pull", "never", "--security-opt", "no-new-privileges"].map(String::from).to_vec();
    if !o.flag("network") {
        words.extend(["--network", "none"].map(String::from));
    }
    // Podman without root gives the person another number inside, who could not write the folder.
    if with == "podman" {
        words.push("--userns=keep-id".into());
    }
    if let Some(u) = owner(&root) {
        words.extend(["--user".to_string(), u]);
    }
    words.extend(["--mount".to_string(), format!("type=bind,source={folder},target=/work"), "--workdir".into(), "/work".into(), image.to_string()]);
    words.extend(command.iter().cloned());
    let shown = format!("{with} {}\n", words.join(" "));
    if !o.flag("yes") {
        return Ok((format!("{shown}Not checked: nothing was run. Add --yes to build.\n"), 5));
    }
    crate::run_task::trusted(&root)?;
    let program = crate::tools::absolute(with)?;
    let look = || -> Result<Option<Value>, String> {
        let out = Command::new(&program).args(["image", "inspect", image]).stdin(Stdio::null()).output().map_err(|e| format!("{with}: {e}"))?;
        if out.status.success() {
            return serde_json::from_slice(&out.stdout).map(Some).map_err(|e| format!("{with} did not describe the image: {e}"));
        }
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        if said.to_lowercase().contains("no such image") || said.contains("image not known") { Ok(None) } else { Err(format!("{with}: {}", said.trim())) }
    };
    let mut there = look()?;
    if there.is_none() && o.flag("pull") {
        let status = Command::new(&program).args(["pull", image]).stdin(Stdio::null()).status().map_err(|e| format!("{with}: {e}"))?;
        if !status.success() {
            return Err(format!("{with} could not fetch {image}"));
        }
        there = look()?;
    }
    let Some(there) = there else { return Ok((format!("{shown}Not checked: this image is not on this computer. --pull fetches it.\n"), 5)) };
    let one = &there[0];
    let whole = format!("sha256:{digest}");
    let by_digest = one["RepoDigests"].as_array().is_some_and(|v| v.iter().filter_map(Value::as_str).any(|d| d.ends_with(&whole)));
    let by_id = one["Id"].as_str().is_some_and(|i| i.trim_start_matches("sha256:") == digest);
    if !by_digest && !by_id {
        return Ok((format!("FAIL: the image that {with} has under this name does not have the digest\n"), 3));
    }
    let time = |a: &str| root.join(a).metadata().and_then(|m| m.modified()).ok();
    let before: Vec<_> = artifacts.iter().map(|a| time(a)).collect();
    let status = Command::new(&program).args(&words).stdin(Stdio::null()).status().map_err(|e| format!("{with}: {e}"))?;
    if !status.success() {
        return Ok((format!("{shown}FAIL: the build in the container ended with {status}\n"), 3));
    }
    if artifacts.is_empty() {
        return Ok((format!("{shown}Not checked: the command ended well in {image}, and what it had to make was not named. Give --artifact\n"), 5));
    }
    let (mut t, mut old) = (String::new(), false);
    let mut note = format!("image: {image}\ncommand: {}\nnetwork: {}\n", command.join(" "), if o.flag("network") { "yes" } else { "none" });
    for (a, was) in artifacts.iter().zip(before) {
        match sum(&root, a) {
            Some(s) if time(a) != was => {
                t += &format!("{a}: SHA-256 {s}\n");
                note += &format!("sha256 of {a}: {s}\n");
            }
            Some(_) => {
                old = true;
                t += &format!("FAIL: {a} is from before, this build did not write it\n");
            }
            None => {
                old = true;
                t += &format!("FAIL: the build made no {a} that is a file of this project\n");
            }
        }
    }
    if let Some(r) = record.filter(|_| !old) {
        crate::sheet::write_new(Path::new(r), note.as_bytes())?;
        t += &format!("Record: {r}\n");
    }
    let head = if old { String::new() } else { format!("PASS: built in {image}\n") };
    Ok((format!("{shown}{head}{t}"), if old { 3 } else { 0 }))
}
