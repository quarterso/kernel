//! `kernel-cli can-signals` as a program. The numbers of apps/kernel/examples/can are worked out by hand:
//! 80 3E is 0x3E80 = 16000, times 0.25 is 4000 rpm. 81 3E is 16001, 4000.25 rpm. E0 2E is 12000, 3000 rpm. 0x50, 0x5A and 0x5B are
//! 80, 90 and 91 degC. 12 C0 with the high byte first is 4800, 48 V, and 11 94 is 4500, 45 V. FF F6 is -10, so -1 A.

use std::path::{Path, PathBuf};
use std::process::Command;

fn example(name: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/examples/can").join(name).display().to_string()
}

fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("can-signals").args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Folder {
    fn new(name: &str) -> Folder {
        let at = std::env::temp_dir().join(format!("kernel-cli-can-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        Folder(at)
    }

    fn put(&self, name: &str, text: &str) -> String {
        std::fs::write(self.0.join(name), text).unwrap();
        self.0.join(name).display().to_string()
    }

    /// The limits held against a log, both written here, with the DBC file of the example.
    fn held(&self, log: &str, limits: &str, more: &[&str]) -> (Option<i32>, String) {
        self.held_by(&example("motor.dbc"), log, limits, more)
    }

    fn held_by(&self, dbc: &str, log: &str, limits: &str, more: &[&str]) -> (Option<i32>, String) {
        let (log, limits) = (self.put("a.log", log), self.put("limits.csv", &format!("signal,least,most,unit\n{limits}\n")));
        let mut args = vec![log.as_str(), "--dbc", dbc, "--limits", limits.as_str()];
        args.extend_from_slice(more);
        let (code, out, err) = run(&args);
        (code, out + &err)
    }
}

const GOOD: &str = "(100.0) can0 123#803E5001\n(100.1) can0 200#12C0FFF6\n";

#[test]
fn the_example_fails_by_a_quarter_of_a_turn_and_passes_on_the_limit() {
    let (log, dbc, limits) = (example("drive.log"), example("motor.dbc"), example("limits.csv"));
    let (code, out, err) = run(&[&log, "--dbc", &dbc, "--limits", &limits]);
    assert_eq!((code, err.as_str()), (Some(3), ""), "{out}");
    assert!(out.contains("Motor.Speed: 3 values, 3000 to 4000.25, last 4000.25 rpm"), "{out}");
    assert!(out.contains("Battery.Current: 2 values, -1 to 10, last 10 A"), "{out}");
    assert!(out.contains("FAIL        Motor.Speed <= 4000 rpm: 4000.25 rpm at 100.400000 s. That is the worst of 1 beyond the limit, in 3 values"), "{out}");
    assert!(out.contains("PASS        Motor.Temperature >= -20 and <= 95 degC: 3 values from 80 to 91 degC"), "{out}");
    assert!(out.contains("PASS        Battery.Voltage >= 45 and <= 50 V: 2 values from 45 to 48 V"), "{out}");
}

/// The frame and the values that the README of cantools (MIT) shows under "The decode subcommand", with its motohawk.dbc.
#[test]
fn a_published_frame_gives_its_published_values() {
    let f = Folder::new("published");
    let dbc = f.put("m.dbc", "BO_ 496 ExampleMessage: 8 PCM1\n SG_ Temperature : 0|12@0- (0.01,250) [229.52|270.47] \"degK\"  PCM1,FOO\n SG_ AverageRadius : 6|6@0+ (0.1,0) [0|5] \"m\" Vector__XXX\n SG_ Enable : 7|1@0+ (1,0) [0|0] \"-\" Vector__XXX\n");
    let log = f.put("m.log", "  vcan0  1F0   [8]  80 4A 0F 00 00 00 00 00\n");
    let limits = f.put("l.csv", "signal,least,most,unit\nTemperature,255.92,255.92,degK\nAverageRadius,0,0,m\nEnable,1,1,-\n");
    let (code, out, err) = run(&[&log, "--dbc", &dbc, "--limits", &limits]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
}

#[test]
fn what_is_not_known_is_not_checked() {
    let f = Folder::new("open");
    let speed = "Motor.Speed,,4000,rpm";
    assert_eq!(f.held(GOOD, speed, &[]).0, Some(0));
    for (log, limit, why) in [
        // A line that is damaged, a frame that is too short and a file that is cut can each hide a value.
        (format!("{GOOD}(100.2) can0 123#8\n"), speed, "line 3: half a byte is missing"),
        (format!("{GOOD}(100.2) can0 123#80\n"), speed, "1 of 2 frames of Motor are too short"),
        (GOOD.trim_end().to_string(), speed, "it has no line end"),
        (GOOD.to_string(), "Motor.Speed,,4000,rad/s", "the unit rad/s, and the DBC file the unit rpm"),
        (GOOD.to_string(), "Motor.Speed,,4000,", "The limit has no unit"),
        (GOOD.to_string(), "Motor.Torque,,4000,Nm", "The DBC file has no signal Motor.Torque"),
        (format!("{GOOD}(100.2) can1 123#803E5001\n"), speed, "can0 and can1"),
        ("(100.1) can0 200#12C0FFF6\n".into(), speed, "The log has no frame with it"),
        // 255 has the name "Not available".
        ("(100.0) can0 123#803E50FF\n".into(), "Motor.State,,1,-", "\"Not available\""),
        ("(100.0) can0 7FF#00\n".into(), speed, "no frame of the log has an address of the DBC file"),
    ] {
        let (code, out) = f.held(&log, limit, &[]);
        assert!(code == Some(5) && out.to_lowercase().contains(&why.to_lowercase()), "{log}{limit}: {why}\n{code:?} {out}");
        assert!(!out.contains("PASS        Motor"), "{out}");
    }
    // A value beyond the limit is one, whatever else is damaged. And one bus can be chosen.
    assert_eq!(f.held("(1) can0 123#813E5001\n(2) can0 123#8\n", speed, &[]).0, Some(3));
    assert_eq!(f.held(&format!("{GOOD}(100.2) can1 123#813E5001\n"), speed, &["--bus", "can0"]).0, Some(0));
}

/// A value with the name "Not available" or "Sensor fault" was never measured, so no limit passes on it, although it lies within.
#[test]
fn a_value_that_the_dbc_file_calls_no_measurement_does_not_pass() {
    let f = Folder::new("names");
    let dbc = f.put("e.dbc", "BO_ 1 Engine: 4 ECU\n SG_ Coolant : 0|8@1+ (1,0) [0|255] \"degC\" X\n SG_ Rpm : 8|8@1+ (20,0) [0|0] \"rpm\" X\n SG_ Oil : 16|8@1+ (1,0) [0|200] \"degC\" X\n SG_ Pump : 24|2@1+ (1,0) [0|0] \"\" X\n SG_ Fan : 26|2@1+ (1,0) [0|0] \"\" X\nVAL_ 1 Coolant 255 \"Not available\" ;\nVAL_ 1 Rpm 0 \"Sensor fault\" 1 \"Idle\" 255 \"nicht belegt\" ;\nVAL_ 1 Pump 0 \"Off\" 1 \"On\" 2 \"Fault\" ;\nVAL_ 1 Fan 0 \"Off\" 1 \"On\" 3 \"Not available\" ;\n");
    let (coolant, rpm, oil, pump, fan) = ("Coolant,0,,degC", "Rpm,,5100,rpm", "Oil,0,,degC", "Pump,,2,-", "Fan,0,3,-");
    for (frames, limit, code, why) in [
        // Every frame, or only one of them, has no measurement.
        (&["FF00FF00", "FF00FF00"][..], coolant, 5, "2 of 2 values are 255 degC, which has the name \"Not available\""),
        (&["50000000", "FF000000"], coolant, 5, "1 of 2 values are 255 degC"),
        (&["50000000", "5A000000"], coolant, 0, "2 values from 80 to 90 degC"),
        (&["00000000", "00000000"], rpm, 5, "2 of 2 values are 0 rpm, which has the name \"Sensor fault\""),
        // The last raw number is where "not available" stands, in whatever words. Names alone are no measurement either.
        (&["00320000", "00FF0000"], rpm, 5, "\"nicht belegt\""),
        (&["00010000", "00010000"], rpm, 5, "there is no value without a name"),
        (&["00320000", "00010000"], rpm, 0, "2 values from 20 to 1000 rpm, 1 with a name in the DBC file"),
        (&["00330000", "00000000"], rpm, 5, "\"Sensor fault\""),
        // A value over the limit that has no name is one, whatever the others are.
        (&["00FE0000"], "Rpm,,5000,rpm", 3, "5080 rpm"),
        // Beyond the range of the DBC file and without a name.
        (&["0000C800", "0000FF00"], oil, 5, "1 of 2 values are beyond the range of the DBC file, 0 to 200 degC"),
        (&["0000C800"], oil, 0, "1 value from 200 to 200 degC"),
        // Lists of states are numbers with names, and only "Not available" is none of them.
        (&["00000000", "00000001", "00000002"], pump, 0, "3 values from 0 to 2, 3 with a name in the DBC file"),
        (&["00000000", "00000004"], fan, 0, "2 values from 0 to 1"),
        (&["00000000", "0000000C"], fan, 5, "\"Not available\""),
    ] {
        let log: String = frames.iter().enumerate().map(|(n, d)| format!("({n}.0) can0 001#{d}\n")).collect();
        let (got, out) = f.held_by(&dbc, &log, limit, &[]);
        assert!(got == Some(code) && out.contains(why), "{frames:?} {limit}: {why}\n{got:?} {out}");
    }
    // The same without a unit: a factor, one name alone, or names only for the last raw numbers show that it is a quantity.
    let dbc = f.put("x.dbc", "BO_ 1 Exhaust: 4 ECU\n SG_ Lambda : 0|16@1+ (0.001,0) [0|0] \"\" X\n SG_ Gear : 16|4@1+ (1,-1) [0|0] \"\" X\n SG_ Mode : 20|2@1+ (1,0) [0|0] \"\" X\n SG_ Teeth : 24|8@1+ (1,0) [0|0] \"\" X\nBO_ 2 Intake: 2 ECU\n SG_ Flow : 0|8@1+ (1,0) [0|0] \"\" X\n SG_ Ratio : 8|8@1+ (0.5,0) [0|0] \"\" X\nVAL_ 1 Lambda 65535 \"Error\" ;\nVAL_ 1 Gear 0 \"R\" 1 \"N\" 2 \"1\" 3 \"2\" 4 \"3\" 5 \"4\" 6 \"5\" 7 \"6\" ;\nVAL_ 1 Mode 1 \"Auto\" 2 \"Manual\" 3 \"Off\" ;\nVAL_ 1 Teeth 254 \"Error\" 255 \"Reserve\" ;\nVAL_ 2 Flow 0 \"Sensor fault\" ;\nVAL_ 2 Ratio 0 \"Sensor fault\" 1 \"Idle\" ;\n");
    for (frames, limit, code, why) in [
        (&["001#FFFF0000", "001#FFFF0000"][..], "Lambda,0.9,,", 5, "\"Error\""),
        (&["001#E8030000", "001#4C040000"], "Lambda,0.9,,", 0, "2 values from 1 to 1.1"),
        (&["001#000000FE", "001#000000FE"], "Teeth,1,,", 5, "\"Error\""),
        (&["001#0000003C", "001#0000003C"], "Teeth,1,,", 0, "2 values from 60 to 60"),
        (&["002#0000", "002#0000"], "Flow,,20,", 5, "\"Sensor fault\""),
        (&["002#0A00", "002#1400"], "Flow,,20,", 0, "2 values from 10 to 20"),
        (&["002#0000", "002#0000"], "Ratio,,20,", 5, "\"Sensor fault\""),
        // Lists of states: gears that are counted from -1 on, and one that has no name for 0.
        (&["001#00000100", "001#00000300"], "Gear,-1,6,", 0, "2 values from 0 to 2, 2 with a name in the DBC file"),
        (&["001#00001000", "001#00002000"], "Mode,1,3,", 0, "2 values from 1 to 2, 2 with a name in the DBC file"),
    ] {
        let log: String = frames.iter().enumerate().map(|(n, d)| format!("({n}.0) can0 {d}\n")).collect();
        let (got, out) = f.held_by(&dbc, &log, limit, &[]);
        assert!(got == Some(code) && out.contains(why), "{frames:?} {limit}: {why}\n{got:?} {out}");
    }
    // The states of the example.
    let f = Folder::new("states");
    assert_eq!(f.held("(1.0) can0 123#803E5000\n(2.0) can0 123#803E5001\n", "Motor.State,0,1,-", &[]).0, Some(0));
}

/// The remark ends with a backslash, so the next line is read as a part of it, and 255 loses its name "Not available". 0xFF is 255 and
/// 0x50 is 80: without the backslash the first is no measurement, and the second passes.
#[test]
fn a_name_that_is_lost_in_a_remark_is_not_checked() {
    let f = Folder::new("remark");
    let dbc = |file: &str, folder: &str| f.put(file, &format!("BO_ 100 Engine: 1 ECU\n SG_ Temp : 0|8@1+ (1,0) [0|0] \"degC\" X\nCM_ SG_ 100 Temp \"logs in {folder}\";\nVAL_ 100 Temp 255 \"Not available\" ;\n"));
    let (good, bad) = (dbc("good.dbc", "D:"), dbc("bad.dbc", "D:\\"));
    for (dbc, data, code, why) in [(&good, "50", 0, "80 degC"), (&good, "FF", 5, "\"Not available\""), (&bad, "50", 5, "line 3: its text goes over several lines"), (&bad, "FF", 5, "line 3: its text goes over several lines")] {
        let (got, out) = f.held_by(dbc, &format!("(1.0) can0 064#{data}\n"), "Temp,-40,,degC", &[]);
        assert!(got == Some(code) && out.contains(why) && (code == 0 || !out.contains("PASS        Temp")), "{dbc} {data}: {why}\n{got:?} {out}");
    }
}

/// An ASC file whose copy stopped before the frame that is too fast, on the end of a line.
#[test]
fn an_asc_file_without_its_end_is_not_checked() {
    let f = Folder::new("asc");
    let begin = "date Wed Apr 19 10:00:00.000 am 2017\nbase hex  timestamps absolute\nBegin Triggerblock Wed Apr 19 10:00:00.000 am 2017\n";
    let good: String = (0..100).map(|n| format!("   {n}.000000 1  123             Rx   d 4 80 3E 50 01\n")).collect();
    let (bad, end, speed) = ("   100.000000 1  123             Rx   d 4 81 3E 50 01\n", "End TriggerBlock\n", "Motor.Speed,,4000,rpm");
    let (code, out) = f.held(&format!("{begin}{good}"), speed, &[]);
    assert!(code == Some(5) && out.contains("no End TriggerBlock") && !out.contains("PASS        Motor"), "{out}");
    assert_eq!(f.held(&format!("{begin}{good}{end}"), speed, &[]).0, Some(0));
    assert_eq!(f.held(&format!("{begin}{good}{bad}{end}"), speed, &[]).0, Some(3));
}

#[test]
fn what_is_wrong_in_the_call_is_refused() {
    let f = Folder::new("refused");
    for limit in ["Motor.Speed,,,rpm", "Motor.Speed,5,4,rpm", "Motor.Speed,,x,rpm", "Motor.Speed,,4,rpm\nSpeed,,5,rpm"] {
        assert_eq!(f.held(GOOD, limit, &[]).0, Some(2), "{limit}");
    }
    assert_eq!(f.held("hello\n", "Motor.Speed,,4000,rpm", &[]).0, Some(2));
    assert_eq!(f.held(GOOD, "Motor.Speed,,4000,rpm", &["--bus", "can7"]).0, Some(2));
    assert_eq!(run(&[&example("drive.log")]).0, Some(2));
}

#[test]
fn an_empty_row_of_the_limits_is_passed_over() {
    let f = Folder::new("empty-row");
    let (code, out) = f.held(GOOD, "Motor.Speed,,4000,rpm\r\n,,,\r", &[]);
    assert_eq!(code, Some(0), "{out}");
    // Empty rows alone are no limits.
    let (code, out) = f.held(GOOD, ",,,", &[]);
    assert!(code == Some(2) && out.contains("a heading and no rows"), "{out}");
    // A row with a number and no name is not empty.
    let (code, out) = f.held(GOOD, "Motor.Speed,,4000,rpm\n,,4000,rpm", &[]);
    assert_eq!(code, Some(5), "{out}");
}

#[test]
fn the_values_are_written_with_their_time_and_never_over_a_file() {
    let f = Folder::new("out");
    let to = f.0.join("values.csv").display().to_string();
    let (code, out) = f.held(GOOD, "Motor.Speed,,4000,rpm", &["--out", &to, "--signal", "Speed", "--signal", "Voltage"]);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(std::fs::read_to_string(&to).unwrap(), "time,bus,message,signal,value,unit\n100.000000,can0,Motor,Speed,4000,rpm\n100.100000,can0,Battery,Voltage,48,V\n");
    assert_eq!(f.held(GOOD, "Motor.Speed,,4000,rpm", &["--out", &to]).0, Some(2));
}
