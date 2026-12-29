//! Row 126, sign the release image. The key is the first test key of RFC 8032 (section 7.1), which everybody knows, so it signs
//! nothing real. The signed file is taken apart here by the offsets of MCUboot's image format, and the signature is checked
//! with the library alone, not with the code that wrote it.

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// The seed 9d61b19d...7f60 as PKCS#8, and its public key d75a9801...511a, both in base64 as OpenSSL writes them.
const SECRET: [u8; 32] = [0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c, 0xc4, 0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae, 0x7f, 0x60];
const PUBLIC: [u8; 32] = [0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64, 0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68, 0xf7, 0x07, 0x51, 0x1a];
const SPKI: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];
const PKCS8: [u8; 16] = [0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn base64(b: &[u8]) -> String {
    const SIGNS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    b.chunks(3)
        .map(|c| {
            let n = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
            (0..4).map(|i| if i <= c.len() { SIGNS[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }).collect::<String>()
        })
        .collect()
}

fn pem(name: &str, head: &[u8], key: &[u8]) -> String {
    format!("-----BEGIN {name}-----\n{}\n-----END {name}-----\n", base64(&[head, key].concat()))
}

#[test]
fn row_126_a_release_image_is_signed_with_a_key_and_only_that_key_and_that_image_pass() {
    let d = Dir(std::env::temp_dir().join(format!("kernel-sign-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&d.0);
    std::fs::create_dir_all(&d.0).unwrap();
    let put = |name: &str, b: &[u8]| {
        std::fs::write(d.0.join(name), b).unwrap();
        d.0.join(name).to_string_lossy().into_owned()
    };
    let words = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let sign = |a: &[&str]| kernel::sign_image::sign_cli(&words(a));
    let check = |a: &[&str]| kernel::sign_image::check_cli(&words(a));
    // The two lines as they are known from OpenSSL's own output for keys of this kind: they begin alike for every key.
    let secret = pem("PRIVATE KEY", &PKCS8, &SECRET);
    assert!(secret.contains("MC4CAQAwBQYDK2VwBCIEI") && pem("PUBLIC KEY", &SPKI, &PUBLIC).contains("MCowBQYDK2VwAyEA"));
    let (key, public) = (put("key.pem", secret.as_bytes()), put("pub.pem", pem("PUBLIC KEY", &SPKI, &PUBLIC).as_bytes()));
    // 512 empty bytes for the header, then a program of 1000 bytes.
    let program: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 251) as u8).collect();
    let image = put("app.bin", &[vec![0u8; 512], program.clone()].concat());
    let signed = d.0.join("signed.bin").to_string_lossy().into_owned();
    let (out, err, code) = sign(&[&image, "--key", &key, "--version", "1.4.300+7", "--header-size", "0x200", "--slot-size", "4096", "--out", &signed]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(!out.contains(&base64(&SECRET)[..20]) && out.contains("1.4.300+7"));

    // By hand: the header, and behind 512 + 1000 bytes the records: 4 + (4 + 32) + (4 + 32) + (4 + 64) = 144 bytes.
    let b = std::fs::read(&signed).unwrap();
    assert_eq!(b.len(), 512 + 1000 + 144);
    assert_eq!(b[..4], [0x3d, 0xb8, 0xf3, 0x96]);
    assert_eq!(b[8..12], [0x00, 0x02, 0, 0]);
    assert_eq!(b[12..16], [0xe8, 0x03, 0, 0]);
    assert_eq!(b[20..28], [1, 4, 0x2c, 0x01, 7, 0, 0, 0]);
    assert_eq!(b[512..1512], program[..]);
    let t = &b[1512..];
    assert_eq!(t[..8], [0x07, 0x69, 144, 0, 0x10, 0, 32, 0]);
    let sum = Sha256::digest(&b[..1512]);
    assert_eq!(t[8..40], sum[..]);
    assert_eq!(t[40..44], [0x01, 0, 32, 0]);
    assert_eq!(t[44..76], Sha256::digest([&SPKI[..], &PUBLIC[..]].concat())[..]);
    assert_eq!(t[76..80], [0x24, 0, 64, 0]);
    let signature = Signature::from_bytes(&<[u8; 64]>::try_from(&t[80..144]).unwrap());
    VerifyingKey::from_bytes(&PUBLIC).unwrap().verify(&sum, &signature).expect("the signature is right by the library alone");

    assert_eq!(check(&[&signed, "--public", &public]).2, 0);
    // One bit of the program, one of the version, the records of another image, another key, and no signature.
    for (at, name) in [(700, "program"), (20, "version")] {
        let mut x = b.clone();
        x[at] ^= 1;
        let (out, _, code) = check(&[&put("x.bin", &x), "--public", &public]);
        assert!(code == 3 && out.contains("was changed after it was signed"), "{name}: {out}");
    }
    let mut forged = b.clone();
    forged[700] ^= 1;
    let new = Sha256::digest(&forged[..1512]);
    forged[1520..1552].copy_from_slice(&new);
    let (out, _, code) = check(&[&put("f.bin", &forged), "--public", &public]);
    assert!(code == 3 && out.contains("not right for this image"), "a new hash does not make the old signature right: {out}");
    // The second test key of the same section.
    let other = [0x3d, 0x40, 0x17, 0xc3, 0xe8, 0x43, 0x89, 0x5a, 0x92, 0xb7, 0x0a, 0xa7, 0x4d, 0x1b, 0x7e, 0xbc, 0x9c, 0x98, 0x2c, 0xcf, 0x2e, 0xc4, 0x96, 0x8c, 0xc0, 0xcd, 0x55, 0xf1, 0x2a, 0xf4, 0x66, 0x0c];
    let (out, _, code) = check(&[&signed, "--public", &put("other.pem", pem("PUBLIC KEY", &SPKI, &other).as_bytes())]);
    assert!(code == 3 && out.contains("signed with another key"), "{out}");
    assert_eq!(check(&[&image, "--public", &public]).2, 3, "an image that was never signed");
    assert_eq!(check(&[&put("cut.bin", &b[..b.len() - 1]), "--public", &public]).2, 3, "a cut image");

    // A hash of another kind (SHA-512 is 0x12) and a signature over the image itself (0x25) are not judged by the wrong rule.
    let mut long = b.clone();
    long[1516] = 0x12;
    let (out, _, code) = check(&[&put("long.bin", &long), "--public", &public]);
    assert!(code == 5 && out.contains("SHA-512"), "{out}");
    let mut pure = b.clone();
    pure[1514] = 150;
    pure.extend_from_slice(&[0x25, 0, 2, 0, 1, 0]);
    let (out, _, code) = check(&[&put("pure.bin", &pure), "--public", &public]);
    assert!(code == 5 && out.contains("over the image itself"), "{out}");

    // Refused, and nothing written: signed twice, no room for the header, too large for the slot, a file that is there.
    let no = d.0.join("no.bin").to_string_lossy().into_owned();
    let bare = put("bare.bin", &program);
    for (args, why) in [
        (vec![signed.as_str(), "--header-size", "512", "--out", &no], "header already"),
        (vec![bare.as_str(), "--header-size", "512", "--out", &no], "are not empty"),
        (vec![image.as_str(), "--header-size", "512", "--slot-size", "1600", "--out", &no], "and the slot 1600"),
        (vec![image.as_str(), "--header-size", "512", "--out", &signed], "never written over"),
    ] {
        let (_, err, code) = sign(&[&args[..], &["--key", &key, "--version", "1.0.0"]].concat());
        assert!(code == 2 && err.contains(why), "{why}: {err}");
    }
    assert!(!PathBuf::from(&no).exists());
    assert_eq!(sign(&[&bare, "--pad-header", "--header-size", "512", "--key", &key, "--version", "1.0.0", "--out", &no]).2, 0);
    assert_eq!(check(&[&no, "--public", &public]).2, 0);
}
