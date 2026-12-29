//! Secure boot, encryption and debug lock of the final image (row 135): `kernel-cli secure-image SIGNED.bin --public PUB.pem
//! --plain APP.bin --option-bytes DUMP.bin --option-base ADDRESS --lock "ADDRESS == VALUE" [--lock ...]`.
//!
//! For images of MCUboot:
//! - Secure boot: the hash and the Ed25519 signature are right for the public key that the boot loader has (as `signed-check`).
//!   Whether the chip refuses an unsigned image is what `--lock` lines about its boot settings say.
//! - Encryption: the header says encrypted, there is one record with the wrapped key, and the program in the image is not the
//!   plain one: `--plain` is the image before it was signed, and no block of 16 bytes stands in both at the same place, but
//!   for the chance of a random one. The hash is over the plain program, so this also shows that it is that program. An
//!   image that is meant to go out plain is said to be so with `--not-encrypted`, and is then held to that.
//! - Debug lock: each `--lock` line is one byte or word of the option bytes or fuses as they were read out of the chip
//!   (`DUMP.bin`, which begins at `--option-base`), with `==` or `!=` a value, and with `& MASK` before it for single bits.
//!   Addresses and values come from the chip's manual: Kernel knows no chip's lock.
//!
//! For app images of ESP-IDF (`esp_image`), which are known by their first byte:
//! - Secure boot: the RSA-3072 signature of Secure Boot V2 is right for the image and the public key, and the hash of that key
//!   stands in the fuses that were read out of the chip (`--option-bytes`).
//! - Flash encryption: `--flash-dump` is what was read out of the flash at the place of the app.
//! - Debug lock: `--lock` lines, as above, on the fuses.
//!
//! What is not given is Not checked. The dump says what the chip had when it was read, not what it has now.

use ed25519_dalek::VerifyingKey;

use crate::esp_image;
use crate::field::{self, Line, Out, answer, verdict};
use crate::sign_image;

pub const USAGE: &str = "kernel-cli secure-image SIGNED.bin --public PUB.pem [--plain APP.bin | --not-encrypted] [--option-bytes DUMP.bin --option-base ADDRESS --lock \"ADDRESS [& MASK] ==|!= VALUE\" ...] [--json]\nkernel-cli secure-image ESP-APP-SIGNED.bin --public PUB.pem [--flash-dump READ.bin] [--not-encrypted] [--option-bytes FUSES.bin --option-base ADDRESS --lock ...]\n\n  --plain         the program before it was signed and encrypted, with its room for the header\n  --not-encrypted the image goes out plain, on purpose\n  --option-bytes  the option bytes or fuses, read out of the chip\n  --flash-dump    for ESP-IDF: what the flash has at the place of the app, read out of the chip\n  --lock          a rule from the chip's manual, such as \"0x1FFFC001 != 0xAA\"; u32 before the address reads 4 bytes, low byte first\n\nExit 0 all hold, 3 one does not, 5 something is not checked, 2 bad input.";

struct Lock {
    text: String,
    wide: bool,
    at: u64,
    mask: u32,
    equal: bool,
    value: u32,
}

fn number(s: &str) -> Option<u64> {
    s.strip_prefix("0x").map_or_else(|| s.parse().ok(), |h| u64::from_str_radix(h, 16).ok())
}

fn lock(text: &str) -> Result<Lock, String> {
    let bad = || format!("--lock \"{text}\": write ADDRESS == VALUE, ADDRESS != VALUE or ADDRESS & MASK == VALUE, with u32 in front for 4 bytes");
    let mut w: Vec<&str> = text.split_whitespace().collect();
    let wide = w.first() == Some(&"u32");
    if wide {
        w.remove(0);
    }
    let (at, mask, sign, value) = match w.as_slice() {
        [a, s, v] => (*a, None, *s, *v),
        [a, "&", m, s, v] => (*a, Some(*m), *s, *v),
        _ => return Err(bad()),
    };
    let most = if wide { u64::from(u32::MAX) } else { 0xff };
    let small = |s: &str| number(s).filter(|n| *n <= most).map(|n| n as u32);
    let mask = match mask {
        None => most as u32,
        Some(m) => small(m).filter(|m| *m != 0).ok_or_else(bad)?,
    };
    let value = small(value).ok_or_else(bad)?;
    if value & !mask != 0 {
        return Err(format!("--lock \"{text}\": the value has bits that the mask leaves out, so it could never be equal"));
    }
    let equal = match sign {
        "==" => true,
        "!=" => false,
        _ => return Err(bad()),
    };
    Ok(Lock { text: text.to_string(), wide, at: number(at).ok_or_else(bad)?, mask, equal, value })
}

/// How many blocks of 16 bytes are the same at the same place, without those that are one byte over and over in the plain
/// program (padding), and how many were compared.
fn same_blocks(a: &[u8], plain: &[u8]) -> (usize, usize) {
    let real: Vec<_> = a.chunks_exact(16).zip(plain.chunks_exact(16)).filter(|(_, p)| p.iter().any(|b| *b != p[0])).collect();
    (real.iter().filter(|(x, p)| x == p).count(), real.len())
}

fn held(what: &str, ok: bool, found: String) -> Line {
    Line::new(verdict(what, None, found, None, None, "", answer(ok)), "")
}

/// The answers about the signature and the encryption of an image of MCUboot.
fn mcuboot(b: &[u8], public: &VerifyingKey, plain: Option<&[u8]>, meant_plain: bool, facts: &mut Vec<(String, String)>, lines: &mut Vec<Line>) {
    match sign_image::read(b) {
        Err(e) => lines.push(held("Secure boot", false, e)),
        Ok(s) => {
            facts.push(("version".into(), s.version.clone()));
            let encrypted = s.flags & 0x0c != 0;
            // The program behind the room for the header, as long as the one in the image.
            // imgtool fills a program up to whole blocks of 16 bytes with zeros before it encrypts. The hash holds the result.
            let filled = plain.filter(|p| p.len() > s.program.start && p.len() <= s.program.end && (p.len() == s.program.end || encrypted && s.program.end - p.len() < 16 && s.program.len() % 16 == 0)).map(|p| {
                let mut p = p.to_vec();
                p.resize(s.program.end, 0);
                p
            });
            let inner = filled.as_deref().and_then(|p| p.get(s.program.clone()));
            if encrypted && inner.is_none() {
                lines.push(Line::open("Secure boot", if plain.is_some() { "--plain is not as long as the program in the image, so it is another one" } else { "the image is encrypted and its hash is over the plain program: give --plain" }));
            } else {
                lines.extend(sign_image::judge(b, &s, public, inner.filter(|_| encrypted)));
            }
            let keys = s.records.iter().filter(|r| (0x30..=0x34).contains(&r.0)).count();
            match (encrypted, meant_plain, inner) {
                (false, true, _) => lines.push(held("Encryption", true, "none, as you say it is meant".into())),
                (true, true, _) => lines.push(held("Encryption", false, "the header says encrypted, and you say that it is not".into())),
                (false, false, _) => lines.push(held("Encryption", false, "the image is not encrypted: anybody who has it can read the program".into())),
                (true, false, _) if keys != 1 => lines.push(held("Encryption", false, format!("the header says encrypted, and there are {keys} records with a key"))),
                (true, false, None) => lines.push(Line::open("Encryption", "the header says so; give the right --plain to see that the program is not in it as it was")),
                (true, false, Some(p)) => {
                    let (same, all) = same_blocks(&b[s.program.clone()], p);
                    lines.push(match all {
                        0 => Line::open("Encryption", "the program is too short or only padding, so nothing could be compared"),
                        _ => held("Encryption", same == 0, format!("{same} of {all} blocks of 16 bytes are still as in the plain program")),
                    });
                }
            }
        }
    }
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["public", "plain", "option-bytes", "option-base", "lock", "flash-dump"], &["not-encrypted", "json"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let load = |p: &str| std::fs::read(p).map_err(|e| format!("{p}: {e}"));
    let public = o.need("public", USAGE)?;
    let b = load(path)?;
    let esp = b.first() == Some(&esp_image::MAGIC);
    if esp && o.one("plain")?.is_some() || !esp && o.one("flash-dump")?.is_some() {
        return Err("--plain is for an image of MCUboot, and --flash-dump for one of ESP-IDF".into());
    }
    let plain = o.one("plain")?.map(load).transpose()?;
    if plain.is_some() && o.flag("not-encrypted") {
        return Err("--plain and --not-encrypted do not go together".into());
    }
    let locks = o.many("lock").into_iter().map(lock).collect::<Result<Vec<_>, _>>()?;
    let dump = match (o.one("option-bytes")?, o.one("option-base")?) {
        (None, None) => None,
        (Some(d), Some(a)) => Some((load(d)?, number(a).ok_or("--option-base is an address, such as 0x1FFFC000")?)),
        _ => return Err("--option-bytes and --option-base go together".into()),
    };
    let mut lines = vec![];
    let mut facts = vec![("SHA-256 of the file".to_string(), quarter_report::sha256(&b))];
    if esp {
        let flash = o.one("flash-dump")?.map(load).transpose()?;
        lines.extend(esp_image::secure_boot(&b, public, dump.as_ref().map(|d| d.0.as_slice()))?);
        lines.push(esp_image::flash(&b, flash.as_deref(), o.flag("not-encrypted")));
    } else {
        mcuboot(&b, &sign_image::public_key(public)?, plain.as_deref(), o.flag("not-encrypted"), &mut facts, &mut lines);
    }
    if locks.is_empty() {
        lines.push(Line::open("Debug lock", "no --lock rule from the chip's manual was given"));
    }
    for l in &locks {
        let what = format!("Lock {}", l.text);
        let size = if l.wide { 4 } else { 1 };
        let Some((bytes, base)) = &dump else {
            lines.push(Line::open(&what, "no --option-bytes: the lock is in the chip, not in the image"));
            continue;
        };
        let found = l.at.checked_sub(*base).and_then(|at| usize::try_from(at).ok()).and_then(|at| bytes.get(at..at.checked_add(size)?));
        lines.push(match found {
            None => Line::open(&what, format!("the address is not in the dump, which has {} bytes from 0x{base:X}", bytes.len())),
            Some(x) => {
                let v = x.iter().rev().fold(0u32, |n, b| n << 8 | u32::from(*b));
                held(&what, (v & l.mask == l.value) == l.equal, format!("the chip has 0x{v:0width$X}", width = 2 * size))
            }
        });
    }
    let out = Out { title: "Secure boot, encryption and debug lock".into(), head: vec![], facts, lines, notes: vec!["the option bytes are those of one chip when it was read; the lock rules are yours, from the manual of the chip".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}
