//! Jobs 76, 78, 80, 100, 115, 120, 131, 139, 141, 143, 151 through the program. Every input is made up. Each expected
//! answer is worked out here by hand, in the comments.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let p = std::env::temp_dir().join(format!("kjd-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Dir(p)
    }
    fn file(&self, name: &str, text: &str) -> String {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A real ELF that is kept in this repository: some hundred bytes of flash, and a function `start`. The program of the test
/// itself is one only on Linux.
const ELF: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/elf-size/tests/data/gnu-x64-v1.elf");

fn run(args: &[&str]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(args).output().unwrap();
    (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
}

fn expect(args: &[&str], code: i32, holds: &[&str]) -> String {
    let (c, text) = run(args);
    assert_eq!(c, code, "{args:?}\n{text}");
    for h in holds {
        assert!(text.contains(h), "{h} is not in:\n{text}");
    }
    text
}

/// Whether a test may go on to what needs `gcc` or `g++`. On Linux and macOS they have to be there. A Windows computer may have
/// neither: then the program has to say Not checked, never PASS, and the log says aloud what is not proven here.
fn compiler(program: &str, args: &[&str]) -> bool {
    if Command::new(program).arg("--version").output().is_ok_and(|o| o.status.success()) {
        return true;
    }
    assert!(cfg!(windows), "{program} is not on this computer");
    if !args.is_empty() {
        expect(args, 5, &["Not checked", "is not installed"]);
    }
    use std::io::Write;
    let _ = writeln!(std::io::stdout().lock(), "\nSKIPPED: no {program} on this computer, so what needs it is NOT proven here");
    false
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"]).args(args).env("GIT_AUTHOR_DATE", "2026-03-10T12:00:00+00:00").env("GIT_COMMITTER_DATE", "2026-03-10T12:00:00+00:00").status().unwrap().success();
    assert!(ok, "git {args:?}");
}

#[test]
fn parts_and_a_second_source() {
    let d = Dir::new();
    let parts = d.file("parts.csv", "part,parameter,value,unit\nOLD,vdd,1.8..3.6,V\nOLD,temp,-40..85,C\nGOOD,vdd,1.7..3.6,V\nGOOD,temp,-40..105,C\nBAD,vdd,2.0..3.6,V\nBAD,temp,-40..85,C\nMV,vdd,1800..3600,mV\nMV,temp,-40..85,C\n");
    let needs = d.file("needs.csv", "parameter,rule,value,unit\nvdd,covers,1.8..3.6,V\ntemp,covers,-40..85,C\n");
    let pins = d.file("pins.csv", "part,pin,function\nOLD,1,VDD\nOLD,2,SCL\nGOOD,1,VDD\nGOOD,2,SCL\nBAD,1,VDD\nBAD,2,SDA\n");
    expect(&["part-check", &parts, "--needs", &needs, "--part", "GOOD", "--instead-of", "OLD", "--pins", &pins], 0, &["2 pins, the same functions"]);
    // 2.0 V does not cover 1.8 V, and pin 2 is another signal.
    expect(&["part-check", &parts, "--needs", &needs, "--part", "BAD", "--instead-of", "OLD", "--pins", &pins], 3, &["BAD pin 2"]);
    expect(&["part-check", &parts, "--needs", &needs, "--part", "MV"], 5, &["othing is converted"]);
    expect(&["part-check", &parts, "--needs", &needs, "--part", "GONE"], 5, &["ot in the parts file"]);
    expect(&["part-check", &parts, "--needs", &needs, "--part", "GOOD", "--instead-of", "OLD"], 5, &["No --pins file"]);
    // The build: more than 64 bytes and far less than 1 MiB of flash.
    let elf = ELF;
    let sizes = d.file("sizes.csv", "part,parameter,value,unit\nSMALL,flash,64,B\nSMALL,ram,4000,MiB\nBIG,flash,1,MiB\nBIG,ram,4000,MiB\n");
    let any = d.file("any.csv", "parameter,rule,value,unit\nflash,>=,64,B\n");
    expect(&["part-check", &sizes, "--needs", &any, "--part", "SMALL", "--elf", elf], 3, &["SMALL flash holds the build"]);
    let any = d.file("any2.csv", "parameter,rule,value,unit\nflash,>=,1,MiB\n");
    expect(&["part-check", &sizes, "--needs", &any, "--part", "BIG", "--elf", elf], 0, &[]);
}

#[test]
fn errata_of_the_revision() {
    let d = Dir::new();
    d.file("fw/i2c.c", "/* work around ES12: toggle SWRST */\n");
    let head = "id,chip,revisions,peripheral,summary,status,where\n";
    let ok = d.file("ok.csv", &format!("{head}ES12,X1,A;Z,I2C,busy flag,done,i2c.c\nES13,X1,all,ADC,offset,open,\nES14,X1,A,SPI,crc,open,\n"));
    let repo = d.path("fw");
    // Revision Z: ES12 done, ES13 open but ADC is not used, ES14 is of revision A only.
    let t = expect(&["errata", &ok, "--chip", "X1", "--revision", "Z", "--uses", "I2C,SPI", "--repo", &repo], 0, &["apply to this revision: 2"]);
    assert!(!t.contains("ES14"), "{t}");
    expect(&["errata", &ok, "--chip", "X1", "--revision", "Z", "--repo", &repo], 3, &["is open"]);
    expect(&["errata", &ok, "--chip", "X1", "--revision", "A", "--uses", "I2C", "--repo", &repo], 0, &[]);
    expect(&["errata", &ok, "--chip", "X1", "--revision", "Q", "--uses", "I2C", "--repo", &repo], 5, &["names revision Q"]);
    expect(&["errata", &ok, "--chip", "X1", "--revision", "Z", "--uses", "I2C"], 5, &["ive --repo"]);
    // ES1 is not named by a file that names ES12.
    let short = d.file("short.csv", &format!("{head}ES1,X1,Z,I2C,x,done,i2c.c\n"));
    expect(&["errata", &short, "--chip", "X1", "--revision", "Z", "--repo", &repo], 3, &["does not name ES1"]);
    let out = d.file("out.csv", &format!("{head}ES12,X1,Z,I2C,x,done,../ok.csv\n"));
    expect(&["errata", &out, "--chip", "X1", "--revision", "Z", "--repo", &repo], 3, &["not a path inside"]);
    let one = d.file("one.csv", &format!("{head}ES9,X1,all,I2C,x,open,\n"));
    expect(&["errata", &one, "--chip", "X1", "--revision", "Z", "--uses", "I2C1"], 3, &["is open"]);
    expect(&["errata", &one, "--chip", "X1", "--revision", "Z", "--uses", "SPI1"], 0, &["is not in --uses"]);
    expect(&["errata", &ok, "--chip", "X2", "--revision", "Z"], 5, &["o erratum of X2"]);
    // A row for a list or a family of chips is not dropped without a word; a row for another chip is.
    let done = "ES12,STM32F405,Z,I2C,busy flag,done,i2c.c\n";
    let family = d.file("family.csv", &format!("{head}{done}ES2,STM32F405/407,Z,I2C,x,open,\n"));
    expect(&["errata", &family, "--chip", "STM32F405", "--revision", "Z", "--repo", &repo], 5, &["Rows for STM32F405/407 were not held"]);
    let other = d.file("other.csv", &format!("{head}{done}ES2,STM32F103,Z,I2C,x,open,\n"));
    expect(&["errata", &other, "--chip", "STM32F405", "--revision", "Z", "--repo", &repo], 0, &[]);
}

#[test]
fn microros_settings() {
    let d = Dir::new();
    let meta = d.file("colcon.meta", r#"{"names":{"rmw_microxrcedds":{"cmake-args":["-DRMW_UXRCE_TRANSPORT=udp","-DRMW_UXRCE_MAX_NODES=1","-DRMW_UXRCE_MAX_PUBLISHERS=2","-DRMW_UXRCE_MAX_SUBSCRIPTIONS=1","-DRMW_UXRCE_MAX_SERVICES=0","-DRMW_UXRCE_MAX_CLIENTS=0","-DRMW_UXRCE_STREAM_HISTORY=4"]},"microxrcedds_client":{"cmake-args":["-DUCLIENT_UDP_TRANSPORT_MTU=512"]}}}"#);
    let need = "nodes=1,publishers=2,subscriptions=1,services=0,clients=0";
    let go = |t: &str, need: &str, msg: &str, extra: &[&str], code: i32, holds: &str| {
        let mut a = vec!["microros", &meta, "--transport", t, "--need", need, "--message", msg];
        a.extend(extra);
        expect(&a, code, &[holds]);
    };
    // 512 x 4 = 2048 bytes reliable, 512 best effort.
    go("udp", need, "1000", &[], 0, "holds 2048 bytes");
    go("udp", need, "2000", &[], 5, "Within 128 bytes");
    go("udp", need, "3000", &[], 3, "holds 2048 bytes");
    go("udp", need, "1000", &["--best-effort"], 3, "holds 512 bytes");
    go("udp", "nodes=1,publishers=3,subscriptions=1,services=0,clients=0", "100", &[], 3, "needs 3, RMW_UXRCE_MAX_PUBLISHERS=2");
    go("serial", need, "100", &[], 3, "the firmware uses serial");
    go("udp", "nodes=1", "100", &[], 5, "oes not say how many publishers");
}

#[test]
fn row_151_the_library_as_it_was_built_is_held_against_the_settings() {
    // As CMake writes the two headers. The settings below: custom transport, 1 node, 2 publishers, 1 subscription, 256 x 4 bytes.
    let rmw = "#ifndef RMW_MICROXRCEDDS_CONFIG_H\n#define RMW_MICROXRCEDDS_CONFIG_H\n/* #undef RMW_UXRCE_TRANSPORT_UDP */\n#define RMW_UXRCE_TRANSPORT_CUSTOM\n/* #undef RMW_UXRCE_STREAM_HISTORY_INPUT */\n#if defined(RMW_UXRCE_STREAM_HISTORY_INPUT)\n#define RMW_UXRCE_STREAM_HISTORY_INPUT \n#define RMW_UXRCE_STREAM_HISTORY_OUTPUT \n#else\n#define RMW_UXRCE_STREAM_HISTORY_INPUT 4\n#define RMW_UXRCE_STREAM_HISTORY_OUTPUT 4\n#endif\n#define RMW_UXRCE_MAX_NODES 1\n#define RMW_UXRCE_MAX_PUBLISHERS 2\n#define RMW_UXRCE_MAX_SUBSCRIPTIONS 1\n#define RMW_UXRCE_MAX_SERVICES 0\n#define RMW_UXRCE_MAX_CLIENTS 0\n#define RMW_UXRCE_MAX_TOPICS -1\n#endif\n";
    let client = "/* #undef UCLIENT_PROFILE_UDP */\n#define UCLIENT_PROFILE_CUSTOM_TRANSPORT\n#ifdef UCLIENT_PROFILE_UDP\n#define UXR_CONFIG_UDP_TRANSPORT_MTU                  512\n#endif\n#ifdef UCLIENT_PROFILE_CUSTOM_TRANSPORT\n#define UXR_CONFIG_CUSTOM_TRANSPORT_MTU               256\n#endif\n";
    let go = |meta: &str, rmw: &str, client: &str, message: &str, exit: i32, holds: &[&str]| {
        let d = Dir::new();
        let meta = d.file("colcon.meta", meta);
        d.file("src/app.c", ROS);
        d.file("lib/include/rmw_microxrcedds_c/config.h", rmw);
        d.file("lib/include/uxr/client/config.h", client);
        expect(&["microros", &meta, "--transport", "custom", "--code", &d.path("src"), "--message", message, "--built", &d.path("lib")], exit, holds)
    };
    // Transport, five counts, the history in and out, the profile and the MTU: ten settings.
    go(ROS_META, rmw, client, "800", 0, &["10 are the same", "holds 1024 bytes"]);
    // A setting that is not held is named, so the pass does not stand for it.
    go(&ROS_META.replace("HISTORY=4\"", "HISTORY=4\",\"-DRMW_UXRCE_MAX_SESSIONS=2\""), rmw, client, "800", 0, &["10 are the same, not compared: RMW_UXRCE_MAX_SESSIONS"]);
    // The settings were changed and the library was not built again: its own numbers count.
    let old = rmw.replace("MAX_PUBLISHERS 2", "MAX_PUBLISHERS 1");
    go(ROS_META, &old, client, "800", 3, &["RMW_UXRCE_MAX_PUBLISHERS=2 is written and the library has 1", "needs 2, RMW_UXRCE_MAX_PUBLISHERS=1"]);
    go(ROS_META, rmw, &client.replace("256", "128"), "800", 3, &["the library has 128", "holds 512 bytes"]);
    go(ROS_META, rmw, &client.replace("#define UCLIENT_PROFILE_CUSTOM_TRANSPORT", "/* no */"), "800", 3, &["UCLIENT_PROFILE_CUSTOM_TRANSPORT=OFF"]);
    // What colcon.meta leaves out is read from the library: without it the services are Not checked.
    let short = ROS_META.replace("\"-DRMW_UXRCE_MAX_SERVICES=0\",", "");
    go(&short, rmw, client, "800", 0, &["9 are the same", "needs 0, RMW_UXRCE_MAX_SERVICES=0"]);
    // A header that does not say a number is no pass, and a folder without them is refused.
    go(ROS_META, &rmw.replace("#define RMW_UXRCE_MAX_NODES 1\n", ""), client, "800", 5, &["o not say RMW_UXRCE_MAX_NODES"]);
    let d = Dir::new();
    let meta = d.file("colcon.meta", ROS_META);
    d.file("src/app.c", ROS);
    expect(&["microros", &meta, "--transport", "custom", "--code", &d.path("src"), "--message", "800", "--built", &d.path("src")], 2, &["there is no rmw_microxrcedds_c/config.h"]);
}

// app.c makes 1 node, 2 publishers (one in a helper that is called once) and 1 subscription, in a task that is created once,
// over a custom transport. The settings have room for exactly that; 256 x 4 = 1024 bytes for a reliable message.
const ROS: &str = "#define RCCHECK(fn) { rcl_ret_t rc = fn; if (rc != RCL_RET_OK) { while (1) {} } }\nstatic void make_status(void)\n{\n    RCCHECK(rclc_publisher_init_best_effort(&status, &node, ts, \"status\"));\n}\nvoid ros_task(void *arg)\n{\n    rmw_uros_set_custom_transport(true, NULL, open_it, close_it, write_it, read_it);\n    RCCHECK(rclc_node_init_default(&node, \"arm\", \"\", &support));\n    RCCHECK(rclc_publisher_init_default(&angle, &node, ts, \"angle\"));\n    make_status();\n    RCCHECK(rclc_subscription_init_default(&goal, &node, ts, \"goal\"));\n    for (;;) { rclc_executor_spin_some(&executor, 1000); }\n}\nvoid app_main(void)\n{\n    xTaskCreate(ros_task, \"ros\", 16000, NULL, 5, NULL);\n}\n";
const ROS_META: &str = r#"{"names":{"rmw_microxrcedds":{"cmake-args":["-DRMW_UXRCE_TRANSPORT=custom","-DRMW_UXRCE_MAX_NODES=1","-DRMW_UXRCE_MAX_PUBLISHERS=2","-DRMW_UXRCE_MAX_SUBSCRIPTIONS=1","-DRMW_UXRCE_MAX_SERVICES=0","-DRMW_UXRCE_MAX_CLIENTS=0","-DRMW_UXRCE_STREAM_HISTORY=4"]},"microxrcedds_client":{"cmake-args":["-DUCLIENT_PROFILE_CUSTOM_TRANSPORT=ON","-DUCLIENT_CUSTOM_TRANSPORT_MTU=256"]}}}"#;

#[test]
fn row_151_a_micro_ros_project_is_held_against_its_settings() {
    let go = |meta: &str, code: &str, transport: &str, exit: i32, holds: &[&str]| {
        let d = Dir::new();
        let (meta, _) = (d.file("colcon.meta", meta), d.file("src/app.c", code));
        expect(&["microros", &meta, "--transport", transport, "--code", &d.path("src"), "--message", "800"], exit, holds)
    };
    go(ROS_META, ROS, "custom", 0, &["needs 1, RMW_UXRCE_MAX_NODES=1", "needs 2, RMW_UXRCE_MAX_PUBLISHERS=2", "needs 1, RMW_UXRCE_MAX_SUBSCRIPTIONS=1", "needs 0, RMW_UXRCE_MAX_SERVICES=0", "a custom transport is set at", "holds 1024 bytes"]);
    // A third publisher has no room, and neither has a service.
    let third = ROS.replace("    make_status();\n", "    make_status();\n    rclc_publisher_init_default(&more, &node, ts, \"more\");\n");
    go(ROS_META, &third, "custom", 3, &["needs 3, RMW_UXRCE_MAX_PUBLISHERS=2"]);
    let service = ROS.replace("    make_status();\n", "    make_status();\n    rclc_service_init_default(&srv, &node, ts, \"home\");\n");
    go(ROS_META, &service, "custom", 3, &["needs 1, RMW_UXRCE_MAX_SERVICES=0"]);
    // The settings or the command name another transport than the code sets.
    go(&ROS_META.replace("TRANSPORT=custom", "TRANSPORT=udp"), ROS, "custom", 3, &["RMW_UXRCE_TRANSPORT=udp, the firmware uses custom"]);
    go(&ROS_META.replace("CUSTOM_TRANSPORT=ON", "CUSTOM_TRANSPORT=OFF"), ROS, "custom", 3, &["UCLIENT_PROFILE_CUSTOM_TRANSPORT=OFF"]);
    go(ROS_META, &ROS.replace("rmw_uros_set_custom_transport", "nothing"), "custom", 5, &["o call that sets a custom transport"]);
    // The smaller of two histories counts: 256 x 2 = 512 bytes.
    go(&ROS_META.replace("\"-DRMW_UXRCE_STREAM_HISTORY=4\"", "\"-DRMW_UXRCE_STREAM_HISTORY=4\",\"-DRMW_UXRCE_STREAM_HISTORY_INPUT=4\",\"-DRMW_UXRCE_STREAM_HISTORY_OUTPUT=2\""), ROS, "custom", 3, &["holds 512 bytes"]);
    go(&ROS_META.replace("\"-DRMW_UXRCE_MAX_NODES=1\"", "\"-DRMW_UXRCE_MAX_NODES=1\",\"-DRMW_UXRCE_MAX_TOPICS=2\""), ROS, "custom", 3, &["needs 3, RMW_UXRCE_MAX_TOPICS=2"]);
    // A number that the text does not give is never passed.
    let twice = ROS.replace("    make_status();\n", "    make_status();\n    make_status();\n");
    go(ROS_META, &twice, "custom", 5, &["make_status is used in 2 places"]);
    let looped = ROS.replace("    make_status();\n", "    for (int i = 0; i < 3; i++) make_status();\n");
    go(ROS_META, &looped, "custom", 5, &["is in a loop"]);
    let retry = ROS.replace("rcl_ret_t rc = fn; if (rc != RCL_RET_OK) { while (1) {} }", "while (fn != RCL_RET_OK) {}");
    go(ROS_META, &retry, "custom", 5, &["the macro RCCHECK"]);
    let unknown = ROS.replace("    xTaskCreate(ros_task", "    register_it(ros_task");
    go(ROS_META, &unknown, "custom", 5, &["ros_task is called through a pointer"]);
    let action = ROS.replace("    make_status();\n", "    make_status();\n    rclc_action_server_init_default(&act, &node, &support, ts, \"move\");\n");
    go(ROS_META, &action, "custom", 5, &["makes several of them inside the library"]);
    // One of two is made, never both: the room for them is not said to be too small, and room for both passes.
    let either = ROS.replace("    make_status();\n", "    make_status();\n    if (arm) { rclc_service_init_default(&a, &node, ts, \"a\"); } else { rclc_service_init_default(&b, &node, ts, \"b\"); }\n");
    go(&ROS_META.replace("MAX_SERVICES=0", "MAX_SERVICES=1"), &either, "custom", 5, &["2 are made in the code and RMW_UXRCE_MAX_SERVICES=1"]);
    go(&ROS_META.replace("MAX_SERVICES=0", "MAX_SERVICES=2"), &either, "custom", 0, &["needs 2, RMW_UXRCE_MAX_SERVICES=2"]);
    // A call in a condition runs each time.
    let asked = ROS.replace("    make_status();\n", "    make_status();\n    if (rclc_service_init_default(&srv, &node, ts, \"home\") != RCL_RET_OK) { stop(); }\n");
    go(ROS_META, &asked, "custom", 3, &["needs 1, RMW_UXRCE_MAX_SERVICES=0"]);
    let table = format!("{ROS}void (*const steps[])(void) = {{ make_status }};\n");
    go(ROS_META, &table, "custom", 5, &["make_status is used outside of a function"]);
    let kept = format!("{ROS}auto more = [](void) {{ rclc_publisher_init_default(&more_pub, &node, ts, \"more\"); }};\n");
    go(ROS_META, &kept, "custom", 5, &["is outside of the functions that were read"]);
    let again = ROS.replace("rcl_ret_t rc = fn; if (rc != RCL_RET_OK) { while (1) {} }", "rcl_ret_t rc; do { rc = fn; } while (rc != RCL_RET_OK);");
    go(ROS_META, &again, "custom", 5, &["the macro RCCHECK"]);
    let built = ROS.replace("    rmw_uros_set_custom_transport(true, NULL, open_it, close_it, write_it, read_it);\n", "#ifdef WIFI\n    rmw_uros_set_custom_transport(true, NULL, open_it, close_it, write_it, read_it);\n#endif\n");
    go(ROS_META, &built, "custom", 5, &["inside an #if"]);
    go(ROS_META, "int main(void) { return 0; }\n", "custom", 5, &["no call that makes a node"]);
}

#[test]
fn sdk_upgrade() {
    let d = Dir::new();
    for v in ["old", "same"] {
        d.file(&format!("{v}/hal.h"), "#define HAL_OLD_FLAG 1\nvoid hal_init(void);\n");
        d.file(&format!("{v}/hal.c"), "void hal_init(void) {}\n");
    }
    d.file("body/hal.h", "#define HAL_OLD_FLAG 1\nvoid hal_init(void);\n");
    d.file("body/hal.c", "void hal_init(void) { int a; (void)a; }\n");
    d.file("new/hal.h", "void hal_init(void);\n");
    d.file("new/extra.h", "void hal_more(void);\n");
    d.file("new/hal.c", "void hal_init(void) {}\n");
    d.file("app/main.c", "#include \"hal.h\"\nint main(void) { hal_init(); return HAL_OLD_FLAG; }\n");
    let (old, app) = (d.path("old"), d.path("app"));
    expect(&["sdk-diff", &old, &d.path("same"), "--repo", &app], 0, &["all 2 files are the same bytes"]);
    expect(&["sdk-diff", &old, &d.path("body"), "--repo", &app], 5, &["Changed: hal.c (+1 -1 lines)", "oes not mean the upgrade is safe"]);
    let diff = d.path("diff.txt");
    expect(&["sdk-diff", &old, &d.path("new"), "--repo", &app, "--out", &diff], 3, &["Added: extra.h", "Name HAL_OLD_FLAG", "main.c"]);
    assert!(std::fs::read_to_string(&diff).unwrap().contains("-#define HAL_OLD_FLAG 1"));
    // Nothing is written over.
    expect(&["sdk-diff", &old, &d.path("new"), "--out", &diff], 2, &["never written over"]);
}

#[test]
fn third_party_register() {
    let d = Dir::new();
    d.file("p/third_party/tiny/library.json", "{\"version\":\"1.2.0\"}");
    let repo = d.path("p");
    let head = "name,version,path,supplier,purpose,faults-source,reviewed\n";
    let list = d.file("soup.csv", &format!("{head}tiny,1.2.0,third_party/tiny,Acme,parsing,https://example.invalid/issues,2026-03-01\n"));
    let fh = "name,version,id,description,effect,decision,reason\n";
    let closed = d.file("closed.csv", &format!("{fh}tiny,1.2.0,T-1,overflow,none,not-affected,\"input is fixed size, checked before\"\n"));
    let reg = d.path("reg.md");
    expect(&["soup", "--repo", &repo, "--list", &list, "--faults", &closed, "--own", "Acme Motors", "--out", &reg], 0, &["complete"]);
    expect(&["soup", "--repo", &repo, "--list", &list, "--faults", &closed], 5, &["ot looked for in your own folders"]);
    assert!(std::fs::read_to_string(&reg).unwrap().contains("| tiny | 1.2.0 | T-1 | overflow | none | not-affected |"));
    let open = d.file("open.csv", &format!("{fh}tiny,1.2.0,T-2,crash,,open,\n"));
    expect(&["soup", "--repo", &repo, "--list", &list, "--faults", &open], 3, &["no decision"]);
    expect(&["soup", "--repo", &repo, "--list", &list], 5, &["No --faults file"]);
    expect(&["soup", "--repo", &repo, "--list", &list, "--faults", &closed, "--max-age", "30", "--today", "2026-05-01"], 3, &["more than 30 days"]);
    let wrong = d.file("wrong.csv", &format!("{head}tiny,1.1.0,third_party/tiny,Acme,parsing,x,2026-03-01\n"));
    expect(&["soup", "--repo", &repo, "--list", &wrong, "--faults", &closed], 3, &["the folder says 1.2.0"]);
    d.file("p/vendor/other/a.c", "");
    expect(&["soup", "--repo", &repo, "--list", &list, "--faults", &closed], 3, &["Folder vendor/other"]);
    // What ESP-IDF and PlatformIO fetch is third-party code too.
    d.file("p/managed_components/espressif__led_strip/a.c", "");
    d.file("p/.pio/libdeps/env/Lib/a.c", "");
    expect(&["soup", "--repo", &repo, "--list", &list, "--faults", &closed], 3, &["Folder managed_components/espressif__led_strip", "Folder .pio/libdeps/env/Lib"]);
}

#[test]
fn release_matrix() {
    let d = Dir::new();
    let repo = d.0.join("r");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    d.file("r/a", "1");
    git(&repo, &["add", "a"]);
    git(&repo, &["commit", "-qm", "first"]);
    git(&repo, &["tag", "v1"]);
    d.file("r/a", "2");
    git(&repo, &["commit", "-qam", "fix the watchdog"]);
    git(&repo, &["tag", "v2"]);
    let image = d.file("fw.bin", "abc");
    // SHA-256 of "abc", from the standard's own example.
    let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let rel = d.file("rel.csv", &format!("version,date,sha256,boards,bootloaders,notes,tag\n1.0,2026-01-01,{sha},revA,1.0,first,v1\n2.0,2026-03-10,{sha},revA;revB,1.0;1.1,watchdog fixed,v2\n"));
    let head = "version,board,bootloader,result,date\n";
    let three = format!("{head}2.0,revA,1.0,pass,2026-03-01\n2.0,revA,1.1,pass,2026-03-01\n2.0,revB,1.0,pass,2026-03-01\n");
    let all = d.file("all.csv", &format!("{three}2.0,revB,1.1,pass,2026-03-02\n"));
    let part = d.file("part.csv", &three);
    let bad = d.file("bad.csv", &format!("{three}2.0,revB,1.1,pass,2026-03-02\n2.0,revB,1.1,fail,2026-03-02\n"));
    let notes = d.path("notes.md");
    let r = repo.to_string_lossy().into_owned();
    let go = |t: &str, extra: &[&str], code: i32, holds: &str| {
        let mut a = vec!["release-notes", "--releases", &rel, "--version", "2.0", "--tested", t];
        a.extend(extra);
        expect(&a, code, &[holds]);
    };
    go(&all, &["--image", &image, "--repo", &r, "--out", &notes], 0, "pass on 2026-03-02");
    let doc = std::fs::read_to_string(&notes).unwrap();
    assert!(doc.contains("fix the watchdog") && !doc.contains("- first (") && doc.contains("| revB | pass 2026-03-01 | pass 2026-03-02 |"), "{doc}");
    go(&part, &["--image", &image], 5, "No test is written for it");
    go(&bad, &["--image", &image], 3, "fail on 2026-03-02");
    go(&all, &[], 5, "No --image");
    let other = d.file("other.bin", "abd");
    go(&all, &["--image", &other], 3, "recorded ba7816bf");
}

#[test]
fn interface_specification() {
    let d = Dir::new();
    let head = "signal,pin,direction,level,reset-state,active,peripheral,description\n";
    let good = d.file("s.csv", &format!("{head}LED,PA5,out,3V3,low,high,GPIO,status\nRX,PA3,in,3V3,input,low,UART2,console\n"));
    let two = d.file("t.csv", &format!("{head}LED,PA5,out,3V3,low,high,GPIO,status\nRX,pa5,in,3V3,,low,UART2,console\n"));
    let irq = d.file("i.csv", "interrupt,source,priority,latency,handler\nUSART2,rx,5,100us,start\n");
    let mem = d.file("m.csv", "region,start,size,use\nSRAM,0x20000000,0x1000,data\nDMA,0x20001000,0x100,buffers\n");
    let lap = d.file("l.csv", "region,start,size,use\nSRAM,0x20000000,0x1000,data\nDMA,0x20000800,0x100,buffers\n");
    let elf = ELF;
    let out = d.path("hsi.md");
    expect(&["hsi", "--signals", &good, "--interrupts", &irq, "--memory", &mem, "--elf", elf, "--out", &out], 0, &["complete, no conflict"]);
    assert!(std::fs::read_to_string(&out).unwrap().contains("| LED | PA5 | out | 3V3 | low | high | GPIO | status |"));
    expect(&["hsi", "--signals", &two, "--interrupts", &irq, "--memory", &mem, "--elf", elf], 3, &["pin PA5", "not written: reset-state"]);
    expect(&["hsi", "--signals", &good, "--interrupts", &irq, "--memory", &lap, "--elf", elf], 3, &["overlaps SRAM"]);
    expect(&["hsi", "--signals", &good, "--interrupts", &irq, "--memory", &mem], 5, &["No --elf"]);
    let gone = d.file("g.csv", "interrupt,source,priority,latency,handler\nX,y,1,1us,No_Such_Handler\n");
    expect(&["hsi", "--signals", &good, "--interrupts", &gone, "--memory", &mem, "--elf", elf], 3, &["no such symbol"]);
}

#[test]
fn design_by_class() {
    let d = Dir::new();
    d.file("p/src/motor.c", "");
    let repo = d.path("p");
    let head = "item,parent,class,purpose,interfaces,requirements,design,source,segregation\n";
    let good = d.file("d.csv", &format!("{head}pump,,C,dose,serial,,,,\nmotor,pump,,drive,speed in,R1,\"ramp up, hold, ramp down\",src/motor.c,\n"));
    let bare = d.file("b.csv", &format!("{head}pump,,C,dose,serial,,,,\nmotor,pump,,drive,speed in,R1,,src/motor.c,\n"));
    let low = d.file("l.csv", &format!("{head}pump,,C,dose,serial,,,,\nmotor,pump,A,drive,,R1,,src/motor.c,\n"));
    let req = d.file("r.csv", "id,text\nR1,move\n");
    let out = d.path("design.md");
    expect(&["design-doc", &good, "--requirements", &req, "--repo", &repo, "--out", &out], 0, &["class C, complete"]);
    assert!(std::fs::read_to_string(&out).unwrap().contains("### motor (class C)"));
    expect(&["design-doc", &bare, "--requirements", &req, "--repo", &repo], 3, &["no detailed design"]);
    expect(&["design-doc", &low, "--requirements", &req, "--repo", &repo], 3, &["no segregation reason"]);
    expect(&["design-doc", &good, "--repo", &repo], 5, &["No --requirements"]);
    let more = d.file("r2.csv", "id,text\nR1,move\nR2,stop\n");
    expect(&["design-doc", &good, "--requirements", &more, "--repo", &repo], 3, &["Requirement R2"]);
    d.file("p/src/alarm.c", "");
    expect(&["design-doc", &good, "--requirements", &req, "--repo", &repo], 3, &["Source file src/alarm.c"]);
}

/// A made-up sensor: ID 0x60 at 0xD0, CTRL at 0xF4 (MODE 1:0, OSRS 7:5), STATUS at 0xF3 (BUSY 3), CAL 16 bits at 0x88.
/// The start: hold the ID (step 1), write OSRS=1 (2), write MODE=3 (3), wait 2 ms (4), poll BUSY=0 (5).
/// By hand CTRL ends as 0b001_000_11 = 0x23, and CAL of the bytes 6B 70 is 0x6B70.
#[test]
fn a_driver_from_a_register_table_runs() {
    let d = Dir::new();
    let regs = d.file("regs.csv", "register,address,bits,reset,access,field,field-bits,meaning\nID,0xD0,8,0x60,r,,,\nCTRL,0xF4,8,0x00,rw,MODE,1:0,mode\nCTRL,0xF4,8,0x00,rw,OSRS,7:5,oversampling\nSTATUS,0xF3,8,,r,BUSY,3,measuring\nCAL,0x88,16,,r,,,\n");
    let init = d.file("init.csv", "step,register,field,value,timeout-ms\nexpect,ID,,0x60,\nwrite,CTRL,OSRS,1,\nwrite,CTRL,MODE,3,\nwait-ms,,,2,\npoll,STATUS,BUSY,0,10\n");
    let out = d.path("drv");
    expect(&["driver", &regs, "--name", "sens", "--bus", "i2c", "--init", &init, "--out", &out], 0, &["4 registers"]);
    if !compiler("gcc", &[]) {
        return;
    }
    let main = d.file(
        "main.c",
        "#include <stdio.h>\n#include \"sens.h\"\nstatic uint8_t mem[256]; static int busy = 3; static uint32_t waited;\nstatic int rd(void *c, uint8_t r, uint8_t *p, uint8_t n) { (void)c; if (r == 0xF3) { p[0] = busy > 0 ? 8 : 0; if (busy > 0) busy--; return 0; } for (int i = 0; i < n; i++) p[i] = mem[r + i]; return 0; }\nstatic int wr(void *c, uint8_t r, const uint8_t *p, uint8_t n) { (void)c; for (int i = 0; i < n; i++) mem[r + i] = p[i]; return 0; }\nstatic void dl(void *c, uint32_t ms) { (void)c; waited += ms; }\nint main(void) { sens_bus b = {rd, wr, dl, 0}; uint16_t cal = 0; mem[0xD0] = 0x60; mem[0x88] = 0x6B; mem[0x89] = 0x70;\n  int a = sens_init(&b); sens_read(&b, SENS_REG_CAL, &cal); printf(\"%d %02X %04X %u \", a, mem[0xF4], cal, (unsigned)waited);\n  busy = 1000; int stuck = sens_init(&b); mem[0xD0] = 0x58; int wrong = sens_init(&b); printf(\"%d %d\\n\", stuck, wrong); return 0; }\n",
    );
    let exe = d.path("t");
    let o = Command::new("gcc").args(["-std=c99", "-Wall", "-Wextra", "-Werror", "-I", &out, "-o", &exe, &main, &format!("{out}/sens.c")]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    // Three busy reads are 3 ms of polling and 2 ms of waiting. A sensor that stays busy fails step 5, another ID step 1.
    assert_eq!(String::from_utf8_lossy(&Command::new(&exe).output().unwrap().stdout).replace("\r\n", "\n"), "0 23 6B70 5 5 1\n");
    expect(&["driver", &regs, "--name", "sens", "--bus", "i2c", "--out", &out], 2, &["not there yet"]);
    let lap = d.file("lap.csv", "register,address,bits,reset,access,field,field-bits,meaning\nA,0x01,8,,rw,X,3:0,\nA,0x01,8,,rw,Y,4:3,\n");
    expect(&["driver", &lap, "--name", "s", "--bus", "i2c", "--out", &d.path("no")], 2, &["overlaps"]);
    assert!(!Path::new(&d.path("no")).exists());
    expect(&["driver", &regs, "--name", "s", "--bus", "spi", "--out", &d.path("no2")], 2, &["read bit"]);
}

#[test]
fn status_for_a_manager() {
    let d = Dir::new();
    let repo = d.0.join("r");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    d.file("r/a", "1");
    git(&repo, &["add", "a"]);
    git(&repo, &["commit", "-qm", "add the pump loop"]);
    let r = repo.to_string_lossy().into_owned();
    let green = d.file("g.xml", "<testsuite><testcase name=\"a\"/><testcase name=\"b\"></testcase></testsuite>\n");
    let red = d.file("r.xml", "<testsuite><testcase name=\"a\"/><testcase name=\"b\"><failure/></testcase></testsuite>\n");
    let items = d.file("i.csv", "id,title,owner,due,state\n1,order boards,Sam,2026-04-01,open\n2,old,Sam,2026-01-01,done\n");
    let elf = ELF;
    let go = |tests: &str, today: &str, out: &str, code: i32, holds: &str| expect(&["status-report", "--repo", &r, "--since", "2026-03-01", "--today", today, "--tests", tests, "--elf", elf, "--open", &items, "--out", out], code, &[holds]);
    let md = d.path("s.md");
    go(&green, "2026-03-20", &md, 0, "2 passed, 0 failed");
    let text = std::fs::read_to_string(&md).unwrap();
    assert!(text.contains("add the pump loop") && text.contains("| 1 | order boards | Sam | 2026-04-01 |") && text.contains("- commits: 1") && !text.contains("| 2 | old"), "{text}");
    go(&red, "2026-03-20", &d.path("s2.md"), 3, "1 passed, 1 failed");
    let setup = d.file("u.xml", "<testsuite errors=\"1\"><testcase name=\"a\"/></testsuite>\n");
    go(&setup, "2026-03-20", &d.path("s5.md"), 3, "1 failed");
    go(&green, "2026-05-01", &d.path("s3.md"), 3, "late, due 2026-04-01");
    let x = d.path("s.xlsx");
    go(&green, "2026-03-20", &x, 0, "The report is in");
    assert_eq!(&std::fs::read(&x).unwrap()[..2], b"PK");
    expect(&["status-report", "--repo", &r, "--since", "2026-03-11", "--out", &d.path("s4.md")], 5, &["No test report"]);
    assert!(std::fs::read_to_string(d.path("s4.md")).unwrap().contains("- commits: 0"));
}

/// GCC 10 and newer reports a read through a null pointer as -Wanalyzer-null-dereference.
#[test]
fn gcc_analyser_findings_are_triaged() {
    let d = Dir::new();
    let bad = d.file("bad.c", "int f(int x)\n{\n    int *p = 0;\n    if (x)\n        return *p;\n    return 0;\n}\n");
    let ok = d.file("ok.c", "int g(int x) { return x + 1; }\n");
    if !compiler("gcc", &["analyse", "--run", "gcc-analyzer", &bad]) {
        return;
    }
    expect(&["analyse", "--run", "gcc-analyzer", &bad], 3, &["analyzer-null-dereference", "bad.c:5"]);
    expect(&["analyse", "--run", "gcc-analyzer", &ok], 0, &["none in the whole report"]);
    let triage = d.file("triage.txt", "false-alarm analyzer-null-dereference bad.c -- made for the test\n");
    expect(&["analyse", "--run", "gcc-analyzer", &bad, "--triage", &triage], 0, &["made for the test"]);
    let broken = d.file("broken.c", "int h( { \n");
    expect(&["analyse", "--run", "gcc-analyzer", &ok, &broken], 5, &["did not compile"]);
    let hidden = d.file("hidden.c", "#pragma GCC diagnostic ignored \"-Wanalyzer-null-dereference\"\nint f(void) { int *p = 0; return *p; }\n");
    expect(&["analyse", "--run", "gcc-analyzer", &hidden], 5, &["pragma"]);
    expect(&["analyse", "--run", "gcc-analyzer", &bad, "--", "-w"], 2, &["not passed to GCC"]);
}
