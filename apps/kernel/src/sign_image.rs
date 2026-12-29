//! Sign the release image (row 126) for MCUboot with an Ed25519 key of your own: `kernel-cli sign-image IMAGE.bin --key
//! KEY.pem --version 1.2.3+4 --header-size 0x200 [--pad-header] [--slot-size BYTES] --out SIGNED.bin`, and hold a signed
//! image against the public key that the boot loader has: `kernel-cli signed-check SIGNED.bin --public PUB.pem`.
//!
//! The layout is MCUboot's (docs/design.md, "Image format"): a header of 32 bytes (magic 0x96f3b83d) at the start of
//! `--header-size` bytes, the program, then a list of records (magic 0x6907): SHA-256 (0x10) over header and program, the
//! SHA-256 of the public key as the boot loader has it (0x01), and the Ed25519 signature of that SHA-256 (0x24).
//!
//! The key is a PEM file as `imgtool keygen -t ed25519` or `openssl genpkey -algorithm ed25519` writes it, without a
//! password. It is read, never copied, printed or sent. What was signed is read back and checked before the file is written.
//! Other keys (RSA, ECDSA), other hashes, encrypted images, protected records and dependencies are not written. When an image
//! to check has them, a key or a hash of another kind and an encrypted program are Not checked; protected records are counted
//! in the hash, as MCUboot does, and what they ask for is not looked at.

use std::ops::Range;
use std::path::Path;

use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::field::{self, Line, Out, answer, verdict};

pub const SIGN_USAGE: &str = "kernel-cli sign-image IMAGE.bin --key KEY.pem --version MAJOR.MINOR.REVISION[+BUILD] --header-size BYTES [--pad-header] [--slot-size BYTES] --out SIGNED.bin\n\n  --key          an Ed25519 private key (PEM, no password)\n  --header-size  the room for the header, as the program was linked (0x200 is common)\n  --pad-header   the image has no room at its start yet: put it there\n  --slot-size    refuse an image that does not fit the slot\n\nExit 0 signed and read back, 2 refused (nothing is written).";
pub const CHECK_USAGE: &str = "kernel-cli signed-check SIGNED.bin --public PUB.pem [--json]\n\nExit 0 the hash and the signature are right, 3 one is wrong or missing, 5 something is not checked, 2 bad input.";

const MAGIC: u32 = 0x96f3_b83d;
const HEAD: usize = 32;
const INFO: u16 = 0x6907;
const PROTECTED: u16 = 0x6908;
/// The public key in the form (SubjectPublicKeyInfo) in which MCUboot keeps and hashes it: this, then its 32 bytes.
const PUBLIC: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];
/// The private key as PKCS#8: this, then the 32 bytes of the seed.
const PRIVATE: [u8; 16] = [0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];

pub(crate) fn base64(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut bits, mut n) = (vec![], 0u32, 0u32);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6 | u32::from(v)) & 0xff_ffff;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n & 0xff) as u8);
        }
    }
    Some(out)
}

/// The bytes of the block with this name in a PEM file. No word of the file is ever in an error.
pub(crate) fn pem(path: &str, name: &str) -> Result<Vec<u8>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let body = text.split_once(&format!("-----BEGIN {name}-----")).and_then(|(_, r)| r.split_once(&format!("-----END {name}-----"))).map(|(b, _)| b).ok_or_else(|| format!("{path} has no \"{name}\" block. A key with a password is not read"))?;
    base64(body).ok_or_else(|| format!("{path} is not in the usual form of a key"))
}

/// The 32 bytes of a key in a PEM file whose block has this name and begins with `head`.
fn key(path: &str, name: &str, head: &[u8]) -> Result<[u8; 32], String> {
    Some(pem(path, name)?).and_then(|b| b.strip_prefix(head).and_then(|k| <[u8; 32]>::try_from(k).ok())).ok_or_else(|| format!("{path} is not an Ed25519 key in the usual form"))
}

pub(crate) fn public_key(path: &str) -> Result<VerifyingKey, String> {
    VerifyingKey::from_bytes(&key(path, "PUBLIC KEY", &PUBLIC)?).map_err(|_| format!("{path} is not a point of Ed25519"))
}

fn key_hash(k: &VerifyingKey) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(PUBLIC);
    h.update(k.to_bytes());
    h.finalize().into()
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A signed image as it lies in a file: its header, where the program is, and its records.
pub(crate) struct Signed {
    pub version: String,
    pub flags: u32,
    pub program: Range<usize>,
    /// Each with its number and its bytes. Protected ones are counted in the hash too.
    pub records: Vec<(u16, Vec<u8>)>,
    pub protected: Range<usize>,
}

pub(crate) fn read(b: &[u8]) -> Result<Signed, String> {
    let cut = "the image ends too early: it is cut off or damaged";
    if u32_at(b, 0) != Some(MAGIC) {
        return Err("it has no MCUboot header at its start: it is not signed for MCUboot".into());
    }
    let (Some(size), Some(guard), Some(body), Some(flags)) = (u16_at(b, 8), u16_at(b, 10), u32_at(b, 12), u32_at(b, 16)) else { return Err(cut.into()) };
    let (Some(v), Some(revision), Some(build)) = (b.get(20..22), u16_at(b, 22), u32_at(b, 24)) else { return Err(cut.into()) };
    let start = usize::from(size);
    let end = start.checked_add(body as usize).filter(|e| start >= HEAD && *e <= b.len()).ok_or(cut)?;
    let mut records = vec![];
    let mut at = end;
    let mut protected = end..end;
    for magic in [PROTECTED, INFO] {
        if magic == PROTECTED && guard == 0 {
            continue;
        }
        if u16_at(b, at) != Some(magic) {
            return Err("there is no list of records behind the program: it is not signed".into());
        }
        let stop = u16_at(b, at + 2).map(|n| at + usize::from(n)).filter(|e| *e <= b.len() && *e >= at + 4).ok_or(cut)?;
        if magic == PROTECTED {
            if stop - at != usize::from(guard) {
                return Err("the protected records are not as long as the header says".into());
            }
            protected = at..stop;
        }
        at += 4;
        while at < stop {
            let (Some(kind), Some(len)) = (u16_at(b, at), u16_at(b, at + 2)) else { return Err(cut.into()) };
            let bytes = b.get(at + 4..at + 4 + usize::from(len)).filter(|_| at + 4 + usize::from(len) <= stop).ok_or(cut)?;
            records.push((kind, bytes.to_vec()));
            at += 4 + usize::from(len);
        }
    }
    Ok(Signed { version: format!("{}.{}.{revision}+{build}", v[0], v[1]), flags, program: start..end, records, protected })
}

/// The hash and the signature of an image, each a line. `plain` is the program before it was encrypted: the hash of an
/// encrypted image is over that.
pub(crate) fn judge(b: &[u8], s: &Signed, public: &VerifyingKey, plain: Option<&[u8]>) -> Vec<Line> {
    let held = |what: &str, ok: bool, found: &str| Line::new(verdict(what, None, found.to_string(), None, None, "", answer(ok)), "");
    let one = |kind: u16| {
        let mut all = s.records.iter().filter(|r| r.0 == kind).map(|r| r.1.as_slice());
        all.next().filter(|_| all.next().is_none())
    };
    let mut h = Sha256::new();
    h.update(&b[..s.program.start]);
    h.update(plain.unwrap_or(&b[s.program.clone()]));
    h.update(&b[s.protected.clone()]);
    let sum: [u8; 32] = h.finalize().into();
    let has = |kinds: &[u16]| s.records.iter().any(|r| kinds.contains(&r.0));
    let mut lines = vec![match one(0x10) {
        Some(x) if x == sum => held("SHA-256 of the image", true, "the one in its records"),
        Some(_) => held("SHA-256 of the image", false, "another than in its records: the image was changed after it was signed"),
        None if !has(&[0x10]) && has(&[0x11, 0x12]) => Line::open("SHA-256 of the image", "its records have a SHA-384 or SHA-512, which is not checked here"),
        None => held("SHA-256 of the image", false, "its records have none, or more than one"),
    }];
    match one(0x01) {
        Some(x) if x == key_hash(public) => lines.push(held("Key", true, "signed for this public key")),
        Some(_) => lines.push(held("Key", false, "signed with another key: a boot loader with this public key refuses it")),
        None => lines.push(Line::open("Key", "the records do not name the key")),
    }
    let signature = one(0x24).and_then(|x| <[u8; 64]>::try_from(x).ok()).map(|x| Signature::from_bytes(&x));
    lines.push(match signature {
        Some(_) if !has(&[0x10]) && has(&[0x11, 0x12]) => Line::open("Signature", "it is over a hash that is not checked here"),
        Some(_) if has(&[0x25]) => Line::open("Signature", "it is over the image itself and not over its hash, which is not checked here"),
        // Over the hash that was worked out here, so a right signature of another image does not count.
        Some(x) => match public.verify_strict(&sum, &x) {
            Ok(()) => held("Signature", true, "Ed25519, right for this image and this key"),
            Err(_) => held("Signature", false, "Ed25519, not right for this image and this key"),
        },
        None if !has(&[0x24]) && has(&[0x20, 0x21, 0x22, 0x23]) => Line::open("Signature", "it is an RSA or ECDSA signature, which is not checked here"),
        None => held("Signature", false, "the image has none, or more than one"),
    });
    lines
}

fn number(s: &str) -> Option<usize> {
    s.strip_prefix("0x").map_or_else(|| s.parse().ok(), |h| usize::from_str_radix(h, 16).ok())
}

fn version(s: &str) -> Option<[u8; 8]> {
    let (v, build) = s.split_once('+').unwrap_or((s, "0"));
    let p: Vec<&str> = v.split('.').collect();
    let [major, minor, revision] = p[..] else { return None };
    let mut out = [0u8; 8];
    out[0] = major.parse().ok()?;
    out[1] = minor.parse().ok()?;
    out[2..4].copy_from_slice(&revision.parse::<u16>().ok()?.to_le_bytes());
    out[4..].copy_from_slice(&build.parse::<u32>().ok()?.to_le_bytes());
    Some(out)
}

pub fn sign_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(sign(args))
}

fn sign(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["key", "version", "header-size", "slot-size", "out"], &["pad-header"], SIGN_USAGE)?;
    let path = &o.files(1, SIGN_USAGE)?[0];
    let said = o.need("version", SIGN_USAGE)?;
    let ver = version(said).ok_or("--version is MAJOR.MINOR.REVISION, with +BUILD if you count builds")?;
    let room = number(o.need("header-size", SIGN_USAGE)?).filter(|n| (HEAD..=0x8000).contains(n)).ok_or("--header-size is 32 to 32768")?;
    let out = o.need("out", SIGN_USAGE)?;
    let given = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if given.starts_with(b"\x7fELF") {
        return Err(format!("{path} is an ELF: make the .bin of it first (objcopy -O binary)"));
    }
    if u32_at(&given, 0) == Some(MAGIC) {
        return Err(format!("{path} has an MCUboot header already: sign the image as it was built"));
    }
    let program = if o.flag("pad-header") {
        &given[..]
    } else {
        let start = given.get(..room).ok_or("the image is shorter than --header-size")?;
        // The header goes over these bytes. A program that begins here was linked without room for it.
        if !start.iter().all(|b| *b == 0) && !start.iter().all(|b| *b == 0xff) {
            return Err(format!("the first {room} bytes of {path} are not empty: the program was linked without room for the header. Link it with that room, or use --pad-header if the slot begins {room} bytes before the program"));
        }
        &given[room..]
    };
    if program.is_empty() {
        return Err("the image has no program behind the header".into());
    }
    let size = u32::try_from(program.len()).map_err(|_| "the image is larger than 4 GiB")?;
    let signer = SigningKey::from_bytes(&key(o.need("key", SIGN_USAGE)?, "PRIVATE KEY", &PRIVATE)?);
    let public = signer.verifying_key();
    let mut b = vec![0u8; room];
    b[..4].copy_from_slice(&MAGIC.to_le_bytes());
    b[8..10].copy_from_slice(&(room as u16).to_le_bytes());
    b[12..16].copy_from_slice(&size.to_le_bytes());
    b[20..28].copy_from_slice(&ver);
    b.extend_from_slice(program);
    let sum: [u8; 32] = Sha256::digest(&b).into();
    let signature = signer.sign(&sum).to_bytes();
    let named = key_hash(&public);
    let records: [(u16, &[u8]); 3] = [(0x10, &sum), (0x01, &named), (0x24, &signature)];
    let total = 4 + records.iter().map(|r| 4 + r.1.len()).sum::<usize>();
    b.extend_from_slice(&INFO.to_le_bytes());
    b.extend_from_slice(&(total as u16).to_le_bytes());
    for (kind, bytes) in records {
        b.extend_from_slice(&kind.to_le_bytes());
        b.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        b.extend_from_slice(bytes);
    }
    if let Some(slot) = o.one("slot-size")? {
        let slot = number(slot).ok_or("--slot-size is a number of bytes")?;
        if b.len() > slot {
            return Err(format!("the signed image has {} bytes and the slot {slot}: nothing was written", b.len()));
        }
    }
    let back = read(&b)?;
    if !judge(&b, &back, &public, None).iter().all(|l| l.v.answer == quarter_report::Answer::Held) {
        return Err("what was signed did not pass its own check: nothing was written".into());
    }
    crate::sheet::write_new(Path::new(out), &b)?;
    Ok((format!("Signed {} as version {}, {} bytes, in {out}.\nSHA-256 of the file: {}\nThe signature was read back and is right. MCUboot also needs room at the end of the slot for its own notes: see its size of the trailer.\n", field::name_of(path), back.version, b.len(), quarter_report::sha256(&b)), 0))
}

pub fn check_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(check(args))
}

fn check(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["public"], &["json"], CHECK_USAGE)?;
    let path = &o.files(1, CHECK_USAGE)?[0];
    let public = public_key(o.need("public", CHECK_USAGE)?)?;
    let b = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let mut facts = vec![];
    let lines = match read(&b) {
        Err(e) => vec![Line::new(verdict("Signed image", None, e, None, None, "", answer(false)), "")],
        Ok(s) => {
            facts.push(("version".to_string(), s.version.clone()));
            facts.push(("program".to_string(), format!("{} bytes", s.program.len())));
            if s.flags & 0x0c != 0 { vec![Line::open("Signed image", "it is encrypted: its hash is over the program before that, which kernel-cli secure-image --plain takes")] } else { judge(&b, &s, &public, None) }
        }
    };
    let out = Out { title: "Signed image for MCUboot".into(), head: vec![], facts, lines, notes: vec!["whether the boot loader on the chip has this public key, and refuses an unsigned image, is not seen from here".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}
