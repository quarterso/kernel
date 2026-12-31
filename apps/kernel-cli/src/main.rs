//! `kernel-cli COMMAND [--name value ...] [--repo FOLDER]`: what Kernel's window does, as commands that print JSON.
//! `kernel-cli mcp` gives a coding agent the same commands. An agent can read, and take a checkpoint. It cannot
//! put files back: it gets the plan, and a person applies it.

use std::io::{BufReader, stdin, stdout};
use std::process::ExitCode;
use std::sync::Arc;

use kernel::api::{self, COMMANDS, Place};
use kernel::usage;
use quarter_mcp::server::Server;
use quarter_mcp::Registry;
use serde_json::{Map, Value, json};

fn whole_help() -> String {
    let mut t = "kernel-cli COMMAND [--name value ...] [--repo FOLDER]\nHelp for one command: kernel-cli COMMAND --help\n\n".to_string();
    for c in COMMANDS {
        t += &format!("  {:<11} {}\n", c.name, c.about);
        for a in c.args {
            t += &format!("              --{} {}{}\n", a.name, a.about, if a.needed { " (needed)" } else { "" });
        }
    }
    t += "  size        Hold a build against size-budget.txt: kernel-cli size ELF [--map MAP] [--budget FILE] [--before ELF] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  memory      How full each memory of the chip is, and what grew: kernel-cli memory ELF [--map MAP] [--before ELF [--before-map MAP]]\n";
    t += "  compare     Compare two test runs (JUnit XML) or two lockfiles (package-lock.json, uv.lock): kernel-cli compare BEFORE AFTER [--json]. Exit 3 when a test broke, 5 when a test is skipped now, is gone or is in a different suite, or when nothing could be compared, 2 bad input, else 0\n";
    t += "  fleet       Every repository in a folder: branch, what is changed, not pushed, behind: kernel-cli fleet [FOLDER] [--json]. Exit 0 all read, 5 none found or one not read, 2 bad folder\n";
    t += "  commit      Make ready the paths you name and commit them: kernel-cli commit --message TEXT [PATH ...] [--repo FOLDER]. Exit 0 done, 2 refused\n";
    t += "  branch      List the branches, switch to one, or make one: kernel-cli branch [NAME | --new NAME] [--repo FOLDER]. Exit 0 done, 2 refused\n";
    t += "  stack       Hold the worst chain of calls of each task against stack-budget.txt: kernel-cli stack [--ci FOLDER] [--budget FILE] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  name-log    Name the code addresses of a saved log from the ELF: kernel-cli name-log LOG --elf ELF [--json]. Exit 0 named from the same build, 3 another build (nothing named), 5 not checked, 2 bad input\n";
    t += "  gate        Hold the final image against release-gate.txt: kernel-cli gate ELF [--gate FILE] [--record] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  loop-timing Worst run time and jitter of a control loop from a trace: kernel-cli loop-timing TRACE.csv --period 1ms [--max-run T] [--max-jitter T] [--unit us] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  battery     Battery life from a current trace, and where the charge goes: kernel-cli battery TRACE.csv --capacity 100mAh --derate 80% --self-discharge 2%/year --cycle 10s --life 5y [--states FILE | --state-col NAME] [--voltage 3.3V] [--limit \"radio <= 30%\"] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  flash-wear  Years until the flash of settings and logs is worn out, from the layout: kernel-cli flash-wear FILE [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  tasks FILE  RTOS priority review, response time of each fixed-priority task against its deadline: kernel-cli tasks FILE [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  config-diff What changed between two Kconfig files (.config, sdkconfig) or two final zephyr.dts files, with optional rules for symbols: kernel-cli config-diff OLD NEW [--rules FILE] [--json]. Exit 0 same or every rule passes, 1 they differ, 3 a rule fails, 5 a rule is not checked, 2 bad input\n";
    t += "  same-build  Are two builds of the same source the same binary, where they differ by section and symbol, a likely cause only when the bytes show it, and the compiler each ELF records: kernel-cli same-build A B [--json]. Exit 0 same, 5 same but no compiler record, 1 they differ, 3 the compilers differ too, 2 bad input\n";
    t += "  coverage    Line, branch and function coverage of each file and of all from an lcov file, held against limits: kernel-cli coverage LCOV.info [--limits FILE] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  reset-cause The cause of a reset from a register value (STM32F4, STM32L4, nRF52, ESP32) or counted over a saved boot log: kernel-cli reset-cause --chip stm32f4 (--value 0x24000000 | --log BOOT.log) [--fail-on watchdog] [--json]. Exit 0 decoded, 3 a --fail-on cause happened, 5 not checked, 2 bad input\n";
    t += "  limits      Size and speed limits in one file that fail a build: kernel-cli limits LIMITS.txt [--elf ELF --map MAP --before ELF] [--measurements FILE] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  link-check  A GNU ld linker script against its map: memories that overlap, sections outside or over their memory, free space: kernel-cli link-check SCRIPT.ld --map MAP [--min-free FLASH=4KiB] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  clocks      A clock tree and a baud divider against the values from the manual that you type: kernel-cli clocks --input 8MHz [--step \"/8\" ...] [--target 80MHz --max-error 1%] [--baud 115200 --oversampling 16 --frac-bits 0 --max-baud-error 2%] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  fixed-point A fixed-point control law against a float reference over an input file: overflow headroom and rounding: kernel-cli fixed-point INPUT.csv --b \"0.5,0.25\" --a \"-0.5\" --word 16 --frac 15 --coef-frac 15 --acc-bits 32 --round nearest --overflow saturate [--max-error X] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  pwm-check   PWM and motor driver settings against the limits of the data sheet that you type: dead time, frequency, minimum pulse, resolution: kernel-cli pwm-check --timer-clock 72MHz --period-counts 3600 --dead-time 200ns [--min-frequency 15kHz ...] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  rollback    The anti-rollback counter record of a product: a kept history of release and counter; a release with a lower counter, or a reused one with a security fix, fails: kernel-cli rollback RECORD.csv [--release 2.0.0 --counter 4 | --image app.bin] [--security-fix yes [--add]] [--json]. Exit 0 all pass, 3 one failed, 2 bad input\n";
    t += "  trace       Each requirement linked to code and to a test: missing and dangling links, tests with no requirement, test results: kernel-cli trace REQUIREMENTS.csv --links LINKS.csv [--results FILE] [--tests-list FILE] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  hexview     View a binary, an Intel HEX or an S-record file: address range, gaps, bad checksums, a search for bytes: kernel-cli hexview FILE [--base ADDR] [--find \"DE AD\"] [--dump ADDR --length N] [--json]. Exit 0 all pass, 1 found, 3 a check failed, 5 not checked, 2 bad input\n";
    t += "  complexity  Cyclomatic complexity and size of each C/C++ function against limits you type: kernel-cli complexity FILE-OR-FOLDER ... [--max-complexity 10] [--max-lines 60] [--max-params 5] [--no-decisions NAME] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked (unbalanced braces, #else, a macro that may hide decisions), 2 bad input\n";
    t += "  analyse     Run cppcheck or clang-tidy (or read a saved report: cppcheck XML version 2, clang-tidy text) and triage the findings kept in a text file: kernel-cli analyse (--report FILE | --run TOOL PATH...) [--triage FILE] [--last FILE] [--add-new] [--json]. Exit 0 all false alarms with a reason, 3 one open, 5 tool missing or report cut, 1 old triage lines, 2 bad input\n";
    t += "  rule-class  Class each finding mandatory, required or advisory from the rule table that you type, and report compliance: kernel-cli rule-class --classes FILE (--report FILE | --run TOOL PATH...) [--json]. Exit 0 all pass, 3 one failed, 5 a rule with no class or a report cut, 2 bad input\n";
    t += "  deviations  A record of each deviation (rule, place, reason, safety impact, who, date) held against the findings; a mandatory rule cannot be deviated: kernel-cli deviations --records FILE --classes FILE (--report FILE | --run TOOL PATH...) [--json]. Exit 0 all pass, 3 one failed, 5 not checked, 1 old records, 2 bad input\n";
    t += "  secrets     Secrets in a tree: known key shapes, private key blocks and long random-looking values assigned to secret-looking names, with an allow file that needs a reason; a found secret is shown by its first 4 characters only: kernel-cli secrets PATH ... [--allow FILE] [--skip NAME] [--json]. Exit 0 none found, 3 found, 5 a file or link not read, 1 old allow lines, 2 bad input\n";
    t += "  field-triage Device reports (CSV or JSON lines: device, version, time, fault code or crash address, text) grouped by fault, counted by devices and versions, with first and last seen and the version it is new in: kernel-cli field-triage REPORTS [--format csv|jsonl] [--fail-above N] [--top N] [--json]. Exit 0 read whole, 3 over the limit, 5 a row not read, 2 bad input\n";
    t += "  migrate     A settings struct that changed between two versions: which fields move, are lost, change size or type or need a default, a typed rule for each, and the rules run on a made-up binary image with each value held against what it must be: kernel-cli migrate --old LAYOUT --new LAYOUT --rules RULES [--image OLD.bin --expect VALUES [--out NEW.bin]] [--json]. Exit 0 all pass, 3 a change with no rule or a wrong value, 5 not checked, 1 old rules, 2 bad input\n";
    t += "  lib-versions Which library versions a build used, from platformio.ini and .pio/libdeps, dependencies.lock and idf_component.yml, git submodules and CMake FetchContent, held against a list of allowed or required versions that you type; a floating version (a range, a branch, no tag) fails: kernel-cli lib-versions [PROJECT] [--list FILE] [--declared-only] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  run         Run one of the project's own tasks, or list them: kernel-cli run [NAME] [--repo FOLDER]. Only in a folder trusted in the window\n";
    t += "  build-twice Build the source twice in new folders and compare: kernel-cli build-twice --build CMD --artifact FILE [--compiler NAMES] [--record FILE]. Only in a trusted folder\n";
    t += "  shared      Data used by interrupts and the rest of the program: kernel-cli shared FILE-OR-FOLDER ... [--isr NAMES] [--json]. Exit 0, 3 or 5\n";
    t += "  state-machine State machines in C: every state handled, a way out, reachable: kernel-cli state-machine FILE-OR-FOLDER ... [--setter NAMES] [--final NAMES] [--initial NAMES] [--json]\n";
    t += "  rtos        FreeRTOS settings and task priorities: kernel-cli rtos FreeRTOSConfig.h [SOURCES ...] [--json]\n";
    t += "  config-why  Did the settings asked for reach the build: kernel-cli config-why FINAL FRAGMENT ... [--json]\n";
    t += "  variants    The boards and customers of one tree, and how they differ: kernel-cli variants [PROJECT] [--rules FILE] [--json]\n";
    t += "  swo         Read SWO (ITM) or RTT output from a file or a probe server: kernel-cli swo (FILE | --tcp HOST:PORT) [--format itm|rtt] [--port N] [--out FILE]\n";
    t += "  decode      A logic analyser's CSV decoded as UART, I2C, SPI or classic CAN: kernel-cli decode uart|i2c|spi|can CAPTURE.csv [wire options] [--json]. Exit 0 all pass, 3 a protocol fault, 5 one not checked, 2 bad input\n";
    t += "  packets     Read a pcap or pcapng of a networked device: each packet, conversations, DNS names, resets and retransmissions: kernel-cli packets FILE [--only P] [--host A] [--port N] [--packet N] [--fail-on reset,...] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  sniff       Read an exported BLE (btsnoop, HCI, link layer, nRF Sniffer) or USB (usbmon, USBPcap) sniffer file: kernel-cli sniff FILE [--only TEXT] [--list N] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  mocks       Make host mocks and stubs of a driver header: calls counted, arguments kept, return values set: kernel-cli mocks HEADER.h --out DIR [--only NAMES]. Exit 0 all mocked, 5 one not, 2 bad input\n";
    t += "  impact      A changed requirement to the code to work on and the tests to run: kernel-cli impact OLD.csv NEW.csv --links LINKS.csv [--plan FILE.md]. Exit 0 all placed, 3 one has no code or test, 2 bad input\n";
    t += "  problems    Problem reports with change control and monthly trends: kernel-cli problems FILE [--add|--close ID|--reopen ID] [--max-open critical=7] [--repo DIR]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  conflicts   Resolve merge conflicts: list each place with both sides, choose, and stage: kernel-cli conflicts [--file PATH --take 1=ours,2=theirs [--stage]] [--repo DIR]. Exit 0 none left, 3 one left, 5 one not read, 2 bad input\n";
    t += "  safe-state  Check that each handler for a lost command or watchdog reset sets the outputs you name: kernel-cli safe-state RULES.txt SOURCE.c ... It finds unsafe code and never says PASS: exit 3 one failed, 5 nothing unsafe found (not proven), 2 bad input\n";
    t += "  support     Support period and kept technical documentation of each product: kernel-cli support PRODUCTS.csv [--record] [--require FILES]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  definition    Where a name is defined (FILE:LINE:COLUMN), by clangd with compile_commands.json. kernel-cli definition --help\n";
    t += "  references    Every use of a name (FILE:LINE:COLUMN); places that spell it and are not uses are said. kernel-cli references --help\n";
    t += "  find-function Where the function NAME has its body. kernel-cli find-function --help\n";
    t += "  rename-symbol Rename across the project: FILE:LINE:COLUMN NEW [--apply]. kernel-cli rename-symbol --help\n";
    t += "  quick-fix     The problems of a file and their fixes: FILE [--apply N]. kernel-cli quick-fix --help\n";
    t += "  include-check Do the include paths and macros of the editor match the cross compiler: FILE. kernel-cli include-check --help\n";
    t += "  cubemx        A CubeMX project (.ioc) made a CMake project. kernel-cli cubemx --help\n";
    t += "  fault-handler Write a fault handler that keeps the registers across a reset. kernel-cli fault-handler --help\n";
    t += "  fault-record  Read the line that handler prints: LOG [--elf ELF]. kernel-cli fault-record --help\n";
    t += "  heap          Heap high water, leaks and fragmentation from an allocation trace. kernel-cli heap --help\n";
    t += "  bench         Time a program over several runs and hold it against a saved run. kernel-cli bench --help\n";
    t += "  hot           The functions the time goes into, from sampled program counters. kernel-cli hot --help\n";
    t += "  memory-faults Memory faults of a C program in plain words, with the line. kernel-cli memory-faults --help\n";
    t += "  ports         The serial ports and the speed the project talks at. kernel-cli ports --help\n";
    t += "  serial        Read a serial port with times, save it, send lines. kernel-cli serial --help\n";
    t += "  plot          Draw the numbers of a saved serial log. kernel-cli plot --help\n";
    t += "  registers     The core registers of a stopped program, a core file or a GDB server. kernel-cli registers --help\n";
    t += "  read-memory   Raw bytes of memory at an address or a variable. kernel-cli read-memory --help\n";
    t += "  peripheral    Peripheral registers by name from an SVD file, with values from a dump or a GDB server. kernel-cli peripheral --help\n";
    t += "  crash-blobs   Core dumps and fault records from the field, grouped by function. kernel-cli crash-blobs --help\n";
    t += "  math-cost     Software float, double and divide calls and FPU instructions of each function of an ARM ELF. kernel-cli math-cost --help\n";
    t += "  diff-review   The findings of GCC on the lines changed since REF, classed by your rules: kernel-cli diff-review --repo F --since REF --classes FILE\n";
    t += "  standard      Hold C++ or Rust against your coding standard: kernel-cli standard --lang cpp|rust --repo F --classes FILE\n";
    t += "  host-tests    Build and run the CMake host tests of a trusted project: kernel-cli host-tests --repo F\n";
    t += "  agent-changes Every change an agent session made: kernel-cli agent-changes --repo F --session LOG.jsonl\n";
    t += "  agent-proof   Which edited files a test ran for afterwards: kernel-cli agent-proof --repo F --session LOG.jsonl\n";
    t += "  sbom          Bill of materials from the linker map: kernel-cli sbom --map M --repo F --out SBOM.json. With --nvd FOLDER --cpes CPES.csv --online also the CVEs of each library\n";
    t += "  pins          Every pin in the code against the KiCad board: kernel-cli pins --repo F\n";
    t += "  part-check    Parts against what the design needs, their pins and the build: kernel-cli part-check PARTS.csv --needs NEEDS.csv --part NAME\n";
    t += "  errata        Which silicon errata apply to your revision and which are handled: kernel-cli errata ERRATA.csv --chip NAME --revision REV\n";
    t += "  microros      micro-ROS colcon.meta against what the firmware makes: kernel-cli microros colcon.meta --transport udp (--code FOLDER | --need nodes=1,...) --message BYTES\n";
    t += "  sdk-diff      What a vendor SDK upgrade changed and what your project uses of it: kernel-cli sdk-diff OLD NEW --repo FOLDER\n";
    t += "  soup          Third-party code with its known faults: kernel-cli soup --repo FOLDER --list SOUP.csv --faults FAULTS.csv\n";
    t += "  release-notes Release notes with the tested board and bootloader matrix: kernel-cli release-notes --releases R.csv --version V --tested T.csv\n";
    t += "  hsi           Write the hardware-software interface specification: kernel-cli hsi --signals S.csv --out HSI.md\n";
    t += "  design-doc    Write architecture and detailed design by safety class: kernel-cli design-doc ITEMS.csv --out DESIGN.md\n";
    t += "  driver        Write a C driver from a register table of a datasheet: kernel-cli driver REGS.csv --name NAME --bus i2c --out FOLDER\n";
    t += "  status-report A status report for a manager (Markdown or Excel): kernel-cli status-report --repo FOLDER --since DATE --out FILE\n";
    t += "  jira          Pick a task from the CSV that Jira exports: kernel-cli jira EXPORT.csv [--issue KEY] [--out TASK.md]\n";
    t += "  boards        Pick the board or environment to build for (PlatformIO, CMake presets, Arduino profiles): kernel-cli boards [--repo FOLDER] [--pick NAME [--build]]\n";
    t += "  reset-halt    Reset a Cortex-M through the GDB server of its probe and halt it at the first line, or at a function: kernel-cli reset-halt ELF --server HOST:PORT [--to main]. Exit 0 there, 3 elsewhere, 5 not checked, 2 bad input\n";
    t += "  semihost      Read what a Cortex-M prints through semihosting, through the GDB server of its probe: kernel-cli semihost --server HOST:PORT [--seconds N] [--reset]. Exit 0 read, 3 the program ended with an error, 5 something was not read, 2 bad input\n";
    t += "  flash-image   Write an image that is already built into a chip through the GDB server of the probe you name, and read it back: kernel-cli flash-image IMAGE --server HOST:PORT [--base ADDRESS] [--yes]. Without --yes it shows the plan. Exit 0 written and the same, 3 not, 5 nothing written, 2 bad input\n";
    t += "  rtos-threads  List the tasks of an RTOS on a halted chip, each with its name and place, through the GDB server of its probe: kernel-cli rtos-threads ELF --server HOST:PORT [--json]\n";
    t += "  rtt           Read SEGGER RTT out of the chip's memory through the GDB server of any probe: kernel-cli rtt --server HOST:PORT --elf ELF [--seconds N] [--reset]. Exit 0 read, 5 something was not read, 2 bad input\n";
    t += "  chip-debug    Debug the program on a Cortex-M through the GDB server of its probe: step by line, breakpoints, watchpoints, calls, variables, live values, several cores, scripts: kernel-cli chip-debug ELF --server HOST:PORT [--do \"break main; run\" | --script FILE]. Exit 0 done, 3 an expect failed or another build is on the chip, 5 a command could not be done, 2 bad input\n";
    t += "  probes        List the debug probes that are plugged in (J-Link, ST-LINK, CMSIS-DAP) and start the GDB server of one: kernel-cli probes [--pick SERIAL] [--target NAME] [--with openocd|pyocd|jlink] [--port N] [--start]. Exit 0 listed or ended well, 3 the server failed, 5 none, or more than one and none chosen, 2 bad input\n";
    t += "  build         Build a CMake, Zephyr (west) or ESP-IDF project for the board you name, and name the program that came out: kernel-cli build [--repo FOLDER] [--board NAME] [--toolchain FILE] [--yes]. Only in a trusted folder. Exit 0 built, 3 failed, 5 not built or no program came out, 2 bad input\n";
    t += "  upload        Build the project, flash the board with its own tool and read its serial port, in one go: kernel-cli upload [--port PORT] [--expect TEXT] --yes. Exit 0 uploaded and read, 3 failed, 5 not checked, 2 bad input\n";
    t += "  irq-latency   Interrupt latency and jitter from a capture of the event and a pin of the handler: kernel-cli irq-latency CAPTURE.csv --event COL:rise --response COL:rise [--max 5us] [--max-jitter 1us] [--sample 10ns]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  soak          Run a program again and again until a rare fault comes, keep what it printed, and try its seed again: kernel-cli soak [--runs N] [--seed-env NAME] [--keep FOLDER] [--max-rate 1%] -- PROGRAM. Only in a trusted folder. Exit 0 rare enough, 3 it failed, 5 more runs are needed, 2 bad input\n";
    t += "  task-flow     The flow between FreeRTOS tasks and interrupts in C: who gives and takes each queue, semaphore and mutex, waits that never end, blocking in an interrupt, mutexes in opposite order: kernel-cli task-flow FILE-OR-FOLDER ... [--isr NAMES]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  remote        Work on a project on another computer over your own ssh: copy it here, send changes back, build there, fetch the result: kernel-cli remote open HOST:FOLDER HERE, remote status|update|push HERE, remote run HERE -- COMMAND, remote get HERE FILE. Exit 0 done, 3 changed on both sides, 5 something left out, 2 bad input or no connection\n";
    t += "  container-build Build inside a container whose image is pinned by its digest: kernel-cli container-build --image NAME@sha256:DIGEST [--artifact FILE] [--record FILE] [--pull] [--network] --yes -- COMMAND. Only in a trusted folder. Exit 0 built, 3 failed, 5 nothing was run, 2 bad input\n";
    t += "  toolbox       Install and update the platforms, toolchains and libraries of a project from toolbox.txt, each held against its SHA-256: kernel-cli toolbox [search WORD|add NAME|install|update|remove NAME|env] [--yes]. Exit 0 all is here, 3 a sum is wrong or a library was changed, 5 something is missing or newer, 2 bad input\n";
    t += "  init-code     Write the code that sets the clocks and pins of an STM32F4 from a CubeMX project or a list, again and again, and keep what you wrote between the USER CODE marks: kernel-cli init-code BOARD.txt|PROJECT.ioc --out FOLDER. Exit 0 written, 3 changed elsewhere by hand or over a limit, 2 bad input\n";
    t += "  pin-config    Set the pins and clocks of a microcontroller in its STM32CubeMX project, in place, and refuse what does not fit: kernel-cli pin-config PROJECT.ioc [--set PA5=output] [--label PA5=LED] [--clock pllp=4] [--print]. Exit 0 listed or saved, 3 refused, 2 bad input\n";
    t += "  esp-panic     The last panic of an ESP32 in a saved serial log, each address named from the ELF of the build that crashed: kernel-cli esp-panic LOG [--elf ELF] [--json]. Exit 0 all named and the build proven, 3 another build, 5 not all known, 2 no panic\n";
    t += "  sleep-check   Sleep and wake setup of ESP-IDF, STM32 HAL and AVR code: kernel-cli sleep-check FILE-OR-FOLDER ... [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  irq-review    Interrupt priorities against FreeRTOS and the priority bits, the stack exceptions push, and privilege: kernel-cli irq-review FILE-OR-FOLDER ... [--max-syscall N] [--prio-bits N] [--fpu yes|no]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input\n";
    t += "  overview      One page on a code base that is new to you: README, languages, where it starts, interrupt handlers, tasks, files that change most, notes: kernel-cli overview [--repo FOLDER] [--json]\n";
    t += &kernel::more_b::usage();
    t + "  mcp         The same commands as tools for a coding agent, over standard input and output\n\nTo apply a plan you have seen: kernel-cli put-back --checkpoint SESSION/N --yes PLAN\n"
}

/// The lines of the whole help that are about one command.
fn lines_of(name: &str) -> Option<String> {
    let all = whole_help();
    let mut on = false;
    let mut out = String::new();
    for l in all.lines().skip(1) {
        let text = l.trim_start();
        // A command stands two spaces in, and its options further.
        match l.len() - text.len() {
            2 => on = text.split_whitespace().next() == Some(name),
            0 | 1 => on = false,
            _ => {}
        }
        if on {
            out += &if l.len() - text.len() == 2 { format!("kernel-cli {text}\n") } else { format!("{l}\n") };
        }
    }
    (!out.is_empty()).then_some(out)
}

/// A usage without the lines of the other commands that share it, such as those of `branch` for `commit`.
fn only(usage: &str, name: &str) -> String {
    let of_other = |l: &str| l.strip_prefix("kernel-cli ").and_then(|r| r.split(' ').next()).is_some_and(|c| c.split('|').all(|c| c != name));
    usage.lines().filter(|l| !of_other(l)).collect::<Vec<_>>().join("\n")
}

/// `kernel-cli COMMAND --help`: that command alone. A command with a longer usage of its own prints that one.
fn help(name: &str, field: Option<fn(&[String]) -> (String, String, i32)>) -> ExitCode {
    let own = field.and_then(|command| {
        // Every command refuses an option that it does not have before it does anything, with its usage below that line.
        let (_, err, _) = command(&["--help".to_string()]);
        err.split_once("\n\n").filter(|(why, _)| why.contains("--help") && !why.contains('\n')).map(|x| only(x.1, name))
    });
    match own.or_else(|| lines_of(name)) {
        Some(text) => {
            println!("{}", text.trim_end());
            ExitCode::SUCCESS
        }
        None => {
            eprintln!("kernel-cli: there is no command {name}. See kernel-cli --help");
            ExitCode::from(2)
        }
    }
}

/// `--name value` pairs. A lone `--name` at the end, or before another, is true.
fn read(words: &[String]) -> Result<Map<String, Value>, String> {
    let (mut out, mut i) = (Map::new(), 0);
    while i < words.len() {
        let name = words[i].strip_prefix("--").filter(|n| !n.is_empty()).ok_or_else(|| format!("{} is not a --name", words[i]))?;
        match words.get(i + 1).filter(|w| !w.starts_with("--")) {
            Some(v) => {
                out.insert(name.into(), json!(v));
                i += 2;
            }
            None => {
                out.insert(name.into(), json!(true));
                i += 1;
            }
        }
    }
    Ok(out)
}

fn place(args: &mut Map<String, Value>) -> Result<Place, String> {
    let repo = match args.remove("repo") {
        Some(Value::String(r)) => r,
        Some(_) => return Err("--repo needs a folder".into()),
        None => ".".into(),
    };
    let full = std::path::absolute(&repo).map_err(|e| e.to_string())?;
    if !full.is_dir() {
        return Err(format!("{} is not a folder", full.display()));
    }
    Ok(Place { root: api::top_folder(&full), data: api::data_dir(), engine: kernel::source::engine_for_this_app() })
}

fn run(words: &[String]) -> Result<Value, String> {
    let Some(name) = words.first().filter(|w| !matches!(w.as_str(), "help" | "--help" | "-h")) else {
        print!("{}", whole_help());
        return Ok(Value::Null);
    };
    if name != "mcp" && api::find(name).is_none() {
        return Err(format!("there is no command {name}. See kernel-cli --help"));
    }
    // What is wrong comes first, and then the usage of this command alone.
    let of_this = |why: String| lines_of(name).map_or(why.clone(), |u| format!("{why}\n\n{u}"));
    let mut args = read(&words[1..]).map_err(of_this)?;
    let place = place(&mut args)?;
    if name == "mcp" {
        serve(place).map_err(|e| e.to_string())?;
        return Ok(Value::Null);
    }
    let command = api::find(name).ok_or_else(|| format!("there is no command {name}. See kernel-cli --help"))?;
    if let (Some(plan), "put-back") = (args.get("yes"), command.name) {
        let plan = plan.as_str().ok_or("--yes needs the id of the plan you saw")?;
        let at = args.get("checkpoint").and_then(Value::as_str).ok_or("--checkpoint is needed with --yes")?;
        return api::apply(&place, at, plan, args.get("path").and_then(Value::as_str), args.get("without-ignored").is_none());
    }
    if let Some(a) = args.keys().find(|k| !command.args.iter().any(|a| a.name == k.as_str())) {
        return Err(of_this(format!("{name} has no --{a}")));
    }
    // A word that is missing is answered as a wrong one is: with the usage of this command.
    (command.run)(&place, &Value::Object(args)).map_err(|why| if why.ends_with("\" is needed") { of_this(format!("{name}: {why}")) } else { why })
}

fn registry(place: Place) -> Registry {
    let (mut r, place) = (Registry::new(), Arc::new(place));
    for c in COMMANDS {
        let fields: Map<String, Value> = c.args.iter().map(|a| (a.name.to_string(), json!({"type": "string", "description": a.about}))).collect();
        let needed: Vec<&str> = c.args.iter().filter(|a| a.needed).map(|a| a.name).collect();
        let p = place.clone();
        // An agent has no way to apply a put-back: the command only plans, and nothing here calls `apply`.
        r.add_read(&format!("kernel_{}", c.name.replace('-', "_")), c.about, json!({"type": "object", "properties": fields, "required": needed}), move |v| (c.run)(&p, v));
    }
    r.mark_adds("kernel_checkpoint");
    r
}

fn serve(place: Place) -> std::io::Result<()> {
    Server { registry: registry(place), name: "kernel".into(), version: env!("CARGO_PKG_VERSION").into() }.serve(BufReader::new(stdin().lock()), stdout().lock())
}

fn main() -> ExitCode {
    // Before any command: a folder that was not trusted in the window runs nothing of its own here either, and an agent
    // that is served from here (`mcp`) gets the same answer.
    kernel::run_task::use_window_settings();
    // The build: the room holds every program it hands on to the commit it was built from.
    let words: Vec<String> = std::env::args().skip(1).collect();
    if words.first().map(String::as_str) == Some("--version") {
        println!("kernel-cli {} ({})", env!("CARGO_PKG_VERSION"), option_env!("QUARTER_COMMIT").unwrap_or("unknown"));
        return ExitCode::SUCCESS;
    }
    // `kernel-cli help COMMAND` is `kernel-cli COMMAND --help`.
    let words = match &words[..] {
        [h, c] if h == "help" && !c.starts_with('-') => vec![c.clone(), "--help".into()],
        _ => words,
    };
    let first = words.first().map(String::as_str);
    // The field commands: each reads files, writes nothing, and ends with 0, 3, 5 or 2 (and 1 when it only found a difference).
    let field: Option<fn(&[String]) -> (String, String, i32)> = match first {
        // `size` holds a build against size-budget.txt and ends with 0 (all pass), 3 (one failed) or 5 (one not checked), for CI.
        Some("size") => Some(kernel::budget::cli),
        // `memory` prints the Size page as text: each memory of the chip, and what grew since the build before.
        Some("memory") => Some(kernel::size::cli),
        // `gate` holds the image that is about to ship against release-gate.txt, with the same exit codes.
        Some("gate") => Some(kernel::gate::cli),
        // `name-log` names the code addresses of a saved log of the board from the ELF, and refuses another build's.
        Some("name-log") => Some(kernel::monitor::name_log_cli),
        // `compare` sets two JUnit runs or two lockfiles side by side.
        Some("compare") => Some(kernel::deps::cli),
        // `fleet` looks at every repository of a folder; it writes nothing and fetches nothing.
        Some("fleet") => Some(kernel::fleet::cli),
        // `commit` and `branch` do what the Git panel does, from the command line. Not offered to an agent.
        Some("commit") => Some(|a| kernel::git::cli("commit", a)),
        Some("branch") => Some(|a| kernel::git::cli("branch", a)),
        // `stack` holds the worst chain of calls of each task against stack-budget.txt, with the same exit codes.
        Some("stack") => Some(kernel::stack_budget::cli),
        Some("loop-timing") => Some(kernel::loop_timing::cli),
        Some("battery") => Some(kernel::battery::cli),
        Some("flash-wear") => Some(kernel::flash_wear::cli),
        // `kernel-cli tasks` with no file is the old command (how to build and test); with a file it is the priority review.
        Some("tasks") if words.get(1).is_some_and(|a| !a.starts_with('-')) => Some(kernel::tasks::cli),
        Some("config-diff") => Some(kernel::config_diff::cli),
        Some("same-build") => Some(kernel::same_build::cli),
        Some("coverage") => Some(kernel::coverage::cli),
        Some("reset-cause") => Some(kernel::reset_cause::cli),
        Some("limits") => Some(kernel::limits::cli),
        Some("link-check") => Some(kernel::link_check::cli),
        Some("clocks") => Some(kernel::clocks::cli),
        Some("fixed-point") => Some(kernel::fixed_point::cli),
        Some("pwm-check") => Some(kernel::pwm::cli),
        Some("rollback") => Some(kernel::rollback::cli),
        Some("trace") => Some(kernel::trace::cli),
        Some("hexview") => Some(kernel::hexview::cli),
        Some("complexity") => Some(kernel::complexity::cli),
        Some("analyse") => Some(kernel::analyse::cli),
        Some("rule-class") => Some(kernel::rules::class_cli),
        Some("deviations") => Some(kernel::rules::deviations_cli),
        Some("secrets") => Some(kernel::secrets::cli),
        Some("field-triage") => Some(kernel::field_triage::cli),
        Some("migrate") => Some(kernel::migrate::cli),
        Some("lib-versions") => Some(kernel::lib_versions::cli),
        Some("shared") => Some(kernel::shared_data::cli),
        Some("state-machine") => Some(kernel::state_machine::cli),
        Some("rtos") => Some(kernel::rtos_config::cli),
        Some("config-why") => Some(kernel::config_why::cli),
        Some("variants") => Some(kernel::variants::cli),
        Some("swo") => Some(kernel::swo::cli),
        Some("run") => Some(kernel::run_task::run_cli),
        Some("build-twice") => Some(kernel::run_task::twice_cli),
        Some("decode") => Some(kernel::decode::cli),
        Some("packets") => Some(kernel::packets::cli),
        Some("sniff") => Some(kernel::sniff::cli),
        Some("mocks") => Some(kernel::mocks::cli),
        Some("impact") => Some(kernel::impact::cli),
        Some("problems") => Some(kernel::problems::cli),
        Some("conflicts") => Some(kernel::conflicts::cli),
        Some("safe-state") => Some(kernel::safe_state::cli),
        Some("support") => Some(kernel::support::cli),
        Some("peripheral") => Some(kernel::svd::cli),
        Some("crash-blobs") => Some(kernel::crash_blobs::cli),
        Some("math-cost") => Some(kernel::math_cost::cli),
        Some("registers") => Some(kernel::target_state::registers_cli),
        Some("read-memory") => Some(kernel::target_state::memory_cli),
        Some("definition") => Some(kernel::code_nav::definition_cli),
        Some("references") => Some(kernel::code_nav::references_cli),
        Some("find-function") => Some(kernel::code_nav::find_cli),
        Some("rename-symbol") => Some(kernel::code_nav::rename_cli),
        Some("quick-fix") => Some(kernel::code_nav::fix_cli),
        Some("include-check") => Some(kernel::code_nav::include_cli),
        Some("cubemx") => Some(kernel::cubemx::cli),
        Some("fault-handler") => Some(kernel::fault_handler::write_cli),
        Some("fault-record") => Some(kernel::fault_handler::read_cli),
        Some("heap") => Some(kernel::heap::cli),
        Some("bench") => Some(kernel::profile::bench_cli),
        Some("hot") => Some(kernel::profile::hot_cli),
        Some("memory-faults") => Some(kernel::memory_faults::cli),
        Some("ports") => Some(kernel::serial_cli::ports_cli),
        Some("serial") => Some(kernel::serial_cli::serial_cli),
        Some("upload") => Some(kernel::serial_cli::upload_cli),
        Some("plot") => Some(kernel::serial_cli::plot_cli),
        Some("part-check") => Some(kernel::parts::cli),
        Some("diff-review") => Some(kernel::review_diff::diff_cli),
        Some("standard") => Some(kernel::review_diff::std_cli),
        Some("host-tests") => Some(kernel::host_tests::cli),
        Some("agent-changes") => Some(kernel::agent_log::changes_cli),
        Some("agent-proof") => Some(kernel::agent_log::proof_cli),
        Some("sbom") => Some(kernel::sbom::cli),
        Some("pins") => Some(kernel::pins::cli),
        Some("errata") => Some(kernel::errata::cli),
        Some("microros") => Some(kernel::microros::cli),
        Some("sdk-diff") => Some(kernel::sdk_diff::cli),
        Some("soup") => Some(kernel::soup::cli),
        Some("release-notes") => Some(kernel::releases::cli),
        Some("hsi") => Some(kernel::hsi::cli),
        Some("design-doc") => Some(kernel::design_doc::cli),
        Some("driver") => Some(kernel::driver::cli),
        Some("status-report") => Some(kernel::status::cli),
        Some("overview") => Some(kernel::tour::cli),
        Some("irq-review") => Some(kernel::irq_review::cli),
        Some("reset-halt") => Some(kernel::reset_halt::cli),
        Some("semihost") => Some(kernel::semihost::cli),
        Some("flash-image") => Some(kernel::flash_image::cli),
        Some("chip-debug") => Some(kernel::chip_debug::cli),
        Some("probes") => Some(kernel::probes::cli),
        Some("build") => Some(kernel::firmware_build::cli),
        Some("irq-latency") => Some(kernel::irq_latency::cli),
        Some("soak") => Some(kernel::soak::cli),
        Some("task-flow") => Some(kernel::task_flow::cli),
        Some("remote") => Some(kernel::remote::cli),
        Some("container-build") => Some(kernel::container_build::cli),
        Some("toolbox") => Some(kernel::toolbox::cli),
        Some("init-code") => Some(kernel::init_code::cli),
        Some("pin-config") => Some(kernel::pin_config::cli),
        Some("esp-panic") => Some(kernel::esp_panic::cli),
        Some("rtt") => Some(kernel::rtt::cli),
        Some("rtos-threads") => Some(kernel::rtos_threads::cli),
        Some("sleep-check") => Some(kernel::sleep_check::cli),
        Some("boards") => Some(kernel::board_pick::cli),
        Some("jira") => Some(kernel::jira::cli),
        Some(name) if kernel::more_b::find(name).is_some() => kernel::more_b::find(name),
        _ => None,
    };
    if let Some(name) = first.filter(|_| usage::asks(&words[1..])) {
        return help(name, field);
    }
    if let Some(command) = field {
        let (out, err, code) = command(&words[1..]);
        print!("{out}");
        if !err.is_empty() {
            eprintln!("kernel-cli: {err}");
        }
        return ExitCode::from(u8::try_from(code).unwrap_or(2));
    }
    match run(&words) {
        Ok(Value::Null) => ExitCode::SUCCESS,
        Ok(v) => {
            // A review asked for as text is for people and pull requests.
            match v.get("text").and_then(Value::as_str).filter(|_| v.as_object().is_some_and(|o| o.len() == 1)) {
                Some(t) => print!("{t}"),
                None => println!("{v:#}"),
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("kernel-cli: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_read_in_pairs() {
        let w = |t: &str| t.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(Value::Object(read(&w("--text main --regex --repo /x")).unwrap()), json!({"text": "main", "regex": true, "repo": "/x"}));
        assert!(read(&w("main")).is_err() && read(&w("--")).is_err());
    }

    #[test]
    fn an_agent_gets_every_command_and_none_that_applies() {
        let r = registry(Place { root: "/none".into(), data: None, engine: "no-such-engine".into() });
        let names: Vec<&str> = r.listed().iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names.len(), COMMANDS.len());
        assert!(names.contains(&"kernel_put_back") && !names.iter().any(|n| n.contains("apply") || n.contains("yes")));
        // An extra "yes" from an agent changes nothing about what the tool does.
        assert!(r.call("kernel_put_back", json!({"checkpoint": "a/0", "yes": "x"})).is_err());
    }
}
