//! A signed app image of ESP-IDF (row 135): Secure Boot V2 with RSA-3072, and what the flash of the chip holds of it.
//!
//! `espsecure.py sign_data` fills an app up to whole sectors of 4096 bytes and puts one sector with up to three signature
//! blocks behind it. A block has the SHA-256 of all that stands before that sector, the public key (little end first, with two
//! numbers that the ROM of the chip calculates with), an RSA-PSS signature of that hash with a salt of 32 bytes, and a CRC-32
//! (https://docs.espressif.com/projects/esp-idf/en/stable/esp32s3/security/secure-boot-v2.html). The chip keeps the SHA-256
//! of the public key in its fuses. Blocks of ECDSA, and Secure Boot V1, are not read.
//!
//! Flash encryption happens in the chip and is not to be seen in the image: only what is read back out of the flash shows it.

use sha2::{Digest, Sha256};

use crate::field::{Line, answer, verdict};
use crate::sign_image;

pub(crate) const MAGIC: u8 = 0xe9;
const SECTOR: usize = 4096;
const BLOCK: usize = 1216;
/// Bytes of the modulus, and its words of 32 bits.
const SIZE: usize = 384;
const WORDS: usize = SIZE / 4;
/// An RSA-3072 key with the exponent 65537 as SubjectPublicKeyInfo: this, the modulus, and `TAIL`.
const HEAD: [u8; 33] = [0x30, 0x82, 0x01, 0xa2, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00, 0x03, 0x82, 0x01, 0x8f, 0x00, 0x30, 0x82, 0x01, 0x8a, 0x02, 0x82, 0x01, 0x81, 0x00];
const TAIL: [u8; 5] = [0x02, 0x03, 0x01, 0x00, 0x01];

/// A number of 3072 bits, the lowest word first.
type Big = [u32; WORDS];

fn big(little: &[u8]) -> Big {
    let mut out = [0u32; WORDS];
    for (w, b) in out.iter_mut().zip(little.chunks_exact(4)) {
        *w = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    }
    out
}

fn below(a: &Big, b: &Big) -> bool {
    a.iter().rev().zip(b.iter().rev()).find(|(x, y)| x != y).is_some_and(|(x, y)| x < y)
}

/// a + b, less n when it is not below n. Both are below n.
fn add(a: &Big, b: &Big, n: &Big) -> Big {
    let mut out = [0u32; WORDS];
    let mut carry = 0u64;
    for i in 0..WORDS {
        let v = u64::from(a[i]) + u64::from(b[i]) + carry;
        out[i] = v as u32;
        carry = v >> 32;
    }
    if carry == 0 && below(&out, n) {
        return out;
    }
    let mut borrow = 0i64;
    for i in 0..WORDS {
        let v = i64::from(out[i]) - i64::from(n[i]) + borrow;
        out[i] = v as u32;
        borrow = v >> 32;
    }
    out
}

fn multiply(a: &Big, b: &Big, n: &Big) -> Big {
    let mut out = [0u32; WORDS];
    for word in b.iter().rev() {
        for bit in (0..32).rev() {
            out = add(&out, &out, n);
            if word >> bit & 1 == 1 {
                out = add(&out, a, n);
            }
        }
    }
    out
}

/// The signature to the power of 65537, the highest byte first.
fn open(signature: &Big, n: &Big) -> Vec<u8> {
    let mut v = *signature;
    for _ in 0..16 {
        v = multiply(&v, &v, n);
    }
    v = multiply(&v, signature, n);
    v.iter().rev().flat_map(|w| w.to_be_bytes()).collect()
}

/// EMSA-PSS of RFC 8017 (9.1.2), with SHA-256 and a salt of 32 bytes, over a hash.
fn pss(em: &[u8], hash: &[u8]) -> bool {
    let (masked, rest) = em.split_at(SIZE - 33);
    let (h, last) = rest.split_at(32);
    if last != [0xbc] || masked[0] & 0x80 != 0 {
        return false;
    }
    let mask = (0u32..).flat_map(|i| Sha256::digest([h, &i.to_be_bytes()[..]].concat()).to_vec());
    let mut db: Vec<u8> = masked.iter().zip(mask).map(|(a, b)| a ^ b).collect();
    db[0] &= 0x7f;
    let (zeros, salt) = db.split_at(db.len() - 32);
    let (one, zeros) = (zeros[zeros.len() - 1], &zeros[..zeros.len() - 1]);
    one == 1 && zeros.iter().all(|b| *b == 0) && Sha256::digest([&[0u8; 8][..], hash, salt].concat()).as_slice() == h
}

/// The modulus of a public key in a PEM file, the lowest byte first.
fn modulus(path: &str) -> Result<Vec<u8>, String> {
    let der = sign_image::pem(path, "PUBLIC KEY")?;
    let n = der.strip_prefix(&HEAD[..]).and_then(|d| d.strip_suffix(&TAIL[..])).filter(|n| n.len() == SIZE).ok_or_else(|| format!("{path} is not a public RSA key of 3072 bits with the exponent 65537"))?;
    Ok(n.iter().rev().copied().collect())
}

/// Whether one block is a right signature of the hash. The error says what is wrong with it.
fn block(b: &[u8], hash: &[u8]) -> Result<(), String> {
    let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    let mut crc = flate2::Crc::new();
    crc.update(&b[..1196]);
    if crc.sum() != word(1196) {
        return Err("its CRC is wrong: the block is damaged".into());
    }
    if b[4..36] != *hash {
        return Err("it is for another image: the hash in it is not the one of this file".into());
    }
    let (n, signature) = (big(&b[36..36 + SIZE]), big(&b[812..812 + SIZE]));
    if word(420) != 65537 || n[WORDS - 1] >> 31 == 0 || n[0] & 1 == 0 || !below(&signature, &n) {
        return Err("its key is no RSA key of 3072 bits with the exponent 65537".into());
    }
    if !pss(&open(&signature, &n), hash) {
        return Err("the signature in it was not made with its key".into());
    }
    // The ROM calculates with 2^6144 mod n and -1/n mod 2^32: with wrong ones the chip refuses a right signature.
    let mut r = [0u32; WORDS];
    r[0] = 1;
    for _ in 0..16 * SIZE {
        r = add(&r, &r, &n);
    }
    if big(&b[424..424 + SIZE]) != r || n[0].wrapping_mul(word(808)) != u32::MAX {
        return Err("the numbers for the ROM of the chip are wrong in it, so the chip refuses it".into());
    }
    Ok(())
}

fn held(what: &str, ok: bool, found: String) -> Line {
    Line::new(verdict(what, None, found, None, None, "", answer(ok)), "")
}

/// The answers about the signature. `fuses` is a dump out of the chip, in which the hash of the key has to stand.
pub(crate) fn secure_boot(b: &[u8], public: &str, fuses: Option<&[u8]>) -> Result<Vec<Line>, String> {
    const WHAT: &str = "Secure boot";
    let mine = modulus(public)?;
    if b.len() < 2 * SECTOR || !b.len().is_multiple_of(SECTOR) || b[b.len() - SECTOR] != 0xe7 {
        return Ok(vec![held(WHAT, false, "the image has no sector with signatures at its end: it is not signed for Secure Boot V2, or it is cut off".into())]);
    }
    let (image, sector) = b.split_at(b.len() - SECTOR);
    let hash = Sha256::digest(image);
    let blocks: Vec<&[u8]> = sector.chunks_exact(BLOCK).take(3).take_while(|b| b[0] == 0xe7).collect();
    if let Some(other) = blocks.iter().find(|b| b[1] != 2) {
        return Ok(vec![Line::open(WHAT, format!("a signature block has version {}: only version 2 (RSA-3072) is read, not ECDSA", other[1]))]);
    }
    let Some(own) = blocks.iter().find(|b| b[36..36 + SIZE] == mine[..]) else {
        return Ok(vec![held(WHAT, false, format!("it has {} signature(s), and none is of this key", blocks.len()))]);
    };
    if let Err(e) = block(own, &hash) {
        return Ok(vec![held(WHAT, false, e)]);
    }
    let digest = Sha256::digest(&own[36..812]);
    let name: String = digest.iter().map(|x| format!("{x:02x}")).collect();
    let mut out = vec![held(WHAT, true, format!("the signature is right for this image and this key; the hash of the key, for the fuses, is {name}"))];
    out.push(match fuses {
        None => Line::open("Key in the chip", "no --option-bytes: whether the fuses have the hash of this key is not known"),
        Some(f) => match f.windows(32).position(|w| w == digest.as_slice()) {
            Some(at) => held("Key in the chip", true, format!("the fuses have the hash of this key, {at} bytes from the start of the dump")),
            None => held("Key in the chip", false, "the hash of this key is not in the dump of the fuses: the chip trusts another key, or none".into()),
        },
    });
    Ok(out)
}

/// The answer about flash encryption, from what was read out of the flash at the place of the app.
pub(crate) fn flash(b: &[u8], dump: Option<&[u8]>, meant_plain: bool) -> Line {
    const WHAT: &str = "Flash encryption";
    let Some(dump) = dump else { return Line::open(WHAT, "it is done in the chip and not in the image: give --flash-dump, read out of the flash at the place of the app") };
    if dump.len() < b.len() {
        return Line::open(WHAT, format!("the dump has {} bytes, and the image has {}: read all of it", dump.len(), b.len()));
    }
    let dump = &dump[..b.len()];
    if dump == b {
        return held(WHAT, meant_plain, if meant_plain { "none, as you say it is meant: the flash has the image as it is".into() } else { "the flash has the image as it is: anybody who reads the flash has the program".into() });
    }
    if meant_plain {
        return held(WHAT, false, "you say that it is not encrypted, and the flash has something else than this image".into());
    }
    let same = b.chunks_exact(16).zip(dump.chunks_exact(16)).filter(|(x, y)| x == y).count();
    // The place goes into the encryption, so two equal blocks of 16 bytes come out as different ones. In a program that is not
    // encrypted, or in flash that was erased, there are always equal ones.
    let mut blocks: Vec<&[u8]> = dump.chunks_exact(16).collect();
    let all = blocks.len();
    blocks.sort_unstable();
    blocks.dedup();
    let twice = all - blocks.len();
    if same > 0 {
        held(WHAT, false, format!("{same} of {all} blocks of 16 bytes are in the flash as they are in the image"))
    } else if twice > 0 {
        held(WHAT, false, format!("the flash is not encrypted there: {twice} of {all} blocks of 16 bytes stand in it more than once. It has another program, or none"))
    } else {
        Line::new(verdict(WHAT, None, format!("none of the {all} blocks of 16 bytes is in the flash as in the image, and none stands there twice"), None, None, "", answer(true)), "that it is this program under the encryption is not to be seen without the key of the chip")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_wrap_at_the_modulus() {
        // n = 2^3072 - 5: twice its half and one more, and a product that goes over it.
        let mut n = [u32::MAX; WORDS];
        n[0] = u32::MAX - 4;
        let small = |v: u32| {
            let mut b = [0u32; WORDS];
            b[0] = v;
            b
        };
        let mut last = n;
        last[0] -= 1;
        assert_eq!((add(&last, &small(1), &n), add(&last, &small(3), &n), add(&last, &last, &n)[0]), (small(0), small(2), n[0] - 2));
        // (n - 1) * (n - 1) = 1, and 2^3071 * 2 = 5.
        assert_eq!(multiply(&last, &last, &n), small(1));
        let mut top = [0u32; WORDS];
        top[WORDS - 1] = 1 << 31;
        assert_eq!((multiply(&top, &small(2), &n), multiply(&small(6), &small(7), &n)), (small(5), small(42)));
    }
}
