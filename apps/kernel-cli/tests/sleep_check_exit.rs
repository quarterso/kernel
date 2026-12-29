//! Row 88 through the program, on C written here. Each answer follows from reading the source below.

use std::process::Command;

fn run(name: &str, c: &str) -> (i32, String) {
    let d = std::env::temp_dir().join(format!("kernel-sleep-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("m.c"), c).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).current_dir(&d).args(["sleep-check", "m.c"]).output().unwrap();
    let _ = std::fs::remove_dir_all(&d);
    (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}

fn count(out: &str, word: &str) -> usize {
    out.lines().filter(|l| l.starts_with(word)).count()
}

#[test]
fn row_88_an_esp32_needs_a_wake_source_before_it_sleeps() {
    let (code, out) = run("a", "void app_main(void) {\n  ESP_ERROR_CHECK(esp_sleep_enable_timer_wakeup(1000000));\n  esp_deep_sleep_start();\n}\n");
    assert_eq!((code, count(&out, "PASS")), (0, 1), "{out}");
    let (code, out) = run("b", "void app_main(void) {\n  esp_deep_sleep_start();\n}\n");
    assert_eq!((code, count(&out, "FAIL")), (3, 1), "{out}");
    // Under a condition, in a block of its own, or in another function: not a pass.
    for (n, c) in [
        ("c", "void app_main(void) {\n  if (x) esp_sleep_enable_timer_wakeup(1);\n  esp_deep_sleep_start();\n}\n"),
        ("d", "void app_main(void) {\n  if (x) {\n    esp_sleep_enable_timer_wakeup(1);\n  }\n  esp_deep_sleep_start();\n}\n"),
        ("e", "static void setup(void) { esp_sleep_enable_timer_wakeup(1); }\nvoid app_main(void) {\n  setup();\n  esp_deep_sleep_start();\n}\n"),
        ("f", "void app_main(void) {\n#ifdef TIMER\n  esp_sleep_enable_timer_wakeup(1);\n#endif\n  esp_deep_sleep_start();\n}\n"),
    ] {
        let (code, out) = run(n, c);
        assert_eq!((code, count(&out, "PASS"), count(&out, "Not checked")), (5, 0, 1), "{out}");
    }
}

#[test]
fn row_88_stm32_and_avr() {
    let (code, out) = run("g", "void idle(void) {\n  HAL_PWR_EnterSTOPMode(PWR_LOWPOWERREGULATOR_ON, PWR_STOPENTRY_WFI);\n  SystemClock_Config();\n}\n");
    assert_eq!((code, count(&out, "PASS")), (0, 1), "{out}");
    let (code, out) = run("h", "void idle(void) {\n  HAL_PWR_EnterSTOPMode(0, 0);\n}\n");
    assert!(code == 3 && out.contains("internal oscillator"), "{out}");
    let (code, out) = run("i", "void idle(void) {\n  HAL_SuspendTick();\n  HAL_PWR_EnterSLEEPMode(0, 0);\n}\n");
    assert_eq!((code, count(&out, "PASS"), count(&out, "FAIL")), (3, 1, 1), "{out}");
    let (code, out) = run("j", "void off(void) {\n  cli();\n  sleep_enable();\n  sei();\n  sleep_cpu();\n}\n");
    assert_eq!((code, count(&out, "PASS")), (0, 1), "{out}");
    let (code, out) = run("k", "void off(void) {\n  cli();\n  sleep_cpu();\n}\n");
    assert_eq!((code, count(&out, "FAIL")), (3, 1), "{out}");
    let (code, out) = run("l", "void idle(void) {\n  __WFI();\n}\n");
    assert_eq!((code, count(&out, "PASS")), (5, 0), "{out}");
    let (code, out) = run("m", "int main(void) { return 0; }\n");
    assert!(code == 5 && out.contains("No call that puts the chip to sleep"), "{out}");
}

#[test]
fn row_88_a_wake_source_that_is_taken_away_again_is_no_pass() {
    let (code, out) = run("n", "void app_main(void) {\n  esp_sleep_enable_timer_wakeup(1);\n  esp_sleep_disable_wakeup_source(ESP_SLEEP_WAKEUP_ALL);\n  esp_deep_sleep_start();\n}\n");
    assert_eq!((code, count(&out, "PASS"), count(&out, "Not checked")), (5, 0, 1), "{out}");
    assert!(out.contains("at line 3"), "{out}");
    // All off first, and then one on, as the examples of ESP-IDF do.
    let (code, out) = run("o", "void app_main(void) {\n  esp_sleep_disable_wakeup_source(ESP_SLEEP_WAKEUP_ALL);\n  esp_sleep_enable_timer_wakeup(1);\n  esp_deep_sleep_start();\n}\n");
    assert_eq!((code, count(&out, "PASS")), (0, 1), "{out}");
    let (code, out) = run("p", "void app_main(void) {\n  esp_sleep_disable_wakeup_source(ESP_SLEEP_WAKEUP_ALL);\n  esp_deep_sleep_start();\n}\n");
    assert_eq!((code, count(&out, "FAIL")), (3, 1), "{out}");
}
