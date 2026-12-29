//! Upload and watch, with stand-in tools: no board is on the test machine. Each stand-in is a small shell script named
//! as the real tool, put first on the path. It writes down how it was called and prints what the real tool prints.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use kernel::upload::{self, Outcome, Shell, Tool};
use quarter_compat::ProjectSetup;

struct Place {
    root: PathBuf,
    bin: PathBuf,
}

/// A folder where everything is trusted, and settings of this test that say so: an upload line is the project's own
/// program, and `trust_doors.rs` holds that it waits.
fn room() -> PathBuf {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let base = std::env::temp_dir().join(format!("kernel-upload-{}", std::process::id()));
    ONCE.call_once(|| {
        std::fs::create_dir_all(base.join("room")).unwrap();
        let mut s = kernel::trust::Store::default();
        s.trust(kernel::trust::entry(&base.join("room"), true).unwrap());
        s.write(&base.join("settings")).unwrap();
        kernel::trust::set_settings(&base.join("settings"));
    });
    base.join("room")
}

impl Place {
    fn new(name: &str) -> Place {
        let root = room().join(name);
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join(".stand-in");
        std::fs::create_dir_all(&bin).unwrap();
        Place { root, bin }
    }

    fn file(&self, name: &str, text: &str) -> &Place {
        std::fs::write(self.root.join(name), text).unwrap();
        self
    }

    /// A stand-in for `program`: it writes its arguments to `called`, prints `says` and ends with `code`.
    fn tool(&self, program: &str, says: &str, code: i32) -> &Place {
        let script = format!("#!/bin/sh\necho \"$@\" > \"{}/called\"\ncat <<'SAID'\n{says}\nSAID\nexit {code}\n", self.root.display());
        let path = self.bin.join(program);
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        self
    }

    fn plan(&self) -> upload::Plan {
        upload::plan(&ProjectSetup::load(&self.root).tasks, &self.root).expect("an upload plan")
    }

    fn path(&self, with_bin: bool) -> Vec<(String, String)> {
        // Only the system's own folders besides the stand-ins, so a real pio on the test machine is never found.
        let base = "/usr/bin:/bin";
        vec![("PATH".into(), if with_bin { format!("{}:{base}", self.bin.display()) } else { base.into() })]
    }

    fn run(&self, port: Option<&str>, boards: &[&str]) -> upload::Done {
        let boards: Vec<String> = boards.iter().map(|b| b.to_string()).collect();
        upload::run(&self.plan(), port, &boards, &Shell::plain(), &self.path(true), Duration::from_secs(30), &AtomicBool::new(false), |_| {})
    }

    fn called(&self) -> String {
        std::fs::read_to_string(self.root.join("called")).unwrap_or_default().trim().to_string()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn pio(p: &Place) -> &Place {
    p.file("platformio.ini", "[env:uno]\nplatform = atmelavr\nboard = uno\nframework = arduino\nmonitor_speed = 9600 ; the sketch's\n")
}

#[test]
fn platformio_uploads_to_the_port_and_says_so_in_its_words() {
    let p = Place::new("pio-ok");
    pio(&p).tool("pio", "Processing uno\nConfiguring upload protocol...\nUploading .pio/build/uno/firmware.hex\navrdude: 924 bytes of flash verified\n========== [SUCCESS] Took 3.20 seconds ==========", 0);
    let plan = p.plan();
    assert_eq!((plan.tool, plan.speed, plan.speed_from.as_deref()), (Tool::PlatformIo, 9600, Some("platformio.ini")));
    let mut seen = vec![];
    let boards = vec!["/dev/ttyACM0".to_string()];
    let d = upload::run(&plan, Some("/dev/ttyACM0"), &boards, &Shell::plain(), &p.path(true), Duration::from_secs(30), &AtomicBool::new(false), |l| seen.push(l.to_string()));
    assert_eq!(p.called(), "run --target upload --upload-port /dev/ttyACM0");
    assert_eq!(d.outcome, Outcome::Uploaded { sign: "avrdude: 924 bytes of flash verified".into() });
    assert!(d.outcome.good() && d.outcome.watch());
    assert_eq!(d.port.as_deref(), Some("/dev/ttyACM0"));
    assert!(seen.iter().any(|l| l.contains("Uploading")), "the lines came as they were printed: {seen:?}");
}

#[test]
fn the_port_the_tool_found_is_the_one_watched() {
    let p = Place::new("pio-auto");
    pio(&p).tool("pio", "Looking for upload port...\nAuto-detected: /dev/ttyUSB1\nUploading .pio/build/uno/firmware.hex\navrdude: 924 bytes of flash verified", 0);
    let d = p.run(None, &["/dev/ttyUSB0", "/dev/ttyUSB1"]);
    assert_eq!(p.called(), "run --target upload");
    assert_eq!(d.port.as_deref(), Some("/dev/ttyUSB1"));
    assert!(d.outcome.good());
}

#[test]
fn no_board_a_busy_port_and_a_failed_build_are_told_apart() {
    let p = Place::new("pio-fail");
    pio(&p);
    p.tool("pio", "Uploading .pio/build/uno/firmware.hex\navrdude: ser_open(): can't open device \"/dev/ttyACM0\": No such file or directory\n*** [upload] Error 1", 1);
    assert!(matches!(p.run(Some("/dev/ttyACM0"), &[]).outcome, Outcome::NoBoard(_)));
    p.tool("pio", "A fatal error occurred: Could not open /dev/ttyACM0, the port is busy or doesn't exist.\n([Errno 16] could not open port /dev/ttyACM0: [Errno 16] Device or resource busy: '/dev/ttyACM0')", 1);
    let busy = p.run(Some("/dev/ttyACM0"), &["/dev/ttyACM0"]).outcome;
    assert!(matches!(busy, Outcome::PortBusy(_)), "{busy:?}");
    assert!(busy.detail().contains("Another program holds the port"));
    p.tool("pio", "Compiling .pio/build/uno/src/main.cpp.o\nsrc/main.cpp:9:1: error: expected ';' before '}' token\n*** [.pio/build/uno/src/main.cpp.o] Error 1\n========== [FAILED] Took 1.20 seconds ==========", 1);
    let build = p.run(Some("/dev/ttyACM0"), &["/dev/ttyACM0"]).outcome;
    assert_eq!(build, Outcome::BuildFailed("src/main.cpp:9:1: error: expected ';' before '}' token".into()));
    assert!(!build.watch());
}

#[test]
fn ending_well_without_a_sign_is_not_checked_and_never_success() {
    let p = Place::new("pio-quiet");
    pio(&p).tool("pio", "Processing uno\n========== [SUCCESS] Took 0.90 seconds ==========", 0);
    let d = p.run(Some("/dev/ttyACM0"), &["/dev/ttyACM0"]);
    assert_eq!(d.outcome, Outcome::NotChecked);
    assert!(!d.outcome.good());
    assert_eq!(d.outcome.title(), "Upload not checked");
}

#[test]
fn a_missing_tool_is_named() {
    let p = Place::new("pio-missing");
    pio(&p);
    let d = upload::run(&p.plan(), None, &[], &Shell::plain(), &p.path(false), Duration::from_secs(30), &AtomicBool::new(false), |_| {});
    assert!(matches!(d.outcome, Outcome::Missing(_)), "{:?}", d.outcome);
}

#[test]
fn esp_idf_flashes_without_its_own_monitor() {
    let p = Place::new("idf");
    p.file("CMakeLists.txt", "cmake_minimum_required(VERSION 3.16)\ninclude($ENV{IDF_PATH}/tools/cmake/project.cmake)\nproject(blink)\n")
        .file("sdkconfig", "CONFIG_ESPTOOLPY_MONITOR_BAUD=74880\n")
        .tool("idf.py", "Serial port /dev/ttyUSB0\nConnecting....\nWrote 215040 bytes at 0x00010000 in 2.6 seconds\nHash of data verified.\nLeaving...\nHard resetting via RTS pin...\nDone", 0);
    let plan = p.plan();
    assert_eq!((plan.tool, plan.speed), (Tool::EspIdf, 74_880));
    let d = p.run(Some("/dev/ttyUSB0"), &["/dev/ttyUSB0"]);
    assert_eq!(p.called(), "-p /dev/ttyUSB0 flash");
    assert_eq!(d.outcome, Outcome::Uploaded { sign: "Hash of data verified.".into() });
}

#[test]
fn arduino_builds_then_uploads_and_reads_the_speed_from_the_sketch() {
    let p = Place::new("arduino");
    p.file("blink.ino", "void setup() { Serial.begin(57600); }\nvoid loop() {}\n")
        .file("sketch.yaml", "default_fqbn: arduino:avr:uno\n")
        .tool("arduino-cli", "Sketch uses 924 bytes (2%) of program storage space.\navrdude: 924 bytes of flash verified", 0);
    let plan = p.plan();
    assert_eq!((plan.tool, plan.speed), (Tool::Arduino, 57_600));
    assert!(p.run(Some("/dev/ttyACM0"), &["/dev/ttyACM0"]).outcome.good());
    assert_eq!(p.called(), "compile --upload -p /dev/ttyACM0");
}

#[test]
fn west_and_cargo_embed_load_through_a_probe_without_the_port() {
    let p = Place::new("west");
    p.file("CMakeLists.txt", "find_package(Zephyr REQUIRED HINTS $ENV{ZEPHYR_BASE})\nproject(app)\n")
        .tool("west", "-- runners.nrfjprog: Flashing file: build/zephyr/zephyr.hex\n-- runners.nrfjprog: Board with serial number 683000000 flashed successfully.", 0);
    assert_eq!(p.plan().tool, Tool::West);
    assert!(p.run(Some("/dev/ttyACM0"), &["/dev/ttyACM0"]).outcome.good());
    assert_eq!(p.called(), "flash");

    let r = Place::new("embed");
    r.file("Embed.toml", "[default.general]\nchip = \"nRF52840_xxAA\"\n").tool("cargo", "Error: No connected probes were found.", 1);
    assert_eq!(r.plan().tool, Tool::CargoEmbed);
    assert!(matches!(r.run(None, &[]).outcome, Outcome::NoBoard(_)));
    assert_eq!(r.called(), "embed --release");
}

#[test]
fn a_project_without_a_flash_task_has_no_plan() {
    let p = Place::new("none");
    p.file("Makefile", "all:\n\tcc main.c\n");
    assert!(upload::plan(&ProjectSetup::load(&p.root).tasks, &p.root).is_none());
}

#[test]
fn a_hanging_upload_is_stopped_with_what_it_started() {
    let p = Place::new("hang");
    pio(&p);
    std::fs::write(p.bin.join("pio"), "#!/bin/sh\necho Uploading\nsleep 30 &\nwait\n").unwrap();
    std::fs::set_permissions(p.bin.join("pio"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let began = Instant::now();
    let d = upload::run(&p.plan(), None, &[], &Shell::plain(), &p.path(true), Duration::from_secs(1), &AtomicBool::new(false), |_| {});
    assert_eq!(d.outcome, Outcome::TooLong(Duration::from_secs(1)));
    assert!(began.elapsed() < Duration::from_secs(10), "took {:?}", began.elapsed());
    assert!(!d.outcome.watch());
    let stopped = upload::run(&p.plan(), None, &[], &Shell::plain(), &p.path(true), Duration::from_secs(30), &AtomicBool::new(true), |_| {});
    assert_eq!(stopped.outcome, Outcome::Stopped);
}
