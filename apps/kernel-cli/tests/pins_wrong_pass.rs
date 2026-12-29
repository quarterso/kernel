//! Row 79: "agrees with the board" must not be said of pins that were not looked at.

use std::path::PathBuf;
use std::process::Command;

const BOARD: &str = r#"(kicad_pcb (version 20240108) (net 1 "/IMU_CS") (net 2 "/LED")
  (footprint "ESP32" (layer "F.Cu") (property "Reference" "U1" (at 0 0)) (property "Value" "ESP32-S3-WROOM-1" (at 0 0))
    (pad "8" smd rect (net 1 "/IMU_CS") (pinfunction "GPIO5")) (pad "9" smd rect (net 2 "/LED") (pinfunction "GPIO9"))))
"#;

const RIGHT: &str = "#define PIN_IMU_CS 5\n#define LED_PIN 9\n";

struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Project {
        let d = std::env::temp_dir().join(format!("kernel-pins-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("board.kicad_pcb"), BOARD).unwrap();
        Project(d)
    }

    fn run(&self, header: &str, more: &str) -> (i32, String) {
        std::fs::write(self.0.join("pins.h"), header).unwrap();
        std::fs::write(self.0.join("other.h"), more).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["pins", "--repo"]).arg(&self.0).output().unwrap();
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_wrong_pin_in_another_spelling_is_not_passed_over() {
    let p = Project::new("spelling");
    for wrong in ["#define PIN_IMU_CS GPIO_NUM_4\n", "#define PIN_IMU_CS 0x04\n", "static const gpio_num_t PIN_IMU_CS = GPIO_NUM_4;\n", "#define PIN_IMU_CS 4/* chip select */\n", "int imuCsPin = 4;\n", "uint8_t IMU_CS_PIN = 4;\n", "\u{feff}#define PIN_IMU_CS 4\n", "#define PIN_IMU_CS (gpio_num_t)4\n", "static const gpio_num_t PIN_IMU_CS = (gpio_num_t)4;\n"] {
        let (code, out) = p.run(RIGHT, wrong);
        assert_eq!(code, 3, "{wrong:?}: {out}");
    }
    // A value that Kernel cannot work out is Not checked.
    for open in ["#define PIN_IMU_CS (BASE + 1)\n", "const int IMU_CS = 4, SPARE = 7;\n", "#define IMU_CS_PIN LED_PIN\n"] {
        let (code, out) = p.run(RIGHT, open);
        assert!(code == 5 && out.contains("IMU_CS"), "{open:?}: {out}");
    }
    // And the same pin in those spellings agrees, as does another name for a pin that is checked.
    for right in ["#define PIN_IMU_CS GPIO_NUM_5\n", "static const gpio_num_t PIN_IMU_CS = (GPIO_NUM_5);\n", "#define PIN_IMU_CS 0x05U\n", "#define IMU_CS_PIN PIN_IMU_CS\n", "int imuCsPin = 5;\n", "const char *LED_NAME = \"LED\";\nint led = 0;\n", "static bool led = false;\n", "#define PIN_IMU_CS ((gpio_num_t) 5)\n"] {
        let (code, out) = p.run(RIGHT, right);
        assert_eq!(code, 0, "{right:?}: {out}");
    }
}

/// A plain variable that is checked also stands for its net.
#[test]
fn a_pin_in_a_plain_variable_names_its_net() {
    let p = Project::new("plain");
    let (code, out) = p.run("#define PIN_IMU_CS 5\n", "int ledPin = 9;\n");
    assert!(code == 0 && out.contains("2 agree with the board"), "{out}");
}

#[test]
fn a_pin_that_is_commented_out_neither_agrees_nor_differs() {
    let p = Project::new("comment");
    for gone in ["/*\n#define LED_PIN 9\n*/\n", "#if 0\n#define LED_PIN 9\n#endif\n", "#if 0\n#ifdef X\n#endif\n#define LED_PIN 9\n#endif\n"] {
        let (code, out) = p.run("#define PIN_IMU_CS 5\n", gone);
        assert!(code == 5 && out.contains("Net LED"), "{gone:?}: {out}");
    }
    let (code, out) = p.run(RIGHT, "/* before the new board:\n#define LED_PIN 2\n*/\n#if 0\n#define PIN_IMU_CS 1\n#else\n#define PIN_IMU_CS 5\n#endif\n");
    assert_eq!(code, 0, "{out}");
    // Marks of a comment inside a text or behind // open nothing.
    let (code, out) = p.run(RIGHT, "const char *a = \"/*\"; // /*\n#define PIN_IMU_CS 4\n");
    assert_eq!(code, 3, "{out}");
}

#[test]
fn headers_of_every_usual_ending_are_read() {
    let p = Project::new("endings");
    for name in ["more.hh", "more.hxx", "more.cxx", "more.inl"] {
        std::fs::write(p.0.join(name), "#define PIN_IMU_CS 4\n").unwrap();
        let (code, out) = p.run(RIGHT, "");
        assert_eq!(code, 3, "{name}: {out}");
        std::fs::remove_file(p.0.join(name)).unwrap();
    }
}

#[test]
fn a_project_with_more_files_than_are_looked_at_does_not_pass() {
    let p = Project::new("many");
    let many = p.0.join("assets");
    std::fs::create_dir_all(&many).unwrap();
    for i in 0..20_000 {
        std::fs::File::create(many.join(format!("{i:05}.dat"))).unwrap();
    }
    let (code, out) = p.run(RIGHT, "");
    assert!(code == 5 && out.contains("more files"), "{out}");
}
