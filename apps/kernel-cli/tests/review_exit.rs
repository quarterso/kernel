//! Faults that a review found in the commands of jobs 82, 83, 84, 91, 111, 132, 142 and 150, each held here. The captures
//! are made by `fixtures/make_captures.py`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-review-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn put(d: &Path, name: &str, text: &str) {
    let p = d.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn run(d: &Path, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(args).current_dir(d).output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[track_caller]
fn gives(d: &Path, args: &[&str], code: i32, all: &[&str]) -> String {
    let (c, out) = run(d, args);
    assert_eq!(c, Some(code), "{args:?}\n{out}");
    for w in all {
        assert!(out.contains(w), "not found: {w}\n{out}");
    }
    out
}

#[test]
fn can_with_a_sender_a_little_fast_or_slow() {
    for f in ["can_fast.csv", "can_slow.csv"] {
        gives(&fixtures(), &["decode", "can", f, "--rx", "RX", "--bitrate", "500000"], 0, &["DE AD BE EF, CRC 0x4E6B", "00 00 00, CRC 0x031A"]);
    }
}

#[test]
fn nothing_of_a_capture_is_passed_over_in_silence() {
    let can = |f: &str| gives(&fixtures(), &["decode", "can", f, "--rx", "RX", "--bitrate", "500000"], if f == "can_fd.csv" { 5 } else { 3 }, &[]);
    assert!(can("can_fd.csv").contains("CAN FD"));
    assert!(can("can_glitch.csv").contains("passed over"));
    let uart = ["--rx", "RX", "--baud", "9600"];
    gives(&fixtures(), &[&["decode", "uart", "uart_neg.csv"][..], &uart].concat(), 3, &["0x55", "framing error", "0x41"]);
    gives(&fixtures(), &[&["decode", "uart", "uart_mid.csv"][..], &uart].concat(), 5, &["starts inside a byte", "0x41"]);
    gives(&fixtures(), &["decode", "i2c", "i2c_mid.csv", "--scl", "SCL", "--sda", "SDA"], 5, &["with no START before them", "read from 0x68"]);
    gives(&fixtures(), &["decode", "spi", "spi_mid.csv", "--sck", "SCK", "--mosi", "MOSI", "--cs", "CS", "--mode", "0"], 5, &["starts inside a transfer", "MOSI 0x9F 0x00"]);
}

#[test]
fn bluetooth_failures_encryption_and_reused_usb_ids() {
    gives(&fixtures(), &["sniff", "auth.btsnoop"], 3, &["authentication failed"]);
    gives(&fixtures(), &["sniff", "smp.btsnoop"], 3, &["pairing failed (reason 0x04)"]);
    gives(&fixtures(), &["sniff", "odd.btsnoop"], 5, &["kind 0x99"]);
    let out = gives(&fixtures(), &["sniff", "ble_enc.pcap"], 5, &["1 packets are encrypted"]);
    assert!(!out.contains("ATT"), "{out}");
    let (_, out) = run(&fixtures(), &["sniff", "usb_reuse.pcap"]);
    assert_eq!(out.matches("device descriptor").count(), 1, "{out}");
}

#[test]
fn a_filter_that_matches_nothing_passes_no_check() {
    let out = gives(&fixtures(), &["packets", "net.pcap", "--host", "10.9.9.9", "--fail-on", "reset"], 5, &["No packet matches"]);
    assert!(!out.contains("PASS        No reset") && !out.contains("PASS        IPv4"), "{out}");
}

#[test]
fn safe_state_sees_what_does_not_run_and_what_is_undone() {
    let d = dir("safe");
    let cases: [(&str, &str, i32); 7] = [
        ("return", "void h(void) { return; TIM1->CCR1 = 0; }\nint main(void) { h(); }\n", 3),
        ("if0", "void h(void) {\n#if 0\n TIM1->CCR1 = 0;\n#endif\n}\nint main(void) { h(); }\n", 3),
        ("later-if", "void h(int x) { TIM1->CCR1 = 0; if (x) TIM1->CCR1 = 500; }\nint main(void) { h(1); }\n", 5),
        ("forever", "void h(void) { for (;;) { wait(); } TIM1->CCR1 = 0; }\nint main(void) { h(); }\n", 3),
        ("deep", "void c(void) { TIM1->CCR1 = 9; }\nvoid b(void) { c(); }\nvoid h(void) { TIM1->CCR1 = 0; b(); }\nint main(void) { h(); }\n", 3),
        ("ifdef", "void h(void) {\n#ifdef BENCH\n TIM1->CCR1 = 0;\n#endif\n}\nint main(void) { h(); }\n", 5),
        ("good", "#define NOTE 1 /* opens\n   here */\nvoid h(void) {\n#if 0\n return;\n#else\n TIM1->CCR1 = 0;\n#endif\n}\nint main(void) { h(); }\n", 5),
    ];
    put(&d, "r.txt", "handler h\n sets TIM1->CCR1 = 0\n");
    for (name, src, code) in cases {
        put(&d, "fw.c", src);
        let (c, out) = run(&d, &["safe-state", "r.txt", "fw.c"]);
        assert_eq!(c, Some(code), "{name}\n{out}");
    }
    put(&d, "pin.c", "void h(void) { HAL_GPIO_WritePin(P, N, GPIO_PIN_RESET); HAL_GPIO_WritePin(P, N, GPIO_PIN_SET); }\nint main(void) { h(); }\n");
    put(&d, "p.txt", "handler h\n sets HAL_GPIO_WritePin(P, N, GPIO_PIN_RESET)\n");
    gives(&d, &["safe-state", "p.txt", "pin.c"], 3, &["gives it another value afterwards"]);
}

fn git(d: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new("git").args(["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"]).args(args).current_dir(d).output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned())
}

/// A repository with `sub/f` in conflict.
fn conflict(tag: &str, ours: &str, theirs: &str) -> PathBuf {
    let d = dir(tag);
    git(&d, &["init", "-q"]);
    let commit = |text: &str| {
        put(&d, "sub/f", text);
        git(&d, &["add", "."]);
        assert!(git(&d, &["commit", "-qm", "c"]).0);
    };
    commit("base\n");
    git(&d, &["switch", "-qc", "other"]);
    commit(theirs);
    git(&d, &["switch", "-q", "main"]);
    commit(ours);
    assert!(!git(&d, &["merge", "other"]).0);
    d
}

#[test]
fn a_half_edited_or_unclear_conflict_is_not_staged_or_cut() {
    let d = conflict("half", "ours\n", "theirs\n");
    for text in ["a\n=======\nb\n>>>>>>> x\n", "a\n=======\nb\n"] {
        put(&d, "sub/f", text);
        gives(&d, &["conflicts", "--file", "sub/f", "--stage"], 2, &[]);
        assert_ne!(git(&d, &["ls-files", "-u"]).1, "", "staged: {text}");
    }
    let d = conflict("divider", "title\n=======\nbody of ours\n", "theirs\n");
    let before = std::fs::read_to_string(d.join("sub/f")).unwrap();
    gives(&d, &["conflicts", "--file", "sub/f", "--take", "1=ours"], 2, &["cannot be told"]);
    assert_eq!(std::fs::read_to_string(d.join("sub/f")).unwrap(), before);
    gives(&d, &["conflicts"], 5, &["cannot be told"]);
}

#[cfg(unix)]
#[test]
fn nothing_is_written_through_a_link_or_outside_the_project() {
    use std::os::unix::fs::symlink;
    let d = conflict("link", "ours\n", "theirs\n");
    let out_of = dir("outside");
    let text = std::fs::read_to_string(d.join("sub/f")).unwrap();
    put(&out_of, "f", &text);
    std::fs::remove_dir_all(d.join("sub")).unwrap();
    symlink(&out_of, d.join("sub")).unwrap();
    gives(&d, &["conflicts", "--file", "sub/f", "--take", "1=ours"], 2, &["link"]);
    assert_eq!(std::fs::read_to_string(out_of.join("f")).unwrap(), text);

    let d = dir("writes");
    let victim = dir("victim");
    put(&victim, "v", "mine\n");
    symlink(victim.join("v"), d.join("p.csv.new")).unwrap();
    gives(&d, &["problems", "p.csv", "--add", "--id", "P-1", "--opened", "2026-09-02", "--severity", "major", "--component", "a", "--summary", "s"], 0, &[]);
    assert_eq!(std::fs::read_to_string(victim.join("v")).unwrap(), "mine\n");
    gives(&d, &["problems", "p.csv", "--add", "--id", "#12", "--opened", "2026-09-02", "--severity", "major", "--component", "a", "--summary", "s"], 2, &["may not begin with #"]);

    put(&d, "hal.h", "void f(void);\n");
    std::fs::create_dir_all(d.join("m")).unwrap();
    symlink(victim.join("new.c"), d.join("m/mock_hal.c")).unwrap();
    gives(&d, &["mocks", "hal.h", "--out", "m"], 2, &["is a link"]);
    assert!(!victim.join("new.c").exists());

    put(&victim, "docs/a.md", "a\n");
    let head = "product,release,placed,expected_use_years,support_until,keep_until,documents\n";
    let up = format!("../{}/docs", victim.file_name().unwrap().to_string_lossy());
    let full = victim.join("docs").display().to_string();
    symlink(victim.join("docs"), d.join("linked")).unwrap();
    for named in [up.as_str(), full.as_str(), "linked"] {
        put(&d, "pr.csv", &format!("{head}p,1,2026-03-01,8,2031-03-01,2036-03-01,{named}\n"));
        gives(&d, &["support", "pr.csv", "--record"], 2, &["documents folder"]);
        assert!(!victim.join("docs/MANIFEST.sha256").exists(), "{named}");
    }
}

#[test]
fn a_comment_on_a_define_line_does_not_leak_into_a_mock() {
    let d = dir("define");
    put(&d, "hal.h", "#define RATE 5 /* bytes each\n   second */\nuint8_t hal_read(void);\n");
    gives(&d, &["mocks", "hal.h", "--out", "m"], 0, &["uint8_t hal_read()"]);
    put(&d, "t.c", "#include <stdint.h>\n#include \"mock_hal.h\"\nint main(void) { mock_hal_reset(); mock_hal_read.returns = 7; return hal_read() == 7 ? 0 : 1; }\n");
    put(&d, "w.h", "#include <stdint.h>\n");
    let cc = if cfg!(windows) { "gcc" } else { "cc" };
    if !Command::new(cc).arg("--version").output().is_ok_and(|o| o.status.success()) {
        println!("skipped: {cc} not installed");
        return;
    }
    let cc = Command::new(cc).args(["-include", "w.h", "-Werror", "-I.", "-Im", "-o", "t", "t.c", "m/mock_hal.c"]).current_dir(&d).output().expect("a C compiler");
    assert!(cc.status.success(), "{}", String::from_utf8_lossy(&cc.stderr));
    assert!(Command::new(d.join("t")).status().unwrap().success());
}

#[test]
fn safe_state_never_passes_what_it_cannot_follow() {
    let d = dir("unfollowed");
    let main = "\nint main(void) { h(); }\n";
    let cases: [(&str, &str, i32); 14] = [
        ("field named abort", "void h(void) { TIM1->CCR1 = 0; st.abort = 1; TIM1->CCR1 = 500; }", 3),
        ("harmless field", "struct state st;\nvoid h(void) { TIM1->CCR1 = 0; st.abort = 1; }", 5),
        ("pointer", "void h(void) { TIM1->CCR1 = 0; fp(); }", 5),
        ("star pointer", "void h(void) { TIM1->CCR1 = 0; (*table.go)(500); }", 5),
        ("macro", "#define GO() (TIM1->CCR1 = 500)\nvoid h(void) { TIM1->CCR1 = 0; GO(); }", 5),
        ("bare macro", "void h(void) { TIM1->CCR1 = 0; MOTOR_GO; }", 5),
        ("macro register", "#define DUTY TIM1->CCR1\nvoid h(void) { TIM1->CCR1 = 0; DUTY = 500; }", 5),
        ("twice", "void go(void) { TIM1->CCR1 = 500; }\nvoid go(void) { }\nvoid h(void) { TIM1->CCR1 = 0; go(); }", 5),
        ("alias", "void h(void) { TIM1->CCR1 = 0; volatile uint32_t *p = &TIM1->CCR1; *p = 500; }", 5),
        ("block header", "int restart(void) { TIM1->CCR1 = 500; return 1; }\nvoid h(void) { TIM1->CCR1 = 0; if (restart()) {} }", 3),
        ("switch in loop", "void h(int s) { for (;;) { switch (s) { case 0: break; } } TIM1->CCR1 = 0; }", 3),
        ("callee never returns", "void halt(void) { while (1) { } }\nvoid h(void) { halt(); TIM1->CCR1 = 0; }", 3),
        ("constant loop", "void h(void) { while (!0) { } TIM1->CCR1 = 0; }", 5),
        ("loop with its own break", "void h(int s) { for (;;) { if (s) break; } TIM1->CCR1 = 0; }", 5),
    ];
    put(&d, "r.txt", "handler h\n sets TIM1->CCR1 = 0\n");
    for (name, src, code) in cases {
        put(&d, "fw.c", &format!("{src}{main}"));
        let (c, out) = run(&d, &["safe-state", "r.txt", "fw.c"]);
        assert_eq!(c, Some(code), "{name}\n{out}");
    }
    // A pin written RESET and then set through its registers.
    put(&d, "p.txt", "handler h\n sets HAL_GPIO_WritePin(GPIOA, N, GPIO_PIN_RESET)\n");
    put(&d, "fw.c", &format!("void h(void) {{ HAL_GPIO_WritePin(GPIOA, N, GPIO_PIN_RESET); GPIOA->BSRR = N; }}{main}"));
    gives(&d, &["safe-state", "p.txt", "fw.c"], 5, &["may drive the same output"]);
    put(&d, "o.txt", "handler h\n sets GPIOA->ODR &= ~N\n");
    put(&d, "fw.c", &format!("void h(void) {{ GPIOA->ODR &= ~N; GPIOA->BSRR = N; }}{main}"));
    gives(&d, &["safe-state", "o.txt", "fw.c"], 5, &["may drive the same output"]);
    // The rule writer's word for a function that is not in the sources.
    put(&d, "a.txt", "handler h\n sets TIM1->CCR1 = 0\n allow log_fault\n");
    put(&d, "fw.c", &format!("void h(void) {{ TIM1->CCR1 = 0; log_fault(); }}{main}"));
    gives(&d, &["safe-state", "a.txt", "fw.c"], 5, &["this does not prove it"]);
    gives(&d, &["safe-state", "r.txt", "fw.c"], 5, &["which is not in these sources"]);
}

#[test]
fn a_refused_l2cap_connection_is_a_failure() {
    let d = dir("l2cap");
    // btsnoop H4: one ACL packet received on handle 0x40 with a signalling frame.
    let capture = |cid: u8, command: &[u8]| {
        let mut acl = vec![2u8, 0x40, 0x20, command.len() as u8 + 4, 0, command.len() as u8, 0, cid, 0];
        acl.extend_from_slice(command);
        let mut f = b"btsnoop\0".to_vec();
        for v in [1u32, 1002, acl.len() as u32, acl.len() as u32, 1, 0] {
            f.extend(v.to_be_bytes());
        }
        f.extend(0x00DC_DDB3_0F2F_8000u64.to_be_bytes());
        f.extend(acl);
        std::fs::write(d.join("c.btsnoop"), f).unwrap();
    };
    // Connection response: dcid, scid, result 2 (PSM not supported), status.
    capture(1, &[0x03, 1, 8, 0, 0x40, 0, 0x41, 0, 2, 0, 0, 0]);
    gives(&d, &["sniff", "c.btsnoop"], 3, &["L2CAP connection refused (result 0x0002)"]);
    // LE credit based connection response: dcid, mtu, mps, credits, result 5.
    capture(5, &[0x15, 1, 10, 0, 0x40, 0, 23, 0, 23, 0, 1, 0, 5, 0]);
    gives(&d, &["sniff", "c.btsnoop"], 3, &["credit based connection refused (result 0x0005)"]);
    capture(5, &[0x15, 1, 10, 0, 0x40, 0, 23, 0, 23, 0, 1, 0, 0, 0]);
    gives(&d, &["sniff", "c.btsnoop"], 0, &[]);
    capture(5, &[0x77, 1, 0, 0]);
    gives(&d, &["sniff", "c.btsnoop"], 5, &["not read"]);
}

#[test]
fn safe_state_never_says_pass() {
    let d = dir("understood");
    let main = "\nint main(void) { h(); }\n";
    let odr = "handler h\n sets GPIOA->ODR &= ~N\n";
    let ccr = "handler h\n sets TIM1->CCR1 = 0\n";
    let pin = "handler h\n sets HAL_GPIO_WritePin(GPIOA, EN, GPIO_PIN_RESET)\n";
    let out = "handler h\n sets HAL_GPIO_WritePin(GPIOA, GPIO_PIN_3, GPIO_PIN_RESET)\n";
    let cases: [(&str, &str, &str, i32); 12] = [
        ("unbraced BSRR", odr, "void h(int x) { GPIOA->ODR &= ~N; if (x) GPIOA->BSRR = N; }", 5),
        ("unbraced macro", ccr, "#define DUTY TIM1->CCR1\nvoid h(int x) { TIM1->CCR1 = 0; if (x) DUTY = 500; }", 5),
        ("unbraced PORTB", odr, "void h(int x) { GPIOA->ODR &= ~N; if (x) PORTB |= 2; }", 5),
        ("else pointer", ccr, "void h(int x) { TIM1->CCR1 = 0; if (x) { } else *p = 500; }", 5),
        ("pin in a mask", pin, "void h(void) { HAL_GPIO_WritePin(GPIOA, EN, GPIO_PIN_RESET); HAL_GPIO_WritePin(GPIOA, EN|LED, GPIO_PIN_SET); }", 5),
        ("unknown name", ccr, "void h(void) { TIM1->CCR1 = 0; duty = 500; }", 5),
        ("again in a loop", ccr, "void h(void) { for (;;) { TIM1->CCR1 = 500; TIM1->CCR1 = 0; } }", 5),
        ("local and return", ccr, "void h(void) { TIM1->CCR1 = 0; uint32_t n = 1; n += 2; return; }", 5),
        ("the same again", ccr, "int count;\nvoid h(void) { TIM1->CCR1 = 0; count++; TIM1->CCR1 = 0; }", 5),
        ("call on the right", ccr, "int off(void) { TIM1->CCR1 = 500; return 0; }\nvoid h(void) { TIM1->CCR1 = 0; TIM1->CCR1 = off(); }", 3),
        ("increment in front", "handler h\n sets duty = 0\n", "int duty;\nvoid h(void) { duty = 0; ++duty; }", 5),
        ("another pin written out", out, "void h(void) { HAL_GPIO_WritePin(GPIOA, GPIO_PIN_3, GPIO_PIN_RESET); HAL_GPIO_WritePin(GPIOB, GPIO_PIN_3, GPIO_PIN_SET); }", 5),
    ];
    for (name, rule, src, code) in cases {
        put(&d, "r.txt", rule);
        put(&d, "fw.c", &format!("{src}{main}"));
        let (c, said) = run(&d, &["safe-state", "r.txt", "fw.c"]);
        assert_eq!(c, Some(code), "{name}\n{said}");
        assert!(!said.contains("PASS"), "{name}\n{said}");
    }
}
