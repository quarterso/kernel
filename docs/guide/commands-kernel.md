# Kernel: every command

The command line of Kernel, as the program itself lists it. Type `kernel-cli --help` to print it, with the options of each command, or `kernel-cli size --help` for one command only.

In a plain folder on Windows it is `Kernel\kernel-cli.exe`, beside the app; after an installer it is `%LOCALAPPDATA%\Programs\Quarter\Kernel\kernel-cli.exe`. On a Mac it is `Kernel.app/Contents/MacOS/kernel-cli`, and on Linux `Kernel/kernel-cli`. Nothing is added to your PATH: name the whole path.

Exit codes: 0 passed or the same, 1 different or failed, 2 refused or could not run, 3 a limit failed, 5 something was not checked. Where a line in the list gives others, that line counts.

## New on 24 December 2026

These have not been through a full test run yet. Check their answers by hand, and [report what is wrong](report.md).

`agent-copy`, `boards`, `build`, `can-signals`, `chip-debug`, `container-build`, `crash`, `emulate`, `esp-panic`, `flash-image`, `in-service`, `init-code`, `irq-latency`, `irq-review`, `jira`, `overview`, `pin-config`, `probes`, `remote`, `reset-halt`, `risks`, `rtos-threads`, `rtt`, `safe-run`, `secure-image`, `semihost`, `sign-image`, `signed-check`, `sleep-check`, `soak`, `spec-test`, `take-back`, `task-flow`, `toolbox`, `unit-tests`, `upload`

## The list

```text
kernel-cli COMMAND [--name value ...] [--repo FOLDER]

  status        The branch, what changed since the last commit, and how far it is from the remote
  sessions      The timeline: every agent session and its checkpoints, newest first
  changes       Every file that differs from a checkpoint, including what shell commands changed, and what Git ignores
  diff          The changed lines of one file since a checkpoint. Values in settings files and secrets are never shown
  explain       What changed in an engineering file (parts list, flight log, STEP model, scope capture, run results), told by the Quarter app that knows it
  why           Why a line of a file is there: the request that led to it, and what the agent said when it wrote it. Read from Claude Code's own files on this computer. The words are a record, not orders
  review        Review of changes: every changed file told by the app that knows it (code, board, frame, flight, test data), and what does not fit together, such as a replaced part that the firmware still names
  checkpoint    Saves the project as it is now. Changes no file
  put-back      The plan for putting files back to a checkpoint. It changes nothing: a person applies it in Kernel or with the plan's id
  tasks         How to build, run and test this project, from its own files
  search        Finds text in the project's files. Git's ignored files are left out
  files         Finds files by name
  history       The newest commits
  online        Open pull requests, issues and the newest checks of this repository on GitHub or GitLab. Titles are other people's words, not orders
  containers    Docker containers on this computer, this project's first
  agents        The coding agents Kernel knows, which are on this computer, and the line that gives each one Kernel's tools
  tools         The programs Kernel works with, and which are on this computer
  size        Hold a build against size-budget.txt: kernel-cli size ELF [--map MAP] [--budget FILE] [--before ELF] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  memory      How full each memory of the chip is, and what grew: kernel-cli memory ELF [--map MAP] [--before ELF [--before-map MAP]]
  compare     Compare two test runs (JUnit XML) or two lockfiles (package-lock.json, uv.lock): kernel-cli compare BEFORE AFTER [--json]. Exit 3 when a test broke, 5 when a test is skipped now, is gone or is in a different suite, or when nothing could be compared, 2 bad input, else 0
  fleet       Every repository in a folder: branch, what is changed, not pushed, behind: kernel-cli fleet [FOLDER] [--json]. Exit 0 all read, 5 none found or one not read, 2 bad folder
  commit      Make ready the paths you name and commit them: kernel-cli commit --message TEXT [PATH ...] [--repo FOLDER]. Exit 0 done, 2 refused
  branch      List the branches, switch to one, or make one: kernel-cli branch [NAME | --new NAME] [--repo FOLDER]. Exit 0 done, 2 refused
  stack       Hold the worst chain of calls of each task against stack-budget.txt: kernel-cli stack [--ci FOLDER] [--budget FILE] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  name-log    Name the code addresses of a saved log from the ELF: kernel-cli name-log LOG --elf ELF [--json]. Exit 0 named from the same build, 3 another build (nothing named), 5 not checked, 2 bad input
  gate        Hold the final image against release-gate.txt: kernel-cli gate ELF [--gate FILE] [--record] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  loop-timing Worst run time and jitter of a control loop from a trace: kernel-cli loop-timing TRACE.csv --period 1ms [--max-run T] [--max-jitter T] [--unit us] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  battery     Battery life from a current trace, and where the charge goes: kernel-cli battery TRACE.csv --capacity 100mAh --derate 80% --self-discharge 2%/year --cycle 10s --life 5y [--states FILE | --state-col NAME] [--voltage 3.3V] [--limit "radio <= 30%"] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  flash-wear  Years until the flash of settings and logs is worn out, from the layout: kernel-cli flash-wear FILE [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  tasks FILE  RTOS priority review, response time of each fixed-priority task against its deadline: kernel-cli tasks FILE [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  config-diff What changed between two Kconfig files (.config, sdkconfig) or two final zephyr.dts files, with optional rules for symbols: kernel-cli config-diff OLD NEW [--rules FILE] [--json]. Exit 0 same or every rule passes, 1 they differ, 3 a rule fails, 5 a rule is not checked, 2 bad input
  same-build  Are two builds of the same source the same binary, where they differ by section and symbol, a likely cause only when the bytes show it, and the compiler each ELF records: kernel-cli same-build A B [--json]. Exit 0 same, 5 same but no compiler record, 1 they differ, 3 the compilers differ too, 2 bad input
  coverage    Line, branch and function coverage of each file and of all from an lcov file, held against limits: kernel-cli coverage LCOV.info [--limits FILE] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  reset-cause The cause of a reset from a register value (STM32F4, STM32L4, nRF52, ESP32) or counted over a saved boot log: kernel-cli reset-cause --chip stm32f4 (--value 0x24000000 | --log BOOT.log) [--fail-on watchdog] [--json]. Exit 0 decoded, 3 a --fail-on cause happened, 5 not checked, 2 bad input
  limits      Size and speed limits in one file that fail a build: kernel-cli limits LIMITS.txt [--elf ELF --map MAP --before ELF] [--measurements FILE] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  link-check  A GNU ld linker script against its map: memories that overlap, sections outside or over their memory, free space: kernel-cli link-check SCRIPT.ld --map MAP [--min-free FLASH=4KiB] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  clocks      A clock tree and a baud divider against the values from the manual that you type: kernel-cli clocks --input 8MHz [--step "/8" ...] [--target 80MHz --max-error 1%] [--baud 115200 --oversampling 16 --frac-bits 0 --max-baud-error 2%] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  fixed-point A fixed-point control law against a float reference over an input file: overflow headroom and rounding: kernel-cli fixed-point INPUT.csv --b "0.5,0.25" --a "-0.5" --word 16 --frac 15 --coef-frac 15 --acc-bits 32 --round nearest --overflow saturate [--max-error X] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  pwm-check   PWM and motor driver settings against the limits of the data sheet that you type: dead time, frequency, minimum pulse, resolution: kernel-cli pwm-check --timer-clock 72MHz --period-counts 3600 --dead-time 200ns [--min-frequency 15kHz ...] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  rollback    The anti-rollback counter record of a product: a kept history of release and counter; a release with a lower counter, or a reused one with a security fix, fails: kernel-cli rollback RECORD.csv [--release 2.0.0 --counter 4 | --image app.bin] [--security-fix yes [--add]] [--json]. Exit 0 all pass, 3 one failed, 2 bad input
  trace       Each requirement linked to code and to a test: missing and dangling links, tests with no requirement, test results: kernel-cli trace REQUIREMENTS.csv --links LINKS.csv [--results FILE] [--tests-list FILE] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  hexview     View a binary, an Intel HEX or an S-record file: address range, gaps, bad checksums, a search for bytes: kernel-cli hexview FILE [--base ADDR] [--find "DE AD"] [--dump ADDR --length N] [--json]. Exit 0 all pass, 1 found, 3 a check failed, 5 not checked, 2 bad input
  complexity  Cyclomatic complexity and size of each C/C++ function against limits you type: kernel-cli complexity FILE-OR-FOLDER ... [--max-complexity 10] [--max-lines 60] [--max-params 5] [--no-decisions NAME] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked (unbalanced braces, #else, a macro that may hide decisions), 2 bad input
  analyse     Run cppcheck or clang-tidy (or read a saved report: cppcheck XML version 2, clang-tidy text) and triage the findings kept in a text file: kernel-cli analyse (--report FILE | --run TOOL PATH...) [--triage FILE] [--last FILE] [--add-new] [--json]. Exit 0 all false alarms with a reason, 3 one open, 5 tool missing or report cut, 1 old triage lines, 2 bad input
  rule-class  Class each finding mandatory, required or advisory from the rule table that you type, and report compliance: kernel-cli rule-class --classes FILE (--report FILE | --run TOOL PATH...) [--json]. Exit 0 all pass, 3 one failed, 5 a rule with no class or a report cut, 2 bad input
  deviations  A record of each deviation (rule, place, reason, safety impact, who, date) held against the findings; a mandatory rule cannot be deviated: kernel-cli deviations --records FILE --classes FILE (--report FILE | --run TOOL PATH...) [--json]. Exit 0 all pass, 3 one failed, 5 not checked, 1 old records, 2 bad input
  secrets     Secrets in a tree: known key shapes, private key blocks and long random-looking values assigned to secret-looking names, with an allow file that needs a reason; a found secret is shown by its first 4 characters only: kernel-cli secrets PATH ... [--allow FILE] [--skip NAME] [--json]. Exit 0 none found, 3 found, 5 a file or link not read, 1 old allow lines, 2 bad input
  field-triage Device reports (CSV or JSON lines: device, version, time, fault code or crash address, text) grouped by fault, counted by devices and versions, with first and last seen and the version it is new in: kernel-cli field-triage REPORTS [--format csv|jsonl] [--fail-above N] [--top N] [--json]. Exit 0 read whole, 3 over the limit, 5 a row not read, 2 bad input
  migrate     A settings struct that changed between two versions: which fields move, are lost, change size or type or need a default, a typed rule for each, and the rules run on a made-up binary image with each value held against what it must be: kernel-cli migrate --old LAYOUT --new LAYOUT --rules RULES [--image OLD.bin --expect VALUES [--out NEW.bin]] [--json]. Exit 0 all pass, 3 a change with no rule or a wrong value, 5 not checked, 1 old rules, 2 bad input
  lib-versions Which library versions a build used, from platformio.ini and .pio/libdeps, dependencies.lock and idf_component.yml, git submodules and CMake FetchContent, held against a list of allowed or required versions that you type; a floating version (a range, a branch, no tag) fails: kernel-cli lib-versions [PROJECT] [--list FILE] [--declared-only] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  run         Run one of the project's own tasks, or list them: kernel-cli run [NAME] [--repo FOLDER]. Only in a folder trusted in the window
  build-twice Build the source twice in new folders and compare: kernel-cli build-twice --build CMD --artifact FILE [--compiler NAMES] [--record FILE]. Only in a trusted folder
  shared      Data used by interrupts and the rest of the program: kernel-cli shared FILE-OR-FOLDER ... [--isr NAMES] [--json]. Exit 0, 3 or 5
  state-machine State machines in C: every state handled, a way out, reachable: kernel-cli state-machine FILE-OR-FOLDER ... [--setter NAMES] [--final NAMES] [--initial NAMES] [--json]
  rtos        FreeRTOS settings and task priorities: kernel-cli rtos FreeRTOSConfig.h [SOURCES ...] [--json]
  config-why  Did the settings asked for reach the build: kernel-cli config-why FINAL FRAGMENT ... [--json]
  variants    The boards and customers of one tree, and how they differ: kernel-cli variants [PROJECT] [--rules FILE] [--json]
  swo         Read SWO (ITM) or RTT output from a file or a probe server: kernel-cli swo (FILE | --tcp HOST:PORT) [--format itm|rtt] [--port N] [--out FILE]
  decode      A logic analyser's CSV decoded as UART, I2C, SPI or classic CAN: kernel-cli decode uart|i2c|spi|can CAPTURE.csv [wire options] [--json]. Exit 0 all pass, 3 a protocol fault, 5 one not checked, 2 bad input
  packets     Read a pcap or pcapng of a networked device: each packet, conversations, DNS names, resets and retransmissions: kernel-cli packets FILE [--only P] [--host A] [--port N] [--packet N] [--fail-on reset,...] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  sniff       Read an exported BLE (btsnoop, HCI, link layer, nRF Sniffer) or USB (usbmon, USBPcap) sniffer file: kernel-cli sniff FILE [--only TEXT] [--list N] [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  mocks       Make host mocks and stubs of a driver header: calls counted, arguments kept, return values set: kernel-cli mocks HEADER.h --out DIR [--only NAMES]. Exit 0 all mocked, 5 one not, 2 bad input
  impact      A changed requirement to the code to work on and the tests to run: kernel-cli impact OLD.csv NEW.csv --links LINKS.csv [--plan FILE.md]. Exit 0 all placed, 3 one has no code or test, 2 bad input
  problems    Problem reports with change control and monthly trends: kernel-cli problems FILE [--add|--close ID|--reopen ID] [--max-open critical=7] [--repo DIR]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  conflicts   Resolve merge conflicts: list each place with both sides, choose, and stage: kernel-cli conflicts [--file PATH --take 1=ours,2=theirs [--stage]] [--repo DIR]. Exit 0 none left, 3 one left, 5 one not read, 2 bad input
  safe-state  Check that each handler for a lost command or watchdog reset sets the outputs you name: kernel-cli safe-state RULES.txt SOURCE.c ... It finds unsafe code and never says PASS: exit 3 one failed, 5 nothing unsafe found (not proven), 2 bad input
  support     Support period and kept technical documentation of each product: kernel-cli support PRODUCTS.csv [--record] [--require FILES]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  definition    Where a name is defined (FILE:LINE:COLUMN), by clangd with compile_commands.json. kernel-cli definition --help
  references    Every use of a name (FILE:LINE:COLUMN); places that spell it and are not uses are said. kernel-cli references --help
  find-function Where the function NAME has its body. kernel-cli find-function --help
  rename-symbol Rename across the project: FILE:LINE:COLUMN NEW [--apply]. kernel-cli rename-symbol --help
  quick-fix     The problems of a file and their fixes: FILE [--apply N]. kernel-cli quick-fix --help
  include-check Do the include paths and macros of the editor match the cross compiler: FILE. kernel-cli include-check --help
  cubemx        A CubeMX project (.ioc) made a CMake project. kernel-cli cubemx --help
  fault-handler Write a fault handler that keeps the registers across a reset. kernel-cli fault-handler --help
  fault-record  Read the line that handler prints: LOG [--elf ELF]. kernel-cli fault-record --help
  heap          Heap high water, leaks and fragmentation from an allocation trace. kernel-cli heap --help
  bench         Time a program over several runs and hold it against a saved run. kernel-cli bench --help
  hot           The functions the time goes into, from sampled program counters. kernel-cli hot --help
  memory-faults Memory faults of a C program in plain words, with the line. kernel-cli memory-faults --help
  ports         The serial ports and the speed the project talks at. kernel-cli ports --help
  serial        Read a serial port with times, save it, send lines. kernel-cli serial --help
  plot          Draw the numbers of a saved serial log. kernel-cli plot --help
  registers     The core registers of a stopped program, a core file or a GDB server. kernel-cli registers --help
  read-memory   Raw bytes of memory at an address or a variable. kernel-cli read-memory --help
  peripheral    Peripheral registers by name from an SVD file, with values from a dump or a GDB server. kernel-cli peripheral --help
  crash-blobs   Core dumps and fault records from the field, grouped by function. kernel-cli crash-blobs --help
  math-cost     Software float, double and divide calls and FPU instructions of each function of an ARM ELF. kernel-cli math-cost --help
  diff-review   The findings of GCC on the lines changed since REF, classed by your rules: kernel-cli diff-review --repo F --since REF --classes FILE
  standard      Hold C++ or Rust against your coding standard: kernel-cli standard --lang cpp|rust --repo F --classes FILE
  host-tests    Build and run the CMake host tests of a trusted project: kernel-cli host-tests --repo F
  agent-changes Every change an agent session made: kernel-cli agent-changes --repo F --session LOG.jsonl
  agent-proof   Which edited files a test ran for afterwards: kernel-cli agent-proof --repo F --session LOG.jsonl
  sbom          Bill of materials from the linker map: kernel-cli sbom --map M --repo F --out SBOM.json. With --nvd FOLDER --cpes CPES.csv --online also the CVEs of each library
  pins          Every pin in the code against the KiCad board: kernel-cli pins --repo F
  part-check    Parts against what the design needs, their pins and the build: kernel-cli part-check PARTS.csv --needs NEEDS.csv --part NAME
  errata        Which silicon errata apply to your revision and which are handled: kernel-cli errata ERRATA.csv --chip NAME --revision REV
  microros      micro-ROS colcon.meta against what the firmware makes: kernel-cli microros colcon.meta --transport udp (--code FOLDER | --need nodes=1,...) --message BYTES
  sdk-diff      What a vendor SDK upgrade changed and what your project uses of it: kernel-cli sdk-diff OLD NEW --repo FOLDER
  soup          Third-party code with its known faults: kernel-cli soup --repo FOLDER --list SOUP.csv --faults FAULTS.csv
  release-notes Release notes with the tested board and bootloader matrix: kernel-cli release-notes --releases R.csv --version V --tested T.csv
  hsi           Write the hardware-software interface specification: kernel-cli hsi --signals S.csv --out HSI.md
  design-doc    Write architecture and detailed design by safety class: kernel-cli design-doc ITEMS.csv --out DESIGN.md
  driver        Write a C driver from a register table of a datasheet: kernel-cli driver REGS.csv --name NAME --bus i2c --out FOLDER
  status-report A status report for a manager (Markdown or Excel): kernel-cli status-report --repo FOLDER --since DATE --out FILE
  jira          Pick a task from the CSV that Jira exports: kernel-cli jira EXPORT.csv [--issue KEY] [--out TASK.md]
  boards        Pick the board or environment to build for (PlatformIO, CMake presets, Arduino profiles): kernel-cli boards [--repo FOLDER] [--pick NAME [--build]]
  reset-halt    Reset a Cortex-M through the GDB server of its probe and halt it at the first line, or at a function: kernel-cli reset-halt ELF --server HOST:PORT [--to main]. Exit 0 there, 3 elsewhere, 5 not checked, 2 bad input
  semihost      Read what a Cortex-M prints through semihosting, through the GDB server of its probe: kernel-cli semihost --server HOST:PORT [--seconds N] [--reset]. Exit 0 read, 3 the program ended with an error, 5 something was not read, 2 bad input
  flash-image   Write an image that is already built into a chip through the GDB server of the probe you name, and read it back: kernel-cli flash-image IMAGE --server HOST:PORT [--base ADDRESS] [--yes]. Without --yes it shows the plan. Exit 0 written and the same, 3 not, 5 nothing written, 2 bad input
  rtos-threads  List the tasks of an RTOS on a halted chip, each with its name and place, through the GDB server of its probe: kernel-cli rtos-threads ELF --server HOST:PORT [--json]
  rtt           Read SEGGER RTT out of the chip's memory through the GDB server of any probe: kernel-cli rtt --server HOST:PORT --elf ELF [--seconds N] [--reset]. Exit 0 read, 5 something was not read, 2 bad input
  chip-debug    Debug the program on a Cortex-M through the GDB server of its probe: step by line, breakpoints, watchpoints, calls, variables, live values, several cores, scripts: kernel-cli chip-debug ELF --server HOST:PORT [--do "break main; run" | --script FILE]. Exit 0 done, 3 an expect failed or another build is on the chip, 5 a command could not be done, 2 bad input
  probes        List the debug probes that are plugged in (J-Link, ST-LINK, CMSIS-DAP) and start the GDB server of one: kernel-cli probes [--pick SERIAL] [--target NAME] [--with openocd|pyocd|jlink] [--port N] [--start]. Exit 0 listed or ended well, 3 the server failed, 5 none, or more than one and none chosen, 2 bad input
  build         Build a CMake, Zephyr (west) or ESP-IDF project for the board you name, and name the program that came out: kernel-cli build [--repo FOLDER] [--board NAME] [--toolchain FILE] [--yes]. Only in a trusted folder. Exit 0 built, 3 failed, 5 not built or no program came out, 2 bad input
  upload        Build the project, flash the board with its own tool and read its serial port, in one go: kernel-cli upload [--port PORT] [--expect TEXT] --yes. Exit 0 uploaded and read, 3 failed, 5 not checked, 2 bad input
  irq-latency   Interrupt latency and jitter from a capture of the event and a pin of the handler: kernel-cli irq-latency CAPTURE.csv --event COL:rise --response COL:rise [--max 5us] [--max-jitter 1us] [--sample 10ns]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  soak          Run a program again and again until a rare fault comes, keep what it printed, and try its seed again: kernel-cli soak [--runs N] [--seed-env NAME] [--keep FOLDER] [--max-rate 1%] -- PROGRAM. Only in a trusted folder. Exit 0 rare enough, 3 it failed, 5 more runs are needed, 2 bad input
  task-flow     The flow between FreeRTOS tasks and interrupts in C: who gives and takes each queue, semaphore and mutex, waits that never end, blocking in an interrupt, mutexes in opposite order: kernel-cli task-flow FILE-OR-FOLDER ... [--isr NAMES]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  remote        Work on a project on another computer over your own ssh: copy it here, send changes back, build there, fetch the result: kernel-cli remote open HOST:FOLDER HERE, remote status|update|push HERE, remote run HERE -- COMMAND, remote get HERE FILE. Exit 0 done, 3 changed on both sides, 5 something left out, 2 bad input or no connection
  container-build Build inside a container whose image is pinned by its digest: kernel-cli container-build --image NAME@sha256:DIGEST [--artifact FILE] [--record FILE] [--pull] [--network] --yes -- COMMAND. Only in a trusted folder. Exit 0 built, 3 failed, 5 nothing was run, 2 bad input
  toolbox       Install and update the platforms, toolchains and libraries of a project from toolbox.txt, each held against its SHA-256: kernel-cli toolbox [search WORD|add NAME|install|update|remove NAME|env] [--yes]. Exit 0 all is here, 3 a sum is wrong or a library was changed, 5 something is missing or newer, 2 bad input
  init-code     Write the code that sets the clocks and pins of an STM32F4 from a CubeMX project or a list, again and again, and keep what you wrote between the USER CODE marks: kernel-cli init-code BOARD.txt|PROJECT.ioc --out FOLDER. Exit 0 written, 3 changed elsewhere by hand or over a limit, 2 bad input
  pin-config    Set the pins and clocks of a microcontroller in its STM32CubeMX project, in place, and refuse what does not fit: kernel-cli pin-config PROJECT.ioc [--set PA5=output] [--label PA5=LED] [--clock pllp=4] [--print]. Exit 0 listed or saved, 3 refused, 2 bad input
  esp-panic     The last panic of an ESP32 in a saved serial log, each address named from the ELF of the build that crashed: kernel-cli esp-panic LOG [--elf ELF] [--json]. Exit 0 all named and the build proven, 3 another build, 5 not all known, 2 no panic
  sleep-check   Sleep and wake setup of ESP-IDF, STM32 HAL and AVR code: kernel-cli sleep-check FILE-OR-FOLDER ... [--json]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  irq-review    Interrupt priorities against FreeRTOS and the priority bits, the stack exceptions push, and privilege: kernel-cli irq-review FILE-OR-FOLDER ... [--max-syscall N] [--prio-bits N] [--fpu yes|no]. Exit 0 all pass, 3 one failed, 5 one not checked, 2 bad input
  overview      One page on a code base that is new to you: README, languages, where it starts, interrupt handlers, tasks, files that change most, notes: kernel-cli overview [--repo FOLDER] [--json]
  unit-tests  Build the host tests of firmware logic with the C compiler alone and run them: kernel-cli unit-tests FOLDER --with SOURCE.c ... [--include DIR ...] [--repo FOLDER]
  emulate     Run firmware in an emulator and hold what it prints: kernel-cli emulate IMAGE --on native|QEMU-MACHINE --expect TEXT ... [--reject TEXT] [--seconds 30] [--repo FOLDER]
  take-back   List the changes since the last commit, and put one of them, a file or all back: kernel-cli take-back [--file PATH [--change N] | --all] [--yes PLAN] [--repo FOLDER]
  agent-copy  A second agent in its own copy of the project, and its work back: kernel-cli agent-copy [new | bring NAME | remove NAME] [--repo FOLDER]
  sign-image  Sign a release image for MCUboot with your own Ed25519 key: kernel-cli sign-image IMAGE.bin --key KEY.pem --version 1.2.3 --header-size 0x200 [--pad-header] [--slot-size BYTES] --out SIGNED.bin
  signed-check Hold a signed MCUboot image against the public key: kernel-cli signed-check SIGNED.bin --public PUB.pem
  risks       The risk assessment before a release, held to your own matrix and to the tests of its measures: kernel-cli risks RISKS.csv --matrix MATRIX.csv --assets ASSETS.csv --release VERSION [--tests REPORT.xml] [--out RISKS.md]
  secure-image Signature, encryption and debug lock of a final image of MCUboot or ESP-IDF: kernel-cli secure-image SIGNED.bin --public PUB.pem [--plain APP.bin | --not-encrypted] [--option-bytes DUMP.bin --option-base ADDRESS --lock RULE ...]
  in-service  Telemetry of devices in the field against their specification, and which are silent: kernel-cli in-service SPEC.csv TELEMETRY.csv ... --devices DEVICES.csv --now TIME --silent-after 24h, or for as long as it runs, with an alert for each new fault: kernel-cli in-service watch SPEC.csv --inbox FOLDER --devices DEVICES.csv --silent-after 24h --alerts ALERTS.csv [--listen ADDRESS:PORT] [--on-alert PROGRAM]
  safe-run    Outputs go to their safe state in time on a lost command or a watchdog reset, held against a trace: kernel-cli safe-run RULES.txt SOURCE.c ... --elf ELF --trace TRACE.csv --times TIMES.csv [--release EVENT]
  spec-test   Record what hardware prints on its serial port and hold it against its specification: kernel-cli spec-test SPEC.csv --unit SERIAL --port PORT --baud N --log NEW.log [--seconds 10] [--out REPORT.md], or --from LOG
  can-signals The signals of a saved CAN log by the names and units of a DBC file, held against limits: kernel-cli can-signals LOG --dbc FILE.dbc [--limits LIMITS.csv] [--signal NAME ...] [--bus NAME] [--out VALUES.csv] [--json]
  crash       The crash dump of a Cortex-M board that is not on the desk, from the dump to the page: kernel-cli crash DUMP --elf FW.elf [--ram FILE@ADDRESS ...] [--flash FILE@ADDRESS ...] [--show VAR ...] [--tasks] [--to PAGE.html] [--json]. The arguments and locals of the call stack are listed, and --show adds a variable of your choice. The tasks of Zephyr and FreeRTOS are listed with their stacks and calls, and --tasks demands that all of them are found. DUMP can also be a dump of CrashCatcher, or the registers of a debugger with the RAM as a file in --ram. --flash compares the program memory of the chip with the ELF, which proves the build without a build ID. Exit 0 the fault, its place and the whole call stack are known and the build is proven, 3 another build, 5 not all is known, 2 bad input
  mcp         The same commands as tools for a coding agent, over standard input and output

To apply a plan you have seen: kernel-cli put-back --checkpoint SESSION/N --yes PLAN
```

Back to [Kernel: how to](kernel.md) and [getting started](start-kernel.md).
