//! Rows 45 (peripheral registers from an SVD), 57 (crash blobs) and 70 (math overflow and cost).

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run, tools};
use std::io::{Read, Write};

const SVD: &str = r#"<?xml version="1.0"?>
<device><name>T</name><size>32</size><peripherals>
<peripheral><name>UART0</name><baseAddress>0x40000000</baseAddress><registers>
 <register><name>CR</name><addressOffset>0x0</addressOffset><fields>
  <field><name>EN</name><bitOffset>0</bitOffset><bitWidth>1</bitWidth><enumeratedValues><enumeratedValue><name>off</name><value>0</value></enumeratedValue><enumeratedValue><name>on</name><value>1</value></enumeratedValue></enumeratedValues></field>
  <field><name>BAUD</name><bitRange>[11:4]</bitRange></field>
  <field><name>TOP</name><lsb>28</lsb><msb>31</msb></field>
 </fields></register>
 <register><name>DR</name><addressOffset>0x4</addressOffset><readAction>modifyExternal</readAction></register>
 <register><name>CLR</name><addressOffset>0x8</addressOffset><access>write-only</access></register>
 <register><dim>2</dim><dimIncrement>4</dimIncrement><name>CH%s</name><addressOffset>0x10</addressOffset><size>16</size></register>
</registers></peripheral>
<peripheral derivedFrom="UART0"><name>UART1</name><baseAddress>0x40001000</baseAddress></peripheral>
</peripherals></device>
"#;

#[test]
fn registers_by_name_from_a_dump_and_from_a_gdb_server() {
    let p = Project::new("svd", &[("t.svd", SVD), ("m.txt", "0x40001000: 0xa0000121 0xffffffff 0x00000000\n0x40001010: 0x00001234 0x0000beef\n")]);
    // 0xa0000121: bit 0 is 1; bits 11:4 are 0x12 = 18; bits 31:28 are 0xa = 10.
    let (code, out) = p.cli(&["peripheral", "t.svd", "UART1", "--dump", "m.txt"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("0x40001000  CR = 0xa0000121") && out.contains("EN = 1 (on)") && out.contains("BAUD = 18") && out.contains("TOP = 10"), "{out}");
    assert!(out.contains("0x40001010  CH0 = 0x1234") && out.contains("0x40001014  CH1 = 0xbeef") && out.contains("DR  (reading it changes the chip: not read)") && out.contains("CLR  (write-only: not read)"), "{out}");
    assert_eq!(p.cli(&["peripheral", "t.svd", "UART0", "--dump", "m.txt"]).0, 5, "no values for UART0");
    assert_eq!(p.cli(&["peripheral", "t.svd", "NONE"]).0, 2);
    p.put("cut.svd", &SVD[..SVD.len() / 2]);
    assert_eq!(p.cli(&["peripheral", "cut.svd"]).0, 2);

    // A GDB server of four lines: it answers `m40000000,4` with 01 00 00 00: after "010", `*"` repeats the 0 five times.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("127.0.0.1:{}", server.local_addr().unwrap().port());
    let thread = std::thread::spawn(move || {
        let mut s = server.accept().unwrap().0;
        let mut got = [0u8; 64];
        let n = s.read(&mut got).unwrap();
        s.write_all(b"+$010*\"#00").unwrap();
        String::from_utf8_lossy(&got[..n]).into_owned()
    });
    let (code, out) = p.cli(&["peripheral", "t.svd", "UART0.CR", "--server", &at]);
    assert!(thread.join().unwrap().starts_with("$m40000000,4#"), "{out}");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("CR = 0x00000001") && out.contains("EN = 1 (on)"), "{out}");
}

#[test]
fn what_a_derived_register_inherits_is_kept_and_not_read_when_it_must_not_be() {
    let svd = r#"<device><name>T</name><size>32</size><peripherals>
<peripheral><name>A</name><baseAddress>0x100</baseAddress><registers>
 <register><name>KEY</name><addressOffset>0x0</addressOffset><fields><field><name>K</name><bitOffset>0</bitOffset><bitWidth>8</bitWidth><access>write-only</access></field></fields></register>
 <register><name>SR</name><addressOffset>0x4</addressOffset><fields><field><name>F</name><bitOffset>0</bitOffset><bitWidth>1</bitWidth><readAction>clear</readAction></field></fields></register>
 <register><name>PINS</name><addressOffset>0x10</addressOffset><fields><field><dim>2</dim><dimIncrement>4</dimIncrement><name>P%s</name><bitOffset>0</bitOffset><bitWidth>4</bitWidth></field></fields></register>
 <register derivedFrom="SR"><name>SR2</name><addressOffset>0x8</addressOffset><fields><field><name>G</name><bitOffset>1</bitOffset><bitWidth>1</bitWidth></field></fields></register>
</registers></peripheral>
<peripheral derivedFrom="A"><name>B</name><baseAddress>0x200</baseAddress></peripheral>
<peripheral derivedFrom="B"><name>C</name><baseAddress>0x300</baseAddress><registers><register><name>EXTRA</name><addressOffset>0xc</addressOffset></register></registers></peripheral>
</peripherals></device>
"#;
    let p = Project::new("svd-chain", &[("t.svd", svd)]);
    let (code, out) = p.cli(&["peripheral", "t.svd", "C"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("5 register(s)") && out.contains("[3:0]    P0") && out.contains("[7:4]    P1") && out.contains("0x00000300  KEY") && out.contains("0x0000030c  EXTRA"), "{out}");
    p.put("m.txt", "0x00000300: 0x00000001 0x00000001 0x00000001 0x00000007 0x00000021\n");
    let (code, out) = p.cli(&["peripheral", "t.svd", "C", "--dump", "m.txt"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("KEY  (write-only: not read)") && out.contains("SR  (reading it changes the chip: not read)") && out.contains("SR2  (reading it changes the chip: not read)") && out.contains("EXTRA = 0x00000007"), "{out}");
}

/// A Zephyr core dump of a Cortex-M as its layout says: header, architecture block with r0..r3, r12, lr, pc, xpsr, sp.
fn blob(reason: u32, pc: u32) -> Vec<u8> {
    let mut b = b"ZE".to_vec();
    b.extend(1u16.to_le_bytes());
    b.extend(3u16.to_le_bytes());
    b.extend([5, 0]);
    b.extend(reason.to_le_bytes());
    b.push(b'A');
    b.extend(1u16.to_le_bytes());
    b.extend(36u16.to_le_bytes());
    for w in [0, 1, 2, 3, 12, 0x101, pc, 0x2100_0000, 0x2000_0000] {
        b.extend(u32::to_le_bytes(w));
    }
    b
}

#[test]
fn crash_blobs_from_the_field_are_read_and_grouped() {
    if !tools(&["arm-none-eabi-gcc", "arm-none-eabi-nm"]) {
        return;
    }
    let p = Project::new("blobs", &[("a.c", "int alpha(void) { volatile int x = 1; return x + 2; }\nint beta(void) { volatile int y = 3; return y * 7; }\nvoid Reset_Handler(void) { alpha(); beta(); for (;;) {} }\n")]);
    run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-O1", "-fno-inline", "-nostdlib", "-Wl,-e,Reset_Handler", "a.c", "-o", "a.elf"], &p.root);
    let symbols = run("arm-none-eabi-nm", &["a.elf"], &p.root);
    let at = |n: &str| symbols.lines().find(|l| l.ends_with(&format!(" {n}"))).and_then(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok()).unwrap();
    std::fs::create_dir(p.root.join("in")).unwrap();
    for (name, pc, reason) in [("1.bin", at("alpha") + 2, 0), ("2.bin", at("alpha") + 4, 0), ("3.bin", at("beta") + 2, 4)] {
        std::fs::write(p.root.join("in").join(name), blob(reason, pc)).unwrap();
    }
    let (code, out) = p.cli(&["crash-blobs", "in", "--elf", "a.elf"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("3 crash(es) in 3 file(s), 2 group(s)") && out.contains("2 x  alpha  (Zephyr, CPU exception)") && out.contains("1 x  beta  (Zephyr, kernel panic)"), "{out}");
    std::fs::write(p.root.join("in/4.bin"), &blob(0, 0)[..20]).unwrap();
    p.put("in/5.log", "boot ok\n");
    p.put("in/6.bin", "CD\u{1}\0rest");
    let (code, out) = p.cli(&["crash-blobs", "in/6.bin"]);
    assert_eq!(code, 5, "{out}");
    p.put("in/6.bin", "CD\u{2}\0rest and more than sixteen");
    let (code, out) = p.cli(&["crash-blobs", "in", "--elf", "a.elf"]);
    assert_eq!(code, 5, "{out}");
    assert!(out.contains("4.bin:") && out.contains("5.log: no core dump") && out.contains("6.bin: the header of the Zephyr flash partition has version 2"), "{out}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let shut = p.root.join("in/shut");
        std::fs::create_dir(&shut).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0)).unwrap();
        // Root reads it anyway: then there is nothing to see here.
        if std::fs::read_dir(&shut).is_err() {
            let (code, out) = p.cli(&["crash-blobs", "in", "--elf", "a.elf"]);
            assert_eq!(code, 5, "{out}");
            assert!(out.contains("the folder was not read"), "{out}");
        }
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// A flash partition as Zephyr's backend writes it: "CD", version 1, length, flags, sum of the bytes, error, then the dump at
/// the next multiple of the write size, and erased flash to the end.
fn flash(dump: &[u8], write_size: usize, error: i32) -> Vec<u8> {
    let mut b = b"CD".to_vec();
    b.extend(1u16.to_le_bytes());
    b.extend((dump.len() as u32).to_le_bytes());
    b.extend(0u16.to_le_bytes());
    b.extend(dump.iter().fold(0u16, |s, x| s.wrapping_add(u16::from(*x))).to_le_bytes());
    b.extend(error.to_le_bytes());
    b.resize(b.len().next_multiple_of(write_size), 0xff);
    b.extend(dump);
    b.resize(4096, 0xff);
    b
}

#[test]
fn row_57_a_flash_partition_read_out_of_a_returned_board_is_read() {
    if !tools(&["arm-none-eabi-gcc", "arm-none-eabi-nm"]) {
        return;
    }
    let p = Project::new("flash", &[("a.c", "int alpha(void) { volatile int x = 1; return x + 2; }\nint beta(void) { volatile int y = 3; return y * 7; }\nvoid Reset_Handler(void) { alpha(); beta(); for (;;) {} }\n")]);
    run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-O1", "-fno-inline", "-nostdlib", "-Wl,-e,Reset_Handler", "a.c", "-o", "a.elf"], &p.root);
    let symbols = run("arm-none-eabi-nm", &["a.elf"], &p.root);
    let at = |n: &str| symbols.lines().find(|l| l.ends_with(&format!(" {n}"))).and_then(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok()).unwrap();
    std::fs::create_dir(p.root.join("in")).unwrap();
    let put = |name: &str, b: &[u8]| std::fs::write(p.root.join("in").join(name), b).unwrap();
    let (alpha, beta) = (blob(0, at("alpha") + 2), blob(4, at("beta") + 2));
    // Three kinds of returned file in one folder: two partitions of chips with other write sizes, and a log.
    put("1.bin", &flash(&alpha, 8, 0));
    put("2.bin", &flash(&beta, 32, 0));
    let hex: String = alpha.iter().map(|x| format!("{x:02x}")).collect();
    put("3.log", format!("boot\n#CD:BEGIN#\n#CD:{hex}\n#CD:END#\n").as_bytes());
    let (code, out) = p.cli(&["crash-blobs", "in", "--elf", "a.elf"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("3 crash(es) in 3 file(s), 2 group(s)") && out.contains("2 x  alpha  (Zephyr, CPU exception)") && out.contains("1 x  beta  (Zephyr, kernel panic)"), "{out}");
    // One changed byte, a file that ends early, a dump the board could not finish, and one of a RISC-V: none is a crash.
    let good = flash(&alpha, 8, 0);
    let mut bad = good.clone();
    bad[40] ^= 1;
    // It says RISC-V, and has the registers of a Cortex-M.
    let mut riscv = alpha.clone();
    riscv[4] = 4;
    for (b, why) in [(bad, "do not have the sum"), (good[..30].to_vec(), "is cut"), (flash(&alpha, 8, -5), "failed (error -5)"), (flash(&riscv, 8, 0), "RISC-V")] {
        put("4.bin", &b);
        let (code, out) = p.cli(&["crash-blobs", "in/4.bin", "--elf", "a.elf"]);
        assert_eq!(code, 5, "{out}");
        assert!(out.contains("0 crash(es)") && out.contains(why), "{why}: {out}");
    }
}

/// A core dump of ESP-IDF 5 for a RISC-V chip as `core_dump_elf.c` writes it: two tasks, of which the second crashed.
fn esp_dump(pc: u32, sha: &str, said: &str) -> Vec<u8> {
    let note = |name: &str, kind: u32, desc: &[u8]| {
        let mut b = vec![];
        for w in [name.len() as u32 + 1, desc.len() as u32, kind] {
            b.extend(w.to_le_bytes());
        }
        for part in [name.as_bytes(), &[0u8][..], &vec![0; (name.len() + 1).next_multiple_of(4) - name.len() - 1][..], desc] {
            b.extend(part);
        }
        b.resize(b.len().next_multiple_of(4), 0);
        b
    };
    let task = |id: u32, pc: u32| {
        let mut d = vec![0u8; 204];
        d[24..28].copy_from_slice(&id.to_le_bytes());
        d[72..76].copy_from_slice(&pc.to_le_bytes());
        note("CORE", 1, &d)
    };
    let mut info = 0x0005_0104u32.to_le_bytes().to_vec();
    info.extend(sha.bytes());
    info.resize(70, 0);
    let notes = [task(0x3fc8_0000, 0x4200_0000), task(0x3fc9_0000, pc), note("ESP_CORE_DUMP_INFO", 8266, &info), note("ESP_EXTRA_INFO", 677, &[0, 0, 0xc9, 0x3f, 0, 0, 0, 0]), note("ESP_PANIC_DETAILS", 679, said.as_bytes())].concat();
    let mut elf = b"\x7fELF\x01\x01\x01".to_vec();
    elf.resize(84, 0);
    for (at, v) in [(16, 4u16), (18, 243), (42, 32), (44, 1)] {
        elf[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    for (at, v) in [(28, 52u32), (52, 4), (56, 84), (68, notes.len() as u32)] {
        elf[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    let size = (12 + elf.len() + notes.len() + 32) as u32;
    let mut all = [&size.to_le_bytes()[..], &0x0005_0104u32.to_le_bytes()[..], &[3u8, 0, 0, 0][..], &elf[..], &notes[..]].concat();
    let sum = quarter_sha(&all);
    all.extend(sum);
    all
}

/// SHA-256 by the program of the system, not by the code under test.
fn quarter_sha(b: &[u8]) -> Vec<u8> {
    let at = std::env::temp_dir().join(format!("kernel-sha-{}-{}", std::process::id(), b.len()));
    std::fs::write(&at, b).unwrap();
    let hex = run("sha256sum", &[at.to_str().unwrap()], &std::env::temp_dir())[..64].to_string();
    let _ = std::fs::remove_file(&at);
    (0..64).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

#[test]
fn row_57_core_dumps_of_real_esp_chips_and_of_a_risc_v_are_read() {
    let p = Project::new("esp-dumps", &[("a.c", "int alpha(void) { volatile int x = 1; return x + 2; }\nint beta(void) { volatile int y = 3; return y * 7; }\nvoid Reset_Handler(void) { alpha(); beta(); for (;;) {} }\n")]);
    // Two dumps of real chips, from Espressif's own tests: a file as it is, and a log around it.
    let (c3, s2) = (include_str!("data/esp-coredump/esp32c3.b64"), include_str!("data/esp-coredump/esp32s2.b64"));
    p.put("real/c3.b64", c3);
    p.put("real/s2.log", &format!("I (321) main: hello\r\n================= CORE DUMP START =================\r\n{}\r\n================= CORE DUMP END =================\r\nCoredump checksum='x'\r\n", s2.trim_end().replace('\n', "\r\n")));
    let (code, out) = p.cli(&["crash-blobs", "real"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("2 crash(es) in 2 file(s), 2 group(s)") && out.contains("0x40380698  (ESP-IDF, abort() was called at PC 0x42009351 on core 0)") && out.contains("0x40029a74  (ESP-IDF, abort() was called at PC 0x400890ad on core 0)"), "{out}");
    // Cut, and with one sign changed.
    p.put("real/s2.log", &format!("================= CORE DUMP START =================\n{}", &s2[..2000]));
    let line = c3.lines().nth(20).unwrap();
    p.put("real/c3.b64", &c3.replacen(line, &line.replacen(&line[8..9], if &line[8..9] == "A" { "B" } else { "A" }, 1), 1));
    let (code, out) = p.cli(&["crash-blobs", "real"]);
    assert!(code == 5 && out.contains("0 crash(es)") && out.contains("no CORE DUMP END") && out.contains("do not have the sum"), "{out}");

    if !tools(&["arm-none-eabi-gcc", "arm-none-eabi-nm", "sha256sum"]) {
        return;
    }
    // With an ELF: the dump says which one ran. The program here is of an Arm, since only its functions are looked up.
    run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-O1", "-fno-inline", "-nostdlib", "-Wl,-e,Reset_Handler", "a.c", "-o", "a.elf"], &p.root);
    let symbols = run("arm-none-eabi-nm", &["a.elf"], &p.root);
    let at = |n: &str| symbols.lines().find(|l| l.ends_with(&format!(" {n}"))).and_then(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok()).unwrap();
    let sha = run("sha256sum", &["a.elf"], &p.root)[..9].to_string();
    std::fs::create_dir(p.root.join("in")).unwrap();
    let put = |name: &str, b: &[u8]| std::fs::write(p.root.join("in").join(name), b).unwrap();
    // A partition read out whole: erased flash stands behind the dump.
    let mut partition = esp_dump(at("alpha") + 2, &sha, "assert failed: x > 0");
    partition.resize(65536, 0xff);
    put("1.bin", &partition);
    // Zephyr on a RISC-V: x0 to x31, then pc (version 3), and the older block of 18 registers whose last is pc.
    let zephyr = |version: u16, many: usize| {
        let mut b = b"ZE".to_vec();
        for h in [2u16, 4] {
            b.extend(h.to_le_bytes());
        }
        b.extend([5, 0, 0, 0, 0, 0, b'A']);
        b.extend(version.to_le_bytes());
        b.extend((4 * many as u16).to_le_bytes());
        for _ in 1..many {
            b.extend(7u32.to_le_bytes());
        }
        b.extend((at("beta") + 2).to_le_bytes());
        b
    };
    put("2.bin", &zephyr(3, 33));
    put("3.bin", &flash(&zephyr(1, 18), 16, 0));
    let (code, out) = p.cli(&["crash-blobs", "in", "--elf", "a.elf"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("3 crash(es) in 3 file(s), 2 group(s)") && out.contains("1 x  alpha  (ESP-IDF, assert failed: x > 0)") && out.contains("2 x  beta  (Zephyr, CPU exception)"), "{out}");
    // A dump of another build gets no name out of this one.
    put("1.bin", &esp_dump(at("alpha") + 2, "0123456789", ""));
    put("2.bin", &zephyr(3, 32));
    let (code, out) = p.cli(&["crash-blobs", "in", "--elf", "a.elf"]);
    assert!(code == 5 && !out.contains("alpha") && out.contains("another build than this ELF: the SHA-256 of its own begins with 0123456789") && out.contains("take 128 bytes, and version 3 has 132"), "{out}");
}

#[test]
fn the_cost_of_the_math_in_an_image_and_a_float_overflow() {
    // 0.1 is a double constant and not exact in a float: the product is made in double (to double, multiply, back).
    let p = Project::new("math", &[("m.c", "float scale(float x) { return x * 0.1; }\nfloat plain(float x) { return x * 3.0f; }\nvolatile float out;\nvoid Reset_Handler(void) { out = scale(out) + plain(out); for (;;) {} }\n")]);
    // 10 * 1e38 = 1e39, over the largest 32-bit float (3.4e38) and fine in 64 bits.
    p.put("x.csv", "x\n1\n1e38\n");
    let args = ["fixed-point", "x.csv", "--b", "10", "--word", "16", "--frac", "0", "--coef-frac", "0", "--acc-bits", "32", "--round", "floor", "--overflow", "saturate", "--float32"];
    let (code, out) = p.cli(&args);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("Overflow of the 32-bit float run") && out.contains("line 3"), "{out}");

    if !tools(&["arm-none-eabi-gcc", "arm-none-eabi-strip"]) {
        return;
    }
    let build = |float: &[&str], to: &str| {
        let mut a = vec!["-mcpu=cortex-m4", "-mthumb", "-O1", "-fno-inline", "-nostartfiles", "-Wl,-e,Reset_Handler", "m.c", "-lgcc", "-o", to];
        a.extend(float);
        run("arm-none-eabi-gcc", &a, &p.root);
    };
    build(&["-mfloat-abi=soft"], "soft.elf");
    build(&["-mfloat-abi=hard", "-mfpu=fpv4-sp-d16"], "hard.elf");
    let (code, out) = p.cli(&["math-cost", "soft.elf", "--only", "scale", "--no-double"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("__aeabi_f2d x1") && out.contains("__aeabi_dmul x1") && out.contains("__aeabi_d2f x1"), "{out}");
    let (code, out) = p.cli(&["math-cost", "soft.elf", "--only", "plain", "--no-double"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("software float: __aeabi_fmul x1"), "{out}");
    let (code, out) = p.cli(&["math-cost", "hard.elf", "--only", "plain", "--no-soft-float"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("FPU instructions: 2 single, 0 double"), "{out}");
    assert_eq!(p.cli(&["math-cost", "hard.elf", "--no-soft-float"]).0, 3, "scale still calls the double routines");
    assert_eq!(p.cli(&["math-cost", "hard.elf", "--only", "gone"]).0, 5);

    // The handler calls scale: its double math is the handler's too.
    assert_eq!(p.cli(&["math-cost", "soft.elf", "--only", "Reset_Handler", "--no-double"]).0, 3);
    build(&["-mfloat-abi=soft", "-c"], "m.o");
    assert_eq!(p.cli(&["math-cost", "m.o", "--no-double"]).0, 5, "calls not linked");
    run("arm-none-eabi-strip", &["soft.elf", "-o", "bare.elf"], &p.root);
    assert_eq!(p.cli(&["math-cost", "bare.elf", "--no-double"]).0, 5, "no names");
}

/// M2 is derived from M and lies at its own [5:4]. 0x20 there is 2; at the bitOffset of M it would be read as 0. CR and SR both
/// have a list of values called V: each field gets the one of its own register or path, and one that fits both gets none.
#[test]
fn a_derived_field_lies_where_it_says_itself_and_has_the_names_of_its_own_values() {
    let list = |zero: &str, two: &str| format!("<enumeratedValues><name>V</name><enumeratedValue><name>{zero}</name><value>0</value></enumeratedValue><enumeratedValue><name>{two}</name><value>2</value></enumeratedValue></enumeratedValues>");
    let register = |name: &str, at: &str, fields: &str| format!("<register><name>{name}</name><addressOffset>{at}</addressOffset><fields>{fields}</fields></register>");
    let field = |name: &str, bit: u8, values: &str| format!("<field><name>{name}</name><bitOffset>{bit}</bitOffset><bitWidth>2</bitWidth>{values}</field>");
    let svd = format!(
        "<device><name>T</name><size>32</size><peripherals><peripheral><name>A</name><baseAddress>0x100</baseAddress><registers>{}{}{}</registers></peripheral></peripherals></device>\n",
        register("CR", "0x0", &format!("{}<field derivedFrom=\"M\"><name>M2</name><bitRange>[5:4]</bitRange></field><field derivedFrom=\"M\"><name>M3</name><bitOffset>8</bitOffset></field>", field("M", 0, &list("slow", "fast")))),
        register("SR", "0x4", &format!("{}{}", field("S", 0, &list("idle", "busy")), field("S2", 4, "<enumeratedValues derivedFrom=\"V\"/>"))),
        register("XR", "0x8", &format!("{}{}", field("X", 0, "<enumeratedValues derivedFrom=\"SR.S.V\"/>"), field("Y", 4, "<enumeratedValues derivedFrom=\"V\"/>"))),
    );
    let p = Project::new("svd-place", &[("t.svd", &svd), ("m.txt", "0x00000100: 0x00000220 0x00000020 0x00000022\n")]);
    let (code, out) = p.cli(&["peripheral", "t.svd", "A", "--dump", "m.txt"]);
    assert_eq!(code, 5, "{out}");
    for want in ["[1:0]    M = 0 (slow)", "[5:4]    M2 = 2 (fast)", "[9:8]    M3 = 2 (fast)", "S2 = 2 (busy)", "X = 2 (busy)", "Y = 2\n"] {
        assert!(out.contains(want), "{want}: {out}");
    }
    assert!(out.contains("Not checked: XR.Y: the names of its values"), "{out}");
}
