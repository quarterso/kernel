//! `kernel-cli mocks`, `impact`, `problems`, `conflicts`, `safe-state` and `support` as programs, on made-up inputs.
//! The expected values are worked by hand or with python3 (days between dates, the SHA-256 of "risk\n"), and the mocks
//! and the resolved merge are held against a C compiler and git, not against the app.

use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kernel-cli-rec-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A folder where everything is trusted, and settings of this test that say so.
fn room() -> &'static Path {
    static ROOM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOM.get_or_init(|| {
        let base = std::env::temp_dir().join(format!("kernel-cli-rec-home-{}", std::process::id()));
        std::fs::create_dir_all(base.join("room")).unwrap();
        let mut s = kernel::trust::Store::default();
        s.trust(kernel::trust::entry(&base.join("room"), true).unwrap());
        for k in ["Quarter/Kernel", "Library/Application Support/Quarter/Kernel"] {
            s.write(&base.join("home").join(k)).unwrap();
        }
        base
    })
}

fn put(d: &Path, name: &str, text: &str) {
    let p = d.join(name);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn run(d: &Path, args: &[&str]) -> (Option<i32>, String) {
    run_as(&room().join("home"), d, args)
}

/// The same for a person whose settings are in `home`.
fn run_as(home: &Path, d: &Path, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(args).current_dir(d).env("HOME", home).env("XDG_CONFIG_HOME", home).env("APPDATA", home).output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[track_caller]
fn has(out: &str, all: &[&str]) {
    for w in all {
        assert!(out.contains(w), "not found: {w}\n{out}");
    }
}

const HAL: &str = r#"#ifndef HAL_H
#define HAL_H
#include <stdint.h>
/* A driver header, made up. */
typedef struct { int gain; } adc_config_t;
typedef void (*done_cb)(int);
#ifdef __cplusplus
extern "C" {
#endif
extern void hal_init(void);
uint16_t hal_adc_read(uint8_t channel);
int hal_uart_send(const uint8_t *data, const uint32_t len);
void hal_config(const adc_config_t *cfg);
void hal_on_done(done_cb cb);
static inline int hal_twice(int x) { return 2 * x; }
int hal_log(const char *fmt, ...);
void hal_raw(void (*isr)(void));
#ifdef __cplusplus
}
#endif
#endif
"#;

/// A test of firmware logic as a person writes it: the mean of three readings goes out over the UART.
const APP_TEST: &str = r#"#include <stdio.h>
#include "mock_hal.h"
static void send_mean(void) {
    uint8_t m = (uint8_t)((hal_adc_read(2) + hal_adc_read(2) + hal_adc_read(2)) / 3);
    hal_uart_send(&m, 1);
}
int main(void) {
    mock_hal_reset();
    mock_hal_adc_read.returns_in_turn[0] = 10;
    mock_hal_adc_read.returns_in_turn[1] = 20;
    mock_hal_adc_read.returns_n = 2;
    mock_hal_adc_read.returns = 60;
    send_mean();
    hal_init();
    printf("%u %u %u %u %u %u\n", mock_hal_adc_read.calls, mock_hal_adc_read.saw_channel[2], mock_hal_uart_send.calls,
           (unsigned)mock_hal_uart_send.saw_len[0], *mock_hal_uart_send.saw_data[0], mock_hal_init.calls);
    return 0;
}
"#;

#[test]
fn mocks_of_a_header_build_and_answer_a_test() {
    let d = dir("mocks");
    put(&d, "hal.h", HAL);
    let (code, out) = run(&d, &["mocks", "hal.h", "--out", "mocks"]);
    assert_eq!(code, Some(5), "{out}");
    has(&out, &["hal_adc_read is mocked: uint16_t hal_adc_read(uint8_t channel)", "hal_on_done is mocked", "Not checked hal_twice is mocked", "Not checked hal_log is mocked", "Not checked hal_raw is mocked"]);
    put(&d, "app_test.c", APP_TEST);
    let cc = if cfg!(windows) { "gcc" } else { "cc" };
    if !Command::new(cc).arg("--version").output().is_ok_and(|o| o.status.success()) {
        println!("skipped: {cc} not installed");
        return;
    }
    let cc = Command::new(cc).args(["-Wall", "-Werror", "-I.", "-Imocks", "-o", "t", "app_test.c", "mocks/mock_hal.c"]).current_dir(&d).output().expect("a C compiler");
    assert!(cc.status.success(), "{}", String::from_utf8_lossy(&cc.stderr));
    let t = Command::new(d.join("t")).output().unwrap();
    // (10 + 20 + 60) / 3 = 30, sent as one byte.
    assert_eq!(String::from_utf8_lossy(&t.stdout).replace("\r\n", "\n"), "3 2 1 1 30 1\n");
    // A file of one's own is not written over.
    put(&d, "mocks/mock_hal.c", "mine\n");
    assert_eq!(run(&d, &["mocks", "hal.h", "--out", "mocks"]).0, Some(2));
    assert_eq!(std::fs::read_to_string(d.join("mocks/mock_hal.c")).unwrap(), "mine\n");
}

#[test]
fn a_changed_requirement_gives_its_work_and_tests() {
    let d = dir("impact");
    put(&d, "old.csv", "id,text\nR1,Off within 10 ms\nR2,Fed by the main loop\nR3,Old thing\n");
    put(&d, "new.csv", "id,text\nR1,Off within 5 ms\nR2,Fed by the main loop\nR4,Log each fault\n");
    put(&d, "links.csv", "requirement,kind,target\nR1,code,brake.c::off\nR1,test,t_brake.c::off_in_time\nR2,code,brake.c::feed\nR2,test,t_wd.c::feeds\n");
    put(&d, "brake.c", "void off(void){} void feed(void){}\n");
    put(&d, "t_brake.c", "\n");
    put(&d, "t_wd.c", "\n");
    let (code, out) = run(&d, &["impact", "old.csv", "new.csv", "--links", "links.csv", "--plan", "plan.md"]);
    // R3 is gone with no link (fine), R4 is new with no link (fail), R1 changed and has both.
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["R1 (changed): text: \"Off within 10 ms\" is now \"Off within 5 ms\". code: brake.c::off; tests: t_brake.c::off_in_time", "No code link", "a test is to be written", "files to work on: brake.c", "tests to run again (same code): t_wd.c::feeds (of R2)"]);
    let plan = std::fs::read_to_string(d.join("plan.md")).unwrap();
    has(&plan, &["## R1 (changed)", "- [ ] Change brake.c::off", "- [ ] Update and run t_brake.c::off_in_time", "- [ ] R2: t_wd.c::feeds", "- [ ] Write a test and add the link"]);
    let (code, _) = run(&d, &["impact", "old.csv", "old.csv", "--links", "links.csv"]);
    assert_eq!(code, Some(0));
}

fn git(d: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new("git").args(["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", "-c", "core.autocrlf=false"]).args(args).current_dir(d).output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned())
}

#[test]
fn problem_reports_are_kept_closed_with_their_fix_and_counted() {
    let d = dir("problems");
    git(&d, &["init", "-q"]);
    put(&d, "fix.c", "1\n");
    git(&d, &["add", "."]);
    assert!(git(&d, &["commit", "-qm", "fix"]).0);
    let hash = git(&d, &["rev-parse", "--short=10", "HEAD"]).1.trim().to_string();
    let add = |id: &str, day: &str, sev: &str, comp: &str| run(&d, &["problems", "p.csv", "--add", "--id", id, "--opened", day, "--severity", sev, "--component", comp, "--summary", "Made up"]);
    assert_eq!(add("P-1", "2026-09-02", "major", "uart").0, Some(0));
    assert_eq!(add("P-2", "2026-10-05", "critical", "pump").0, Some(0));
    assert_eq!(add("P-2", "2026-10-05", "critical", "pump").0, Some(2));
    // A commit that is not in the repository closes nothing.
    let close = |h: &str| run(&d, &["problems", "p.csv", "--close", "P-1", "--closed", "2026-09-10", "--fix-commit", h, "--change", "PR 12", "--verified-by", "AM"]);
    let (code, out) = close("0000000000");
    assert_eq!(code, Some(2), "{out}");
    assert_eq!(close(&hash).0, Some(0));
    let (code, out) = run(&d, &["problems", "p.csv", "--today", "2026-10-20", "--max-open", "critical=7"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["closed 2026-09-10 after 8 days", "open 15 days. May be open 7 days", "2026-09: 1 opened, 1 closed, 0 open at the end", "2026-10: 1 opened, 0 closed, 1 open at the end", "component pump: 1 reports, 1 open", "mean days to close: 8"]);
    assert_eq!(run(&d, &["problems", "p.csv", "--today", "2026-10-12", "--max-open", "critical=7"]).0, Some(0));
    // A day that has not come yet closes nothing: P-1 was closed on 2026-09-10.
    put(&d, "later.csv", &std::fs::read_to_string(d.join("p.csv")).unwrap().replace("2026-09-10", "2036-09-10"));
    let (code, out) = run(&d, &["problems", "later.csv", "--today", "2026-10-12", "--max-open", "critical=7"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["is after today 2026-10-12"]);
    // With no limit for its severity an open report is Not checked, however old.
    let (code, out) = run(&d, &["problems", "p.csv", "--today", "2027-10-12"]);
    assert_eq!(code, Some(5), "{out}");
    has(&out, &["gives no limit for critical"]);
}

#[test]
fn a_merge_conflict_is_listed_resolved_and_staged() {
    let d = room().join("room/conflicts");
    std::fs::create_dir_all(&d).unwrap();
    git(&d, &["init", "-q"]);
    let file = |a: &str, b: &str| format!("int rate = {a};\n\n\n\n\n\nint pins = {b};\n");
    put(&d, "c.c", &file("1", "1"));
    git(&d, &["add", "."]);
    assert!(git(&d, &["commit", "-qm", "base"]).0);
    git(&d, &["switch", "-qc", "other"]);
    put(&d, "c.c", &file("3", "30"));
    git(&d, &["commit", "-qam", "theirs"]);
    git(&d, &["switch", "-q", "main"]);
    put(&d, "c.c", &file("2", "20"));
    git(&d, &["commit", "-qam", "ours"]);
    assert!(!git(&d, &["merge", "other"]).0, "a conflict was wanted");
    let (code, out) = run(&d, &["conflicts"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["c.c place 1 (line 1)", "int rate = 2;", "int rate = 3;", "c.c place 2", "2 places in conflict"]);
    // Staging with a place left is refused and writes nothing.
    let before = std::fs::read_to_string(d.join("c.c")).unwrap();
    assert_eq!(run(&d, &["conflicts", "--file", "c.c", "--take", "1=ours", "--stage"]).0, Some(2));
    assert_eq!(std::fs::read_to_string(d.join("c.c")).unwrap(), before);
    // A folder that nobody trusted: `git add` would run its filters. Nothing is written either.
    let (code, out) = run_as(&d.join("nobody"), &d, &["conflicts", "--file", "c.c", "--take", "1=ours,2=theirs", "--stage"]);
    assert_eq!(code, Some(2), "{out}");
    has(&out, &[kernel::trust::ASK]);
    assert_eq!(std::fs::read_to_string(d.join("c.c")).unwrap(), before);
    let (code, out) = run(&d, &["conflicts", "--file", "c.c", "--take", "1=ours,2=theirs", "--stage"]);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(std::fs::read_to_string(d.join("c.c")).unwrap(), file("2", "30"));
    assert_eq!(git(&d, &["ls-files", "-u"]).1, "");
    let (code, out) = run(&d, &["conflicts"]);
    assert_eq!(code, Some(0), "{out}");
}

const FW: &str = r#"#include "hal.h"
static void motor_off(void) { TIM1->CCR1 = 0; HAL_GPIO_WritePin(EN_Port, EN_Pin, GPIO_PIN_RESET); }
void on_command_timeout(void) {
    /* stop first */
    motor_off();
    log_fault();
}
void on_overheat(int t) { if (t > 90) { TIM1->CCR1 = 0; } }
void on_stall(void) { TIM1->CCR1 = 0; TIM1->CCR1 = 500; }
int main(void) {
    HAL_IWDG_Init(&hiwdg);
    motor_off();
    watch(on_command_timeout, on_overheat, on_stall);
}
"#;

#[test]
fn safe_state_of_each_handler() {
    let d = dir("safe");
    put(&d, "fw.c", FW);
    put(&d, "ok.txt", "handler on_command_timeout\n  sets TIM1->CCR1 = 0\n  sets HAL_GPIO_WritePin(EN_Port, EN_Pin, GPIO_PIN_RESET)\n  allow log_fault\n");
    let (code, out) = run(&d, &["safe-state", "ok.txt", "fw.c"]);
    assert_eq!(code, Some(5), "{out}");
    has(&out, &["this does not prove it"]);
    assert!(!out.contains("PASS"), "{out}");
    put(&d, "bad.txt", "handler on_stall\n sets TIM1->CCR1 = 0\nhandler main\n sets motor_off() before HAL_IWDG_Init\nhandler HardFault_Handler\n sets TIM1->CCR1 = 0\n");
    let (code, out) = run(&d, &["safe-state", "bad.txt", "fw.c"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["gives it another value afterwards", "It stands only after that", "it is not defined in these sources"]);
    put(&d, "maybe.txt", "handler on_overheat\n sets TIM1->CCR1 = 0\n");
    let (code, out) = run(&d, &["safe-state", "maybe.txt", "fw.c"]);
    assert_eq!(code, Some(5), "{out}");
    has(&out, &["under a condition"]);
}

#[test]
fn support_periods_and_the_kept_documents() {
    let d = dir("support");
    put(&d, "docs/pump/risk.md", "risk\n");
    put(&d, "p.csv", "product,release,placed,expected_use_years,support_until,keep_until,documents\npump,2.1,2026-03-01,8,2031-03-01,2036-03-01,docs/pump\n");
    let (code, out) = run(&d, &["support", "p.csv", "--today", "2031-02-27"]);
    assert_eq!(code, Some(5), "{out}");
    has(&out, &["to 2031-03-01, at least to 2031-03-01 (5 years from 2026-03-01)", "to 2036-03-01, at least to 2036-03-01", "1 files and no MANIFEST.sha256", "supported for 2 more days"]);
    let (code, out) = run(&d, &["support", "p.csv", "--record", "--require", "risk.md"]);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(std::fs::read_to_string(d.join("docs/pump/MANIFEST.sha256")).unwrap(), "357ec2d8f14a4ef0b526154abf5e031651402059ca73a2e9b2ed597f1bd0c15c  risk.md\n");
    put(&d, "docs/pump/risk.md", "risk changed\n");
    let (code, out) = run(&d, &["support", "p.csv"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["risk.md was changed"]);
    put(&d, "short.csv", "product,release,placed,expected_use_years,support_until,keep_until,documents\npump,1.0,2026-03-01,3,2029-02-28,2035-01-01,docs/none\n");
    let (code, out) = run(&d, &["support", "short.csv"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["at least to 2029-03-01 (the expected use of 3 years", "at least to 2036-03-01", "the documents folder is not there"]);
}
