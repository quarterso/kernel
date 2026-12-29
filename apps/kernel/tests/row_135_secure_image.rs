//! Row 135, secure boot, encryption and debug lock in the final image. The image is put together here from MCUboot's image
//! format, with its hash over the plain program and its signature made with the library, not by the code under test. The key
//! is made from a seed of the test's own. The option bytes are made up: at 0x1FFFC001 a byte that is 0xAA when the chip is
//! open, as on many STM32. For ESP-IDF the signature block was made with OpenSSL and Python, by the layout that Espressif
//! publishes, over the app that `esp_app` gives; its private key was thrown away. No image of a real chip was tried.

use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const SPKI: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];
const ROOM: usize = 512;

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

/// An image: header, `body` as it goes out, and records whose hash and signature are over the plain program.
fn image(flags: u32, plain: &[u8], body: &[u8], key: &SigningKey, wrapped: bool) -> Vec<u8> {
    let mut head = vec![0u8; ROOM];
    head[..4].copy_from_slice(&0x96f3_b83du32.to_le_bytes());
    head[8..10].copy_from_slice(&(ROOM as u16).to_le_bytes());
    head[12..16].copy_from_slice(&(body.len() as u32).to_le_bytes());
    head[16..20].copy_from_slice(&flags.to_le_bytes());
    head[20] = 2;
    let sum = Sha256::digest([&head[..], plain].concat());
    let named = Sha256::digest([&SPKI[..], &key.verifying_key().to_bytes()[..]].concat());
    let signature = key.sign(&sum).to_bytes();
    let mut records: Vec<(u16, Vec<u8>)> = vec![(0x10, sum.to_vec()), (0x01, named.to_vec()), (0x24, signature.to_vec())];
    if wrapped {
        records.push((0x31, vec![7; 24]));
    }
    let mut list = vec![];
    for (kind, bytes) in &records {
        list.extend(kind.to_le_bytes());
        list.extend((bytes.len() as u16).to_le_bytes());
        list.extend(bytes);
    }
    let total = (list.len() + 4) as u16;
    [&head[..], body, &0x6907u16.to_le_bytes()[..], &total.to_le_bytes()[..], &list[..]].concat()
}

#[test]
fn row_135_the_final_image_is_signed_encrypted_and_the_chip_locked() {
    let d = Dir(std::env::temp_dir().join(format!("kernel-secure-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&d.0);
    std::fs::create_dir_all(&d.0).unwrap();
    let put = |name: &str, b: &[u8]| {
        std::fs::write(d.0.join(name), b).unwrap();
        d.0.join(name).to_string_lossy().into_owned()
    };
    let ask = |args: &[&str]| kernel::secure_image::cli(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let key = SigningKey::from_bytes(&[42; 32]);
    let public = put("pub.pem", format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n", base64(&[&SPKI[..], &key.verifying_key().to_bytes()[..]].concat())).as_bytes());
    // 1024 bytes of program, 64 blocks. What goes out is each byte mixed with one that hangs on its place: no block is as before.
    let program: Vec<u8> = (0..1024u32).map(|i| (i * 13 % 241) as u8).collect();
    let mixed: Vec<u8> = program.iter().enumerate().map(|(i, b)| b ^ (i as u8 | 1)).collect();
    let app = put("app.bin", &[vec![0u8; ROOM], program.clone()].concat());
    let good = put("good.bin", &image(0x4, &program, &mixed, &key, true));
    let options = put("options.bin", &[0xff, 0x00, 0x55, 0xaa, 0x01, 0x00, 0x00, 0x80]);
    let chip = ["--option-bytes", &options, "--option-base", "0x1FFFC000", "--lock", "0x1FFFC001 != 0xAA", "--lock", "u32 0x1FFFC004 & 0x80000001 == 0x80000001"];
    let with = |image: &str, more: &[&str]| ask(&[&[image, "--public", &public][..], more, &chip[..]].concat());
    let (out, err, code) = with(&good, &["--plain", &app]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("0 of 64 blocks") && out.contains("right for this image and this key") && out.contains("the chip has 0x00") && out.contains("the chip has 0x80000001"), "{out}");
    // Half of the program went out as it was; the flag alone encrypts nothing; no wrapped key; not encrypted at all.
    let half: Vec<u8> = [&mixed[..512], &program[512..]].concat();
    let (out, _, code) = with(&put("half.bin", &image(0x4, &program, &half, &key, true)), &["--plain", &app]);
    assert!(code == 3 && out.contains("32 of 64 blocks"), "{out}");
    let (out, _, code) = with(&put("nokey.bin", &image(0x4, &program, &mixed, &key, false)), &["--plain", &app]);
    assert!(code == 3 && out.contains("0 records with a key"), "{out}");
    let open = put("open.bin", &image(0, &program, &program, &key, false));
    let (out, _, code) = with(&open, &[]);
    assert!(code == 3 && out.contains("not encrypted"), "{out}");
    assert_eq!(with(&open, &["--not-encrypted"]).2, 0);
    // Without the plain program neither the signature nor the encryption is known.
    assert_eq!(with(&good, &[]).2, 5);
    // A program of 1019 bytes, filled up with 5 zeros before it was encrypted. One that is a whole block short is another one.
    let short = [&program[..1019], &[0u8; 5][..]].concat();
    let sent: Vec<u8> = short.iter().enumerate().map(|(i, b)| b ^ (i as u8 | 1)).collect();
    let filled = put("filled.bin", &image(0x4, &short, &sent, &key, true));
    let (out, _, code) = with(&filled, &["--plain", &put("short.bin", &[vec![0u8; ROOM], program[..1019].to_vec()].concat())]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(with(&filled, &["--plain", &put("shorter.bin", &[vec![0u8; ROOM], program[..1008].to_vec()].concat())]).2, 5);
    // Another program than the one that was signed, and another key.
    let mut other = program.clone();
    other[5] ^= 1;
    let (out, _, code) = with(&good, &["--plain", &put("other.bin", &[vec![0u8; ROOM], other].concat())]);
    assert!(code == 3 && out.contains("another than in its records"), "{out}");
    let (out, _, code) = with(&put("theirs.bin", &image(0x4, &program, &mixed, &SigningKey::from_bytes(&[43; 32]), true)), &["--plain", &app]);
    assert!(code == 3 && out.contains("signed with another key"), "{out}");
    // An open chip, a rule for a place that is not in the dump, and no rule.
    let base = [good.as_str(), "--public", &public, "--plain", &app];
    let unlocked = put("unlocked.bin", &[0xff, 0xaa]);
    let (out, _, code) = ask(&[&base[..], &["--option-bytes", &unlocked, "--option-base", "0x1FFFC000", "--lock", "0x1FFFC001 != 0xAA"]].concat());
    assert!(code == 3 && out.contains("the chip has 0xAA"), "{out}");
    assert_eq!(ask(&[&base[..], &["--option-bytes", &unlocked, "--option-base", "0x1FFFC000", "--lock", "0x1FFFC002 != 0xAA"]].concat()).2, 5);
    assert_eq!(ask(&[&base[..], &["--lock", "0x1FFFC001 != 0xAA"]].concat()).2, 5);
    assert_eq!(ask(&base).2, 5);
    assert_eq!(ask(&[&base[..], &["--lock", "0x10 & 0x0F == 0x10"]].concat()).2, 2);
}

/// Two sectors of an app: the first byte of ESP-IDF, bytes that hang on their place, and erased flash behind them.
fn esp_app() -> Vec<u8> {
    let mut b: Vec<u8> = (0..7000u32).map(|i| (i * 13 % 241) as u8).collect();
    b[0] = 0xe9;
    b.resize(8192, 0xff);
    b
}

/// The signature block of `esp_app`, up to its last 16 bytes, which are 0.
const BLOCK: &str = "e70200004898089b7b330466ae3cec1f7be48d731ba6286936b56f492296bdf6ee5e5db265280cd17c17e9247dd3e66e7cdb056da04b946b52dc252d050aa6a163ffab220dc3da620310e956c7f2b437b280a32128fb5f50e1aca1ad51557d1edc27abb0\
    431d64232777a3013e608cf68d697e172dbae4c961a521b5ee8b52e306c6d8404425e5038cbe2dd68c41d2414a5416f953c82799f003422c012af803232ae3f430d4d2f8b7cc410dd0b8d8af9af06da35e17ef82e61fc934326d59aa5451a6d2e93570fd\
    43b95a8ced5b6c7039e971a282aa4436829ccb57035f43738495f665023674b8099214064bd2a0f2d6ff40849fe3f2159e3ce909e0377e5eba924c5a65ee4ecade1dd058a4b77195a87af6e5f9c1f7366e3793314ce65300d60ea705bebbfd985a6e52aa\
    480e57c0ec9808e7d6e51d53f6f4185dd22bd4ce4081b4cb087f3256ec2d6c8be93ecd32ec0b8462a91f791f28239346217cbdd48d216786178af9794a01001f8cffee28b0c933d3db6a93bf14ecbfdad93ab61eec62c4034028b884cf90663d01107bc9\
    7bc7102d1eadb825961a9d500a9067adeb0b3cbe01000100c6cd6fea8f3a94de45e275a5d549422cc94446f8ab750ef77badbf80d676607e9257a79a3ce0fb0f1bcd0a3b911deef6f0342dd71225f2b477bd3a10349d0c0ae5f513999928226fd5b97c4b\
    2aa7a563f9b177fa53dde6e3d93cf31d013db73e77f9865906b7c7ea1419901f17bc1d8faef963ce3920f8ca310db3596ed56563f6137799a1499458354d54a769d3daf36be4d11fd67bed492fa5f48b715c0433b19a0222df2791112d0c0728471ff075\
    a24d681aef280b5f19f540ec0f2f9b11fe68cc61ccd543104e66f73226538966d2093512b291ac1260c2c99d267881f0ffabcc1a76d84fc95985ffe039ad6ea1719fe5f7510a22a6517d756aa90304227c77dfdbf860accb911f9ee3fa72a4715e4f6666\
    068f6ae5b62c8ab036a6028c3e93646ef511de4e383253778c007700aa3957eaf1593cf6093710497bc33e82b8d164f24604cf1a68214fc2099661b37e42c23df6ef9eece25e3e92640206b590f0a31d1fd791690617eea287825291c05e07abee6dbff6\
    70f0908cafe571a493b6c992ba716a28beda380805235fdadb6ebb2725666412fb55b4321ae572f2c5632c9b6dc70694bc3bc43b8efcca219945ff871c0beea3a451db70fe5634491691748f9314622ca503f2882ce43e9abf07df6ea8a6eaee7157d02e\
    cf781d11b58797ae6cf655502b83a207b754cbe8b9dd48287437cdc54ee7b729ef973b02b34549b3376256d658a2117f64723ddca943e35b2790937d52895e277bead751ca1c8673857f4142c5665877d380bdeff243360e0e2bf1d8149777442126f001\
    a395bdd89568089124e2b85d5569c7c1a860fe09a75e435913d8994aaaa8732483a2607309bee9fa89d267ac25e5d7bb2ff9135c890fbc1b44ac1a003d845023d26ca8daec5ecc4eca839bdc9e5c3aeb8172c8df88733430689b1ff08c2ae99bd3371145\
    38f9823546ec6eee63851709ad3e951dfec107cbc6b8dc525b5eae396b225efdb5758e4ec1e130a6a2a92c1dc87f1286726658a233b8832484e81160fdee2dafe3223ce00bb1497f0c562404b959a1172fb766db092a13c21b68a0b61841ba1aefdd45a3";

const ESP_KEY: &str = "-----BEGIN PUBLIC KEY-----
MIIBojANBgkqhkiG9w0BAQEFAAOCAY8AMIIBigKCAYEAvjwL661nkApQnRqWJbit
Hi0Qx3vJexABPWaQz4S4KEADxGLsHrY62dq/7BS/k2rb0zPJsCju/4wfAAFKefmK
F4ZnIY3UvXwhRpMjKB95H6lihAvsMs0+6YtsLexWMn8Iy7SBQM7UK9JdGPT2Ux3l
1ucImOzAVw5IqlJuWpj9u74Fpw7WAFPmTDGTN24298H55fZ6qJVxt6RY0B3eyk7u
ZVpMkrpefjfgCek8nhXy45+EQP/W8qDSSwYUkgm4dDYCZfaVhHNDXwNXy5yCNkSq
gqJx6TlwbFvtjFq5Q/1wNenSplFUqlltMjTJH+aC7xdeo23wmq/YuNANQcy3+NLU
MPTjKiMD+CoBLEID8JknyFP5FlRKQdJBjNYtvowD5SVEQNjGBuNSi+61IaVhyeS6
LRd+aY32jGA+AaN3JyNkHUOwqyfcHn1VUa2hrOFQX/soIaOAsje08sdW6RADYtrD
DSKr/2OhpgoFLSXcUmuUS6BtBdt8bubTfSTpF3zRDChlAgMBAAE=
-----END PUBLIC KEY-----
";

const OTHER_KEY: &str = "-----BEGIN PUBLIC KEY-----
MIIBojANBgkqhkiG9w0BAQEFAAOCAY8AMIIBigKCAYEAuN4L7Ijk0hUmjZHWdz22
5LPV3QdvdsMLY9OrFWXG25zY35bO72Ec29Rr2f2WXlqnOFAkOccytqd1xBiQBaZD
6XTsCxQfKEe0Cvuzdi1vpc+NTURWA0lCiwXlWcTbo943PYa/D7Lm7BQbfamGB0Sm
UBMal1uEH0+IrZNRHfQpoG6+UOwQlysjyZ6JrZYgplbDtVP2kPCH2aOi8NtpGLfA
IQlDxgr9xNhoAbgo4zlu1oLupqE7LbFt6Qiu/MWemP5W6j/dLDLUQQ6FEoUtHyRe
sZ+hubj+Yboc382OnYKiAuJGCV57Dye/Tdja9PC1AJ5jBhNSbcP/NsOqoLbypvly
PcdyrWwhjvcCBLobC1hC9C61vkzp2gmbW9yJLBy0U2U4c/G50PLDfuYnrkV7lPUN
N0qnMpQYjFwSMqeXTm9lMwsgn45rF3umHKZSG7SsJDwXd9siXV63L4ySgIhBPsqy
lxCNZvT2Na0mYEl11DRLbgUfpkABo0ke0v+7sCwvXlkpAgMBAAE=
-----END PUBLIC KEY-----
";

#[test]
fn row_135_an_esp_image_is_signed_its_flash_encrypted_and_the_chip_locked() {
    let d = Dir(std::env::temp_dir().join(format!("kernel-secure-esp-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&d.0);
    std::fs::create_dir_all(&d.0).unwrap();
    let put = |name: &str, b: &[u8]| {
        std::fs::write(d.0.join(name), b).unwrap();
        d.0.join(name).to_string_lossy().into_owned()
    };
    let ask = |args: &[&str]| kernel::secure_image::cli(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let block: Vec<u8> = (0..BLOCK.len()).step_by(2).map(|i| u8::from_str_radix(&BLOCK[i..i + 2], 16).unwrap()).collect();
    assert_eq!(block.len(), 1200);
    let signed = |app: &[u8], block: &[u8]| {
        let mut b = [app, block].concat();
        b.resize(app.len() + 1216, 0);
        b.resize(app.len() + 4096, 0xff);
        b
    };
    let image = signed(&esp_app(), &block);
    let (good, public) = (put("app.bin", &image), put("pub.pem", ESP_KEY.as_bytes()));
    // The flash as an encrypting chip leaves it: each block of 16 bytes mixed with one that hangs on its place.
    let hidden: Vec<u8> = image.chunks(16).enumerate().flat_map(|(i, c)| c.iter().zip(Sha256::digest((i as u32).to_le_bytes())).map(|(a, b)| a ^ b).collect::<Vec<u8>>()).collect();
    let flash = put("flash.bin", &hidden);
    // Fuses: a word with the lock of the debug port in bit 3, and the hash of the key (its 776 bytes in the block).
    let fuses = put("fuses.bin", &[&[0x08, 0, 0, 0][..], &Sha256::digest(&block[36..812])[..]].concat());
    let chip = |fuses: &str| ["--option-bytes".to_string(), fuses.to_string(), "--option-base".into(), "0x0".into(), "--lock".into(), "u32 0x0 & 0x8 == 0x8".into()];
    let with = |image: &str, public: &str, flash: &str, fuses: &str| {
        let c = chip(fuses);
        ask(&[&[image, "--public", public, "--flash-dump", flash][..], &c.iter().map(String::as_str).collect::<Vec<_>>()[..]].concat())
    };
    let (out, err, code) = with(&good, &public, &flash, &fuses);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("right for this image and this key") && out.contains("the fuses have the hash of this key, 4 bytes from") && out.contains("none of the 768 blocks") && out.contains("the chip has 0x00000008"), "{out}");
    // One byte of the app, of the signature, and of the numbers for the ROM (with a CRC that is right again).
    let mut app = esp_app();
    app[100] ^= 1;
    let sum = |b: &mut Vec<u8>| {
        let crc = !b[..1196].iter().fold(u32::MAX, |c, x| (0..8).fold(c ^ u32::from(*x), |c, _| if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 }));
        b[1196..1200].copy_from_slice(&crc.to_le_bytes());
    };
    let changed = |at: usize| {
        let mut b = block.clone();
        b[at] ^= 1;
        sum(&mut b);
        b
    };
    let mut torn = block.clone();
    torn[900] ^= 1;
    for (name, bytes, why) in [
        ("app2.bin", signed(&app, &block), "it is for another image"),
        ("sig.bin", signed(&esp_app(), &changed(812)), "was not made with its key"),
        ("rom.bin", signed(&esp_app(), &changed(424)), "the numbers for the ROM"),
        ("torn.bin", signed(&esp_app(), &torn), "its CRC is wrong"),
        ("bare.bin", esp_app(), "not signed for Secure Boot V2"),
    ] {
        let (out, _, code) = with(&put(name, &bytes), &public, &flash, &fuses);
        assert!(code == 3 && out.contains(why), "{name}: {out}");
    }
    let (out, _, code) = with(&good, &put("other.pem", OTHER_KEY.as_bytes()), &flash, &fuses);
    assert!(code == 3 && out.contains("none is of this key"), "{out}");
    // A chip with another key in its fuses and an open debug port.
    let (out, _, code) = with(&good, &public, &flash, &put("open.bin", &[0u8; 36]));
    assert!(code == 3 && out.contains("the chip trusts another key") && out.contains("the chip has 0x00000000"), "{out}");
    // The flash as it was written, erased flash, one block that is still plain, and a dump that is too short.
    let mut part = hidden.clone();
    part[160..176].copy_from_slice(&image[160..176]);
    for (name, bytes, code, why) in [("plain.bin", image.clone(), 3, "has the image as it is"), ("erased.bin", vec![0xff; image.len()], 3, "blocks of 16 bytes"), ("part.bin", part, 3, "1 of 768 blocks"), ("cut.bin", hidden[..4096].to_vec(), 5, "read all of it")] {
        let (out, _, got) = with(&good, &public, &put(name, &bytes), &fuses);
        assert!(got == code && out.contains(why), "{name}: {out}");
    }
    // What was not given is not known. An image that is meant to be plain is held to that.
    let (out, _, code) = ask(&[&good, "--public", &public]);
    assert!(code == 5 && out.contains("Flash encryption") && out.contains("Key in the chip") && out.contains("Debug lock"), "{out}");
    let plain = d.0.join("plain.bin").to_string_lossy().into_owned();
    assert!(ask(&[&good, "--public", &public, "--flash-dump", &plain, "--not-encrypted"]).0.contains("none, as you say it is meant"));
    assert_eq!(ask(&[&good, "--public", &public, "--plain", &plain]).2, 2);
}
