//! The commands of the later jobs, each with its line of help, so that `kernel-cli` needs one arm for all of them.

type Cli = fn(&[String]) -> (String, String, i32);

const COMMANDS: &[(&str, &str, Cli)] = &[
    ("unit-tests", "Build the host tests of firmware logic with the C compiler alone and run them: kernel-cli unit-tests FOLDER --with SOURCE.c ... [--include DIR ...] [--repo FOLDER]", crate::unit_tests::cli),
    ("emulate", "Run firmware in an emulator and hold what it prints: kernel-cli emulate IMAGE --on native|QEMU-MACHINE --expect TEXT ... [--reject TEXT] [--seconds 30] [--repo FOLDER]", crate::emulate::cli),
    ("take-back", "List the changes since the last commit, and put one of them, a file or all back: kernel-cli take-back [--file PATH [--change N] | --all] [--yes PLAN] [--repo FOLDER]", crate::take_back::cli),
    ("agent-copy", "A second agent in its own copy of the project, and its work back: kernel-cli agent-copy [new | bring NAME | remove NAME] [--repo FOLDER]", crate::agent_copy::cli),
    ("sign-image", "Sign a release image for MCUboot with your own Ed25519 key: kernel-cli sign-image IMAGE.bin --key KEY.pem --version 1.2.3 --header-size 0x200 [--pad-header] [--slot-size BYTES] --out SIGNED.bin", crate::sign_image::sign_cli),
    ("signed-check", "Hold a signed MCUboot image against the public key: kernel-cli signed-check SIGNED.bin --public PUB.pem", crate::sign_image::check_cli),
    ("risks", "The risk assessment before a release, held to your own matrix and to the tests of its measures: kernel-cli risks RISKS.csv --matrix MATRIX.csv --assets ASSETS.csv --release VERSION [--tests REPORT.xml] [--out RISKS.md]", crate::risks::cli),
    ("secure-image", "Signature, encryption and debug lock of a final image of MCUboot or ESP-IDF: kernel-cli secure-image SIGNED.bin --public PUB.pem [--plain APP.bin | --not-encrypted] [--option-bytes DUMP.bin --option-base ADDRESS --lock RULE ...]", crate::secure_image::cli),
    ("in-service", "Telemetry of devices in the field against their specification, and which are silent: kernel-cli in-service SPEC.csv TELEMETRY.csv ... --devices DEVICES.csv --now TIME --silent-after 24h, or for as long as it runs, with an alert for each new fault: kernel-cli in-service watch SPEC.csv --inbox FOLDER --devices DEVICES.csv --silent-after 24h --alerts ALERTS.csv [--listen ADDRESS:PORT] [--on-alert PROGRAM]", crate::in_service::cli),
    ("safe-run", "Outputs go to their safe state in time on a lost command or a watchdog reset, held against a trace: kernel-cli safe-run RULES.txt SOURCE.c ... --elf ELF --trace TRACE.csv --times TIMES.csv [--release EVENT]", crate::safe_trace::cli),
    ("spec-test", "Record what hardware prints on its serial port and hold it against its specification: kernel-cli spec-test SPEC.csv --unit SERIAL --port PORT --baud N --log NEW.log [--seconds 10] [--out REPORT.md], or --from LOG", crate::spec_test::cli),
    ("can-signals", "The signals of a saved CAN log by the names and units of a DBC file, held against limits: kernel-cli can-signals LOG --dbc FILE.dbc [--limits LIMITS.csv] [--signal NAME ...] [--bus NAME] [--out VALUES.csv] [--json]", crate::can::signals::cli),
    ("crash", "The crash dump of a Cortex-M board that is not on the desk, from the dump to the page: kernel-cli crash DUMP --elf FW.elf [--ram FILE@ADDRESS ...] [--flash FILE@ADDRESS ...] [--show VAR ...] [--tasks] [--to PAGE.html] [--json]. The arguments and locals of the call stack are listed, and --show adds a variable of your choice. The tasks of Zephyr and FreeRTOS are listed with their stacks and calls, and --tasks demands that all of them are found. DUMP can also be a dump of CrashCatcher, or the registers of a debugger with the RAM as a file in --ram. --flash compares the program memory of the chip with the ELF, which proves the build without a build ID. Exit 0 the fault, its place and the whole call stack are known and the build is proven, 3 another build, 5 not all is known, 2 bad input", crate::crash_cli::cli),
];

pub fn find(name: &str) -> Option<Cli> {
    COMMANDS.iter().find(|c| c.0 == name).map(|c| c.2)
}

pub fn usage() -> String {
    COMMANDS.iter().map(|(name, about, _)| format!("  {name:<11} {about}\n")).collect()
}
