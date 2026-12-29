#![cfg(unix)]
//! `kernel-cli secrets` as a program, on made-up files. Every value that looks like a secret is put together here while the test runs,
//! from pieces that are none (so that no secret-like string stands in this file, and gitleaks passes on the repository). The values are random
//! characters from python3 (seed 1209) and belong to nothing.
//! Hand sums: the made-up file has 12 lines with a secret (lines 2 to 13): 6 key shapes (AWS 4+16 = 20 characters, GitHub 4+36 = 40,
//! Slack 5+28 = 33, Google 4+35 = 39, Stripe 8+24 = 32, a JSON web token 27+1+22+1+26 = 77), one private key header (31 characters)
//! and 5 assignments (32, 40, 30, 36 and 26 characters). Exit 3, and not one whole value in the text or the JSON.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const V1: &str = "8BTV3UI6CWYXMEJ7";
const V2: &str = "LYyXnLgWivPv8K7Q1uS6oCJmxuoetIpIECKY";
const V3: &str = "nTHLZkzetA2tfULCjZqzaGqfuWFw";
const V4: &str = "7HSWTzhoN7_eQGIGFb-N-rk3XWVGzU20aTn";
const V5: &str = "uvR7XQmZrkzbtcI5F1nhmKyB";
const V6: &str = "8KnrHqZtl6dZvP5Yf5izDgZ5";
const V7: &str = "FDTFrK3bg1t6lUFJcc7KKs";
const V8: &str = "vOwJsC624HgdqKu57Kaem5aBwH";
const V9: &str = "D9ceKBcs10abCN5xqtidzHlhJLLm1JQK";
const V10: &str = "e8c80c19061f2111b0530dc1b4b6bb60f882c2a0";
const V11: &str = "GAjlQ7sVcvMmqsfWZMiacq9pU26Be2";
const V12: &str = "VlOjVxDc9FQNGrWg9XgLkVLCXtSk8ednOpvl";
const V13: &str = "2r7nlBzCKEHQro64KITzkHo46n";

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-sc-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(d: &Path, rel: &str, bytes: &[u8]) -> PathBuf {
    let p = d.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, bytes).unwrap();
    p
}

fn sc(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("secrets").args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// The made-up file and, for each of lines 2 to 13, the whole value that must never be printed.
fn made_up() -> (String, Vec<String>) {
    let aws = ["AK", "IA", V1].concat();
    let gh = ["gh", "p_", V2].concat();
    let slack = ["xo", "xb-", V3].concat();
    let goog = ["AI", "za", V4].concat();
    let stripe = ["sk", "_li", "ve_", V5].concat();
    let jwt = ["ey", "J", V6, ".", V7, ".", V8].concat();
    let pem = ["-----BEG", "IN ", "RSA ", "PRIVATE ", "KEY-----"].concat();
    let n1 = ["db_", "pass", "word"].concat();
    let n2 = ["api_", "ke", "y"].concat();
    let n3 = ["auth", "_tok", "en"].concat();
    let n4 = ["SECR", "ET_", "KEY"].concat();
    let lines = vec![
        "// made-up file, made-up values".to_string(),
        format!("let a = \"{aws}\";"),
        format!("gh: {gh}"),
        format!("slack = '{slack}'"),
        format!("goog = {goog}"),
        format!("{stripe}"),
        format!("jwt = {jwt}"),
        pem.clone(),
        format!("{n1} = \"{V9}\""),
        format!("{n2}: {V10}"),
        format!("{{\"{n3}\": \"{V11}\"}}"),
        format!("Authorization: Bearer {V12}"),
        format!("#define {n4} \"{V13}\""),
    ];
    let whole = vec![aws, gh, slack, goog, stripe, jwt, pem, V9.into(), V10.into(), V11.into(), V12.into(), V13.into()];
    (lines.join("\n") + "\n", whole)
}

#[test]
fn every_kind_is_found_with_its_line_and_never_printed_whole() {
    let d = dir();
    let (text, whole) = made_up();
    let f = put(&d, "src/config.txt", text.as_bytes());
    let f = f.display().to_string();
    let (code, out, err) = sc(&[f.as_str()]);
    assert_eq!((code, err.as_str()), (Some(3), ""), "{out}");
    let expect: [(usize, &str, &str, usize); 12] = [
        (2, "AWS access key id", "AKIA", 20),
        (3, "GitHub token", "ghp_", 40),
        (4, "Slack token", "xoxb", 33),
        (5, "Google API key", "AIza", 39),
        (6, "Stripe live key", "sk_l", 32),
        (7, "JSON web token", "eyJ8", 77),
        (8, "private key block", "----", 31),
        (9, "long random-looking value assigned to a secret-looking name", "D9ce", 32),
        (10, "long random-looking value assigned to a secret-looking name", "e8c8", 40),
        (11, "long random-looking value assigned to a secret-looking name", "GAjl", 30),
        (12, "long random-looking value assigned to a secret-looking name", "VlOj", 36),
        (13, "long random-looking value assigned to a secret-looking name", "2r7n", 26),
    ];
    for (line, kind, start, len) in expect {
        assert!(out.contains(&format!("FAIL        Secret at {f}:{line}: {kind}, starts {start}... ({len} characters). A secret in the tree")), "line {line}: {out}");
    }
    assert!(out.contains("found: 12") && out.contains("files read: 1") && out.contains("12 FAILED:"), "{out}");
    // The same, as JSON: the start and the length only.
    let (_, json, _) = sc(&[f.as_str(), "--json"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let s = v["secrets"].as_array().unwrap();
    assert_eq!(s.len(), 12);
    assert_eq!((s[0]["line"].as_u64(), s[0]["start"].as_str(), s[0]["length"].as_u64()), (Some(2), Some("AKIA"), Some(20)));
    assert_eq!(v["exit"], 3);
    // No whole value, and not even a piece of it, is in the text or in the JSON.
    for w in &whole[..7] {
        if w.starts_with("-----") {
            continue;
        }
        for piece in [&w[4..12], &w[w.len() - 8..]] {
            assert!(!out.contains(piece) && !json.contains(piece), "a piece of a secret was printed: {piece}");
        }
    }
    for w in &whole[7..] {
        for piece in [&w[4..12], &w[w.len() - 8..]] {
            assert!(!out.contains(piece) && !json.contains(piece), "a piece of a secret was printed: {piece}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_tree_with_none_passes_and_the_look_alikes_are_left_alone() {
    let d = dir();
    let hash = ["e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"].concat();
    let compare = ["if (pass", "word == \"", V9, "\") {}"].concat();
    let text = format!(
        "const SHA = \"{hash}\";\npassword = \"changeme-changeme-changeme\"\ntoken = \"abc123\"\nsecret = \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1\"\nmonkey = \"{V9}\"\nkeyboard_layout: \"{V9}\"\n{compare}\nversion = \"{V9}\"\nthe_api_key = \"your_ke\" + \"y_goes_here_12345678\"\nauth_url = \"https://example.org/a/very/long/path/1\"\ntoken = \"$CI_TOKEN_FROM_THE_SYSTEM_1\"\n"
    );
    put(&d, "a/notes.c", text.as_bytes());
    put(&d, "a/b/other.h", b"#define LIMIT 100\n");
    let (code, out, _) = sc(&[d.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PASS        Secrets: none found in 2 files by the rules below") && out.contains("All 1 check PASS."), "{out}");
    assert!(out.contains("nothing found is not a proof"), "the limit is said: {out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn an_allow_file_needs_a_reason_and_the_allowed_one_is_still_shown() {
    let d = dir();
    let (text, _) = made_up();
    put(&d, "src/config.txt", text.as_bytes());
    let other = ["tok", "en = \"", V9, "\"\n"].concat();
    put(&d, "src/other.txt", other.as_bytes());
    let allow = put(&d, "allow.txt", b"# made-up allow file\nsrc/config.txt:2 | the id of a made-up test account\nsrc/other.txt | a value for the test double of the build system\nsrc/old.txt:9 | a file that was deleted\n");
    let a = allow.display().to_string();
    let root = d.join("src").display().to_string();
    let (code, out, _) = sc(&[root.as_str(), "--allow", a.as_str()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("PASS        Secret at") && out.contains("config.txt:2: AWS access key id, starts AKIA... (20 characters). Allowed in line 2 of the allow file: the id of a made-up test account"), "{out}");
    assert!(out.contains("other.txt:1:") && out.contains("Allowed in line 3 of the allow file: a value for the test double of the build system"), "{out}");
    // Only that line is allowed: the 11 others in the file still fail.
    assert!(out.contains("found: 11") && out.contains("allowed: 2"), "{out}");
    assert!(out.contains("FAIL        Secret at") && out.contains("config.txt:3: GitHub token"), "{out}");
    assert!(out.contains("Old allow line 4: src/old.txt:9 matches no finding"), "{out}");
    // Everything allowed, one old line left: told, exit 1.
    let two = put(&d, "two.txt", format!("{}\n", ["AK", "IA", V1].concat()).as_bytes());
    let allow2 = put(&d, "allow2.txt", b"two.txt | the id of a made-up test account\nnot-there.txt | an old file\n");
    let (code, out, _) = sc(&[two.to_str().unwrap(), "--allow", allow2.to_str().unwrap()]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("Old allow line 2: not-there.txt matches no finding") && out.contains("All 1 check PASS."), "{out}");
    // The json says that it was allowed.
    let (_, json, _) = sc(&[two.to_str().unwrap(), "--allow", allow2.to_str().unwrap(), "--json"]);
    assert!(json.contains("\"allowed\": true"), "{json}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn what_cannot_be_read_is_told_and_prevents_a_pass() {
    let d = dir();
    put(&d, "ok/fine.c", b"int main(void) { return 0; }\n");
    // A file over 16 MiB (a sparse file: nothing is written).
    let big = d.join("ok/big.bin");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(17 * 1024 * 1024).unwrap();
    drop(f);
    let root = d.join("ok").display().to_string();
    let (code, out, _) = sc(&[root.as_str()]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked File") && out.contains("big.bin. Is larger than 16 MiB and is not scanned"), "{out}");
    assert!(!out.contains("PASS        Secrets"), "no pass line with a file not scanned: {out}");
    std::fs::remove_file(&big).unwrap();
    // A link is not followed, and that is told.
    let outside = put(&d, "outside/secret.txt", format!("{}\n", ["AK", "IA", V1].concat()).as_bytes());
    std::os::unix::fs::symlink(&outside, d.join("ok/link.txt")).unwrap();
    let (code, out, _) = sc(&[root.as_str()]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked Link") && out.contains("link.txt. A link is not followed"), "{out}");
    // A file that cannot be read (skipped when the test runs as a user who can read everything).
    let hidden = put(&d, "ok/hidden.txt", b"nothing here\n");
    std::fs::remove_file(d.join("ok/link.txt")).unwrap();
    std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&hidden).is_err() {
        let (code, out, _) = sc(&[root.as_str()]);
        assert_eq!(code, Some(5), "{out}");
        assert!(out.contains("Not checked File") && out.contains("hidden.txt. Cannot be read"), "{out}");
        // A secret found in another file still fails: FAIL beats Not checked.
        put(&d, "ok/leak.txt", format!("{}\n", ["AK", "IA", V1].concat()).as_bytes());
        let (code, out, _) = sc(&[root.as_str()]);
        assert_eq!(code, Some(3), "{out}");
    }
    std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o644)).unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn binary_and_odd_files_are_read_for_the_shapes_and_git_is_left_out() {
    let d = dir();
    let aws = ["AK", "IA", V1].concat();
    // A binary file (a NUL byte first, and bytes that are not UTF-8) holds a key shape and an assignment.
    let mut bin = vec![0u8, 159, 146, 150, b'\n'];
    bin.extend_from_slice(format!("xx{aws}\n").as_bytes());
    bin.extend_from_slice(format!("{} = \"{V9}\"\n", ["to", "ken"].concat()).as_bytes());
    put(&d, "fw/image.bin", &bin);
    // Windows line ends keep the line numbers.
    put(&d, "fw/win.txt", format!("one\r\ntwo\r\n{} = \"{V9}\"\r\n", ["pass", "word"].concat()).as_bytes());
    // .git is left out and said; so is a folder named with --skip.
    put(&d, ".git/config", format!("{aws}\n").as_bytes());
    put(&d, "build/out.txt", format!("{aws}\n").as_bytes());
    let root = d.display().to_string();
    let (code, out, _) = sc(&[root.as_str(), "--skip", "build"]);
    assert_eq!(code, Some(3), "{out}");
    // xx before AKIA: a key shape inside a longer word is not a key.
    assert!(!out.contains("image.bin:2"), "a shape inside a longer word: {out}");
    assert!(!out.contains("image.bin:3"), "an assignment in a binary file is not read: {out}");
    assert!(out.contains("win.txt:3: long random-looking value assigned to a secret-looking name, starts D9ce... (32 characters)"), "{out}");
    assert!(out.contains("found: 1") && out.contains("folders left out:") && out.contains(".git") && out.contains("build"), "{out}");
    // Without xx the shape is found in the binary file.
    put(&d, "fw/image.bin", &[&bin[..5], format!("{aws}\n").as_bytes()].concat());
    let (code, out, _) = sc(&[root.as_str(), "--skip", "build"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("image.bin:2: AWS access key id, starts AKIA..."), "{out}");
    assert!(out.contains("found: 2"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn bad_input_is_refused_with_a_reason() {
    let d = dir();
    let f = put(&d, "a.txt", b"nothing\n").display().to_string();
    let e = d.join("empty");
    std::fs::create_dir_all(&e).unwrap();
    let e = e.display().to_string();
    let put_allow = |name: &str, text: &str| put(&d, name, text.as_bytes()).display().to_string();
    let a1 = put_allow("a1.txt", "a.txt\n");
    let a2 = put_allow("a2.txt", "a.txt |\n");
    let a3 = put_allow("a3.txt", "a.txt | one\na.txt | two\n");
    let a4 = put_allow("a4.txt", "| a reason\n");
    let a5 = put_allow("a5.txt", "a.txt | reason");
    let a6 = put_allow("a6.txt", "# only a comment\n");
    let empty_allow = put_allow("a7.txt", "");
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec![], "a file or a folder is needed"),
        (vec!["/no/such/path"], "cannot be read"),
        (vec![e.as_str()], "no file was found under the paths given"),
        (vec![f.as_str(), "--allow", "/no/such/allow"], "cannot be read"),
        (vec![f.as_str(), "--allow", a1.as_str()], "line 1: write PATH[:LINE] | REASON"),
        (vec![f.as_str(), "--allow", a2.as_str()], "line 1: an allowed secret needs its reason"),
        (vec![f.as_str(), "--allow", a3.as_str()], "line 2: the same place is in line 1 already"),
        (vec![f.as_str(), "--allow", a4.as_str()], "line 1: the path is empty"),
        (vec![f.as_str(), "--allow", a5.as_str()], "the last line has no line end"),
        (vec![f.as_str(), "--allow", a6.as_str()], "no line is written"),
        (vec![f.as_str(), "--allow", empty_allow.as_str()], "is empty"),
        (vec![f.as_str(), "--skip", "a/b"], "write the name of a folder"),
        (vec![f.as_str(), "--skip"], "--skip needs a value"),
        (vec![f.as_str(), "--wat"], "not an option of this command"),
        (vec![f.as_str(), "--allow", a1.as_str(), "--allow", a1.as_str()], "--allow is given twice"),
    ];
    for (args, why) in cases {
        let (code, out, err) = sc(&args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
        assert!(err.contains(why) && out.is_empty(), "{args:?}: {err}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The secret that firmware holds most often is short and a person made it up: the password of a network. It has no random look.
#[test]
fn a_short_password_written_in_the_code_is_found() {
    let d = dir();
    let name = ["WIFI_", "PASS", "WORD"].concat();
    let value = ["home", "net", "42"].concat();
    put(&d, "wifi.h", format!("#define WIFI_SSID \"house\"\n#define {name} \"{value}\"\nconst char *wifi_{} = \"{value}\";\n", ["pass", "wd"].concat()).as_bytes());
    let (code, out, _) = sc(&[d.to_str().unwrap()]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("wifi.h:2") && out.contains("wifi.h:3") && !out.contains(&value), "{out}");
    // Not a value: empty, a placeholder, a text with spaces, a name of the setting itself, a comparison, a value from elsewhere.
    let e = dir();
    let p = ["pass", "word"].concat();
    put(&e, "ok.c", format!("char {p}[] = \"\";\nx.{p} = \"your_{p}\";\nlabel_{p} = \"Type the {p} here\";\nkey_{p} = \"{p}\";\nif ({p} == \"{value}\") {{}}\n{p} = getenv(\"WIFI\");\n#define {name}_LEN 64\n").as_bytes());
    let (code, out, _) = sc(&[e.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{out}");
    let _ = (std::fs::remove_dir_all(&d), std::fs::remove_dir_all(&e));
}

/// A text saved as UTF-16 (some Windows editors) has a NUL in every second byte. It is read as text, not taken for a binary file.
#[test]
fn a_utf16_file_is_read_as_text() {
    let d = dir();
    let (text, values) = made_up();
    let mut le = vec![0xFF, 0xFE];
    text.encode_utf16().for_each(|u| le.extend(u.to_le_bytes()));
    put(&d, "le.txt", &le);
    let mut be = vec![0xFE, 0xFF];
    text.encode_utf16().for_each(|u| be.extend(u.to_be_bytes()));
    put(&d, "be.txt", &be);
    let (code, out, _) = sc(&[d.to_str().unwrap()]);
    assert_eq!(code, Some(3), "{out}");
    assert_eq!(out.matches("FAIL        Secret at").count(), 2 * values.len(), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}
