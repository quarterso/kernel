# Kernel: how to

Kernel is the app for code and firmware, above all for boards. It is one of six apps: Statics, Voltage, Pilot, Entropy, Kernel and Wave. Keys are the Kernel set on Windows and Linux. [Yours may differ](settings.md).

New here? [Getting started](start-kernel.md). Many more jobs are on the command line: [every command](commands-kernel.md). An answer looks wrong? [Report it](report.md).

## The job: build, flash, read the serial line, commit
Kernel's one job: open a board's firmware repository, build it, flash the board, read its serial output to see that the change works, and commit. It can be used for other code too.

1. **Open the folder** of the firmware (`Ctrl+O`). Kernel lists the project's own tasks under **Run**. For boards that includes PlatformIO, ESP-IDF, Zephyr (`west`), Arduino and Rust with `cargo embed`.
2. **Build**: **Ctrl+Shift+B**. Errors are listed under **Build** and **Problems**, and a click goes to the line.
3. **Upload and watch**: the blue button on the project's overview, or **Run, Upload and Watch**. Kernel runs your project's own flash tool (`pio run --target upload`, `idf.py flash`, `west flash`, `arduino-cli compile --upload`, `cargo embed --release` or the Pico SDK's `picotool load`). The serial window lets go of the port first, then opens it again at the same speed, with a line that says `new firmware, 14:03, commit abc1234`. The card under the button says what happened: **Uploaded** only when the tool said in its own words that the board took it (such as avrdude's "bytes of flash verified" or esptool's "Hash of data verified"). **Upload not checked**, in amber, when the tool ended without an error but said nothing of the kind: read the serial line before you trust it. Else **No board found**, **The port is busy**, **The build failed** (nothing was sent), or the tool's own words. **What it printed** shows all of it. If a tool is missing, Kernel offers to get it.
4. **Read the serial line**: the window opens by itself after an upload, or use **View, Serial monitor…** and pick the port. Lines that the board prints show as text, and numbers in them become curves: `temp=23.5 hum=40`, rows with commas, or a line of JSON. Look for the line that only the new firmware prints. **Save log…** and **Copy log** keep the lines, **Save as CSV** the numbers.
   When the project has been built, the serial window knows the build: a code address in a line, such as `pc 0x08000050`, gets its function and line from the project's ELF (`read_sensor, main.c:26`). The line above the log names the ELF. It says **not proven** when the ELF is older than the last upload Kernel started, or when Kernel did not see the upload: then the board may run another build. A second line says whether the board runs that ELF, from what the board itself printed: a line with its build ID (`Build ID: b23555ba...`, at least 8 digits; the last one printed counts) or ESP-IDF's "ELF file SHA256". **PASS** means the digits match, **FAIL** says the digit where they part, **Not checked** says nothing was printed (print the build ID at boot; the linker's `--build-id` gives it) or the ELF has no ID. When the board prints a hard fault, **Analyze this fault** opens the crash page with the fault and the ELF filled in. An ESP32's crash, as ESP-IDF prints it ("Guru Meditation Error" with its register dump and backtrace, or "abort() was called"), counts too: the crash page names each address of the backtrace with its function, file and line from the project's ELF, as `idf.py monitor` does, and says the build matches when the "ELF file SHA256" the chip printed is the start of the ELF's own. RISC-V chips print no backtrace: only the pc and the return address are named. A Zephyr core dump on the log (the `#CD:` lines of `CONFIG_DEBUG_COREDUMP_BACKEND_LOGGING`) counts as a fault too: its registers and stack fill the page. The dump itself has no fault status registers. The kind of fault comes from the lines that Zephyr prints before it ("***** BUS FAULT *****" and what follows), and only when their pc is the pc of the dump. Else the page says what it cannot tell, and Zephyr core dumps are listed as not proven until a real board's dump has passed.
   **Where the flash and RAM went**, under the button, reads the last build after each upload and each task that ends, and when its ELF, its map, the release gate or a budget changes on disk: how full each memory of the chip is (from the linker's map), the largest functions and variables, bytes per source file, the stack of each function (with `-fstack-usage`), and what grew since the build before. **Not counted** says what needs a file that is not there, such as the map, instead of showing zero. text, data and bss are the numbers of `arm-none-eabi-size`.

   **A size budget** makes it a check. Write a file `size-budget.txt` in the project, one limit on each line (Git shows who changed it):

   ```
   FLASH used <= 480 KiB
   RAM used <= 90 %
   RAM free >= 8 KiB
   .bss <= 20 KiB
   grow FLASH <= 2 KiB
   ```

   The Size page then has a **Budget** part with a row for each line: PASS, FAIL (over by how much) or Not checked, the worst margin first. Not checked means the build cannot say: a section that is not in the ELF, a memory the map does not name, no map file where the size of a memory is needed (`free` and `%`), or no earlier build for `grow`. Without a map that names the memories, `used` counts from the first section on, and it is Not checked when the gaps between the sections decide. A gap of 128 MiB or more is taken as the room between two memories, and is not counted. Two memories that are closer, as on an ESP32, an STM32H7 or an MSP430, can be Not checked without such a map. In the window Kernel takes the map beside the ELF, `blink.map` or `blink.elf.map`. `grow` adds up the sections, without the gaps between them. Kernel never guesses the size of a memory. A number needs its unit: B, KiB and MiB are 1024-based, kB and MB are 1000-based, and % is a part of the memory's size. A number without a unit is refused. For CI: `kernel-cli size build/firmware.elf --map build/firmware.map --budget size-budget.txt --before last/firmware.elf`. It ends with 0 when every line passes, 3 when one fails, 5 when one was not checked, and 2 when the input is wrong. It does not build the firmware, change the linker script or send anything.
   **How full the chip is** is on the Size page, one bar for each memory the map names (FLASH, RAM), and under it what each memory and each file grew since the build before. The same words as text: `kernel-cli memory build/firmware.elf --map build/firmware.map --before old/firmware.elf --before-map old/firmware.map`. Without a map it says it cannot tell how full the chip is, and shows the totals only.

   **A release gate** checks the image that is about to ship. Write a file `release-gate.txt` in the project, one rule on each line:

   ```
   build-id present
   sha256 == f584a01165f007051595bf7f1f4645d040ebb9eb9eb7ec56f460cd1960cb9e7e
   symbol Fault_Handler present
   symbol *test_key* absent
   section .debug_* absent
   string "DEBUG BUILD" absent
   commit checked-out
   ```

   The Size page then has a **Release gate** part: PASS, FAIL with what was found (the names, the sections, the texts), or Not checked, what failed first. `symbol` and `section` take `*` and `?`. `string` looks only in what the chip is loaded with, not in the names or the debug information. A stripped ELF has no names, so a name is Not checked there: it is never shown as gone. The same goes for a file with no section table, a damaged build ID note, and a loaded section that is cut off. The gate also compares the commit that the build names, such as the output of `git describe --always --dirty --long` in a text of the firmware, with the one that is checked out. A different commit, or a build with uncommitted changes, is Not checked, with both commits. So is a project that has uncommitted changes now, also inside a submodule. When the build names no commit, the page says that it is not known. A shallow clone, as many CI jobs make it, does not have the older commits: fetch all of them there. ESP-IDF keeps 31 characters of a version: with a long tag, whether the build had uncommitted changes is then not known. With the line `commit checked-out` all of these are Not checked. To pin an image, `kernel-cli gate build/firmware.elf --record` prints its `build-id ==` and `sha256 ==` lines to paste into the gate. For CI: `kernel-cli gate build/firmware.elf --gate release-gate.txt`, which ends with 0 when every rule passes, 3 when one fails, 5 when one was not checked, and 2 when the input is wrong. It does not build, sign, strip or send anything, and it does not check a signature or the readout protection of the chip.
5. **Commit**: open **Git** at the left, tick the files, write a line and press Enter. A tick saves the open files first. When you type more after the tick, Commit names the file and asks once. **Changes** shows what changed before you commit.

If the board crashes with a hard fault, click **Analyze a hard fault…**: see below. To go on to a pull request, use the list under **Git**.

## What Not checked means
Not checked means Kernel could not decide. It is never a pass. Anything blank, missing or unreadable is Not checked, and the report names it. Kernel says so in three places:
- **The hard fault report.** The first line says if the build is not proven, with the reason. Without a build ID, nothing proves that the ELF is the program that ran. A value Kernel cannot read both ways is shown both ways and used neither.
- **Review two versions and Changes.** The report begins with what was not read or not compared. The line under the title counts the items not checked. A file that cannot be compared is listed, not skipped.
- **The tests.** A tool that Kernel does not know is not counted as passed. It stands below the list as a button that runs it in the terminal.

The review never says that a machine is acceptable. That is for you to decide.


## The overview
The first page of a project: its README, its tasks, what was worked on lately, notes left in the code (`TODO:`, `FIXME:`), the last commits, and a square for each day of the last half year. Every line is a way to that place.

## Find anything
**Ctrl+P** and a part of a file's name. `>` begins a command, `@` a function in this file, `:` a line number. **Ctrl+Shift+F** searches in all files.

## Build, run and test
Kernel reads a project's own files and lists its tasks under **Run**: Make, CMake, Meson, Bazel, Cargo, npm, pnpm, yarn, Bun, Deno, Go, Gradle, Maven, .NET, Swift, Zig, Python, Django, Rails, Laravel, Flutter, Docker, Terraform, VS Code and JetBrains tasks, and about 30 more. **Ctrl+Shift+B** builds. A task that depends on others runs those first and stops at the first that fails.

When you change the code after a build, a memory check or a test run, its result turns grey and names the files that changed. You can still read it. Run it again for an answer about the code of now. Files that Git ignores, or that `files.exclude` hides, are not looked at. Code that is only left out of the search (`search.exclude`) is.

**Check memory** builds with `make`, runs the program as it is, and then runs a second build of it that has the compiler's checks in it. When an object file or a library in the project was not made again by that second build, there is no green sign, and the file is named with the steps that could not be repeated. Your own code is still checked.

- A folder outside the project: the second build is made in a copy, and what a link in your project leads to is copied too, up to 500 MB and 50,000 files. When it is more, there is no second build. The same when a compiler, `cp`, `mv`, `rm`, `ln`, `ar` or `install` in it works in a folder outside that you can write to, as with `OUT=/opt/me/build`. It could go over your own files there. Kernel says why, and shows no green sign. A plain `cp` out of such a folder into the copy is fine, when what it copies has no link in it. A library or object file that comes in that way has no checks in it, so it is named, and there is no green sign.
- A library that a script made: make it with a `make` target, and it is checked too.
- A library that came ready made: Kernel cannot check it this way. The rest of the answer holds.
- A shared library that the program finds by `./lib`: on Linux, use `$ORIGIN/lib` in the rpath, and the check takes the one that it made itself.
- A file from another build, such as the tests or a release: run `make clean`, and check again.

It checks the newest program in the folder of the build or one folder below it. When there is none, it looks in `build`, `bin` and `out` and two folders below them, but not when firmware for a chip is in any of these folders. A program of the tests is taken only when there is no other. The answer names the program.

### A CMake project with presets
STM32CubeMX and others write a file `CMakePresets.json`. Kernel then has one Build task for each preset. With more than one preset, **Build** asks once which one, and keeps the answer. The overview shows the chosen preset, and **Change preset** changes it.

- The editor finds the headers with the `compile_commands.json` of the chosen preset. It is there after the first build when the preset or the project sets `CMAKE_EXPORT_COMPILE_COMMANDS` to ON. Until then `include-check`, `references` and the other questions about code say that it is missing. They do not use the one of a different build.
- After a build the overview shows the size, the budgets and the release gate of the ELF in the folder of the chosen preset. When there are two programs for an ARM or RISC-V chip in it, Kernel asks which one counts.
- The release gate is Not checked when a source, a header or a CMake file is newer than the ELF, or when the ELF is of a different preset or build folder. It is also Not checked when the `compile_commands.json` of the build lists a source that no longer exists, or when CMake was run after the build and the debug information of the ELF names such a source. Build again, and the lines are checked. `size`, `stack` and the size lines of `limits` ask the same.
- `stack` reads the call graph of one preset. When more than one is built, name its build folder, such as `--ci build/Debug`. The ELF must be in that folder.
- `stack` is Not checked when a `.ci` file is left from an earlier build, such as after `-fcallgraph-info=su` was removed from the flags. Its object file was then compiled later, or its source is newer. Projects without presets are checked too. There a newer source counts when a different source is not newer than its own `.ci` file, or when there is an ELF in the folder of the `.ci` files. An ELF in the folder of the budget or in the current folder counts too, when the `.ci` files are below that folder. Build again after you change a source, switch the branch, or check out sources beside an old build. When the folder has two builds, such as `Debug` and `Release`, name the one that you built last with `--ci Debug`.
- A copy of an ELF counts as the build that has the same bytes. When no build has them, an ELF in the project is compared by the times only, and the answer says that the preset is not known. An ELF outside the project is then not compared, so it can be an older build. The answer says so.
- A preset with a condition, with a macro other than `${sourceDir}`, `${sourceParentDir}` and `${presetName}` in its build folder, or with a base in an included file has no task. Kernel names it with the reason. Build it in the terminal.
- **Upload and watch** works for an Arm chip without a flash tool in the project: Kernel builds, and writes the program into the chip over the one debug probe that is plugged in, with OpenOCD, or with the server of SEGGER for a J-Link. It is **Uploaded** only when it was read back the same. The chip is read from the project's files (the `.ioc`, the linker script, the Makefile). When they do not say it, type its name on the overview. The same goes for a Makefile project; a Makefile with a target `flash`, `upload`, `program` or `burn` uses that one. No real probe was tried yet.

This was not tried on a project from STM32CubeMX itself, only on files written by hand in the same form.

### Pins and clocks of an STM32CubeMX project
When the project has an `.ioc` file, the overview has **Pins and clocks**. It lists the pins of the chip and what each does. Press a pin to give it a different function, a name, a pull or a start level. Set the clock choices and read the frequencies that follow. **Save** writes into the `.ioc` file and keeps every line that you did not change.

- A function that another pin has is refused, and **Move it here** takes it over. The pin keeps its name when the function brings none, and Kernel says when a name, a pull, a speed or a start level is gone. A pin that a bus uses has to be set to Not used first. The pins of the debugger and of the crystal stay as they are.
- Kernel has no list of chips of its own. It reads the pin file of the chip, such as `STM32F401R(D-E)Tx.xml` from the folder `db/mcu` of STM32CubeMX: **Choose the pin file** copies it into the project. Without it, only pins and functions that an `.ioc` for this chip names are offered.
- Kernel sets plain pins, UART, I2C, SPI and CAN. Timers and converters, and the settings of a peripheral, stay in STM32CubeMX.
- Clocks are set for the STM32F401, F405, F407, F415 and F417. For a different chip the frequencies in the file are shown. The numbers of the PLL can be changed only while the system clock runs from it. To change them for USB, choose the PLL first, and after that the other source again. The frequency of the crystal can be changed only while the system clock runs from it, also through the PLL. The limits of the PLL are those of the datasheets: 192 to 432 MHz inside for the F401, 100 to 432 MHz for the others, and at least 24 MHz out. The reference manual of the F401 also asks for a PLLN of 192 or more; Kernel does not hold to that, because the PLL can run at a right speed with less. Look it up in RM0368 if you set less than 192.
- The C code does not change with the `.ioc` file. Generate it in STM32CubeMX after you save, or use `kernel-cli init-code`.

This was not tried with STM32CubeMX itself, only on files written by hand in the same form.

## The tests as a list
The flask at the left opens the tests of the project. **Run all** runs them, and each stands there as soon as it is through, with the failed ones first. Vitest and Jest tell of theirs when all are through. Press one for what it said, and press twice to go to the line. **Run the failed ones** repeats only those. With make it is all of them, and with PlatformIO the folders that they are in.

By keys: up and down pick, left and right close and open a group, Enter goes to the line, and Space runs the picked one.

Kernel lists what cargo, pytest, unittest, Go, CTest, Vitest, Jest, PlatformIO, GoogleTest, Unity and TAP write. For make, the target has to be called `test` or `check`. CMake builds first, then CTest runs. When make has nothing to do for the target, no test ran, and the list says so: add `.PHONY: test` to the Makefile. When something does not build, or a program crashes, that stands above the list, also when all that ran before it was good. Tests of a tool that Kernel does not know, such as mocha, stand below the list as a button, and run in the terminal.

## Compare two test runs
`kernel-cli compare before.xml after.xml` compares two JUnit XML reports, test by test. The answer names each test that broke, that is new, that was removed or that still fails.

| Exit code | What it means |
|---|---|
| 0 | No test broke. A test that failed before may still fail, and is named. |
| 3 | A test fails that did not fail before, or a new test fails. |
| 5 | Not checked: a test is skipped now, is not in the new run or is in a different suite, or the report leaves open which test failed. A report without tests, or a new report with a failure that belongs to no test, is Not checked too. |
| 2 | A file cannot be read. |

**Suites.** A test is paired by its name. When one name is in several suites of the same run, such as one test on two boards, each suite is compared by itself, and a board that is missing now is Not checked. Digits in the name of a suite do not count: `uart 9:40` and `uart 10:15` are the same suite, and so are `/ci/run1/uart` and `/ci/run2/uart`. When the digits tell two suites of one run apart, they do count: with `uart1` and `uart2` in one run, or `nucleo_f401 10:15` and `nucleo_f411 10:15`, only the time, a date or a number of 6 digits or more is left out. When the name of a suite is a path, the folder that all suites of the run stand in does not count. When each run has only one path, nothing shows which folder that is, so there only the digits do not count: `test/test_uart/test_main.c` and `test/test_spi/test_main.c` are different suites. A name is a path when it begins as one, such as `/ci/uart`, or has a slash, no space, no colon before the slash, and ends as a file, such as `test/uart.c`. `UART TX/RX` and the board `nrf5340dk/nrf5340/cpuapp` are no paths. When two suites have the same name and hold the same test, the `hostname` or the `package` of the suite tells them apart, as long as the two runs have one such name in common. When suites whose names have a different number or folder are taken as one, the answer gives both names, for the first three such suites, also with `--json`, under `notes`. When the suites have different names, such as `test_uart` and `test_spi`, the test was moved or it is a different test. It is Not checked, or FAIL when it passed before and fails now.

**Repeated names.** When one name is in the same suite more than once, the report does not tell these tests apart, so Kernel counts them. One more failure than before is a FAIL. When all of them have the same results in the same order as before, nothing changed. When one of two failed before and one of two fails now in a different order, it can be a different one, so the answer is Not checked. Give each test a name of its own.

**Damaged reports.** What a test printed is never read as a test. When a quote or a `<` anywhere else hides the tests after it, the file is refused with the line number and exit code 2. A file that is cut short is refused too. The message has a line number only when the cut falls in a quoted value, a comment or a CDATA text.

## The debugger
For C, C++ and Rust. Press left of a line number, or **F9**, to set a breakpoint. **F5** builds the project, starts its program, and stops there. It builds with make, cargo, or in a folder that CMake made. Linux needs gdb 14 or newer, or lldb-dap. A C project on Windows runs in the Linux inside Windows. On a Mac it needs Apple's command line tools. macOS may ask for your password when a program starts under the debugger. Its window can be behind Kernel, and Kernel says so.

While the program stands still:
- **F10** steps over a call, **F11** into it, **Shift+F11** out of it. **F5** goes on, **Shift+F5** ends it.
- The values of a line stand beside it, and the pointer on a name shows what it holds. Press twice on a value in the list to change it.
- **Picture of memory** draws the variables as boxes, with an arrow for each pointer, and says which pointer leads nowhere.
- **Registers** shows the general registers of the processor: name, value in hex, and what the value says beyond that. The program counter, the stack pointer and the flags are named. A value that changed since the last stop has a * in front: in the innermost call it is held against the innermost call of the stop before, also after a step into or out of a function. They are of the call whose machine code is shown, so the program counter is the instruction that Machine code marks. For a call further out, only the program counter, the stack pointer and the registers that each call must keep are as they were when it made its call. They are read only while the tab is open. Then they are read at each stop, also when F10 is held down. Where they were not read at the stop before, nothing is marked, and the tab says so.
- **Raw memory** shows the bytes at an address or an expression, such as `&buf`, `$sp` or `0x7ffd1000`: 16 to a row, or 8 or 4 where the panel is narrow, as hex and as characters, at most 4096. Type it and press Enter. Names are read in the call that the editor and Calls show, your own call after a stop; press another call in Calls to read in it. When the tab Registers shows another call, the tab says so, since $sp differs there. They are read again at each stop, and a byte that changed since the stop just before is in color. Where they were not read at the stop before, nothing is in color, and the tab says so. `??` cannot be read. An expression that would change the program, such as `i = 3` or a call in any spelling, is not asked, and gdb is told not to call into the program while it reads.
- **Machine code** shows the instructions around the place where the program stands: address, bytes, instruction and function, under each line of source. With it in front, **F10** and **F11** go one instruction. The commands **Debug: step over one instruction** and **Debug: step into one instruction** do the same from anywhere. **Ctrl+Shift+C** copies what the debugger shows, as text, also while a review of changes stands above it. Registers, Raw memory and Machine code are tried with gdb on Linux. lldb is not tried yet.

A breakpoint can wait for a condition, such as `i == 3`, or write a line and go on. Breakpoints and watched values are kept for each project.

### A program for a chip
When the build leaves a program for a chip and none for this computer, **F5** debugs the chip. With both, pick one in the list. Kernel reads the program and never starts it here. So far this is for Arm Cortex-M, in C, C++ and Rust with debug information. It was tried on a chip that the tests make, and not on a real board yet.

- Kernel reaches the chip through the GDB server of your probe: OpenOCD, pyOCD, or the one of SEGGER for a J-Link. **F5** asks for its address, such as `127.0.0.1:3333`, and keeps it for the project. Or give the name of the chip and press **Start the server of the probe**: Kernel starts OpenOCD, or the server of SEGGER for a J-Link, when exactly one probe is plugged in. `kernel-cli probes` lists them.
- The debugger does not write the program into the chip: **Upload and watch** does. Kernel compares the chip with the program: when the code is different it says so and does not debug. When it could not compare all of it, a line in the panel says so until you stop.
- To connect stops the chip where it is. **F5** lets it run to a breakpoint. The steps, **Pause**, Calls, the values, watched values and **Registers** are the same as above. For a function that an interrupt cut short, all registers are as they were. The arrow in a circle resets the chip and stops it at its first instruction. `count = 3` in the field for watched values sets a variable.
- A breakpoint that the chip did not take, or a line without code, has a hollow dot and the reason below it. A condition, such as `count >= 3 && mode == ON`, is worked out by Kernel: the chip stands for a moment each time that it comes there, so a line that runs very often gets slow. `||` and sums are not understood, and such a breakpoint is not set. A condition that cannot be worked out at the line stops the chip there and says why. A line to write goes to **What it writes**. When the server says that it set one itself and Kernel does not see it in the chip, the dot is hollow too, with the words **not sure**.
- The pause sign beside a watched value lets the chip stop when that value changes, and says what it was and is. The chip has room for a few of them, often four, and only for variables of 1, 2 or 4 bytes that stay in one place. When it cannot watch one, Kernel says why and the sign goes out.
- When the program has a fault, the chip stops as the fault begins, also in a step. **Calls** shows the line it came from, also in a task of an RTOS, and **Explain this fault** opens the page of a hard fault with its registers and stack. The conditions, the pause sign, the tasks and this were written without a build machine: they were never built, and no real chip was tried.
- **Tasks** lists the tasks of FreeRTOS or Zephyr with their state, their stack and the functions they stand in.
- A value that cannot be read has the reason in its place. While the chip runs, no values are shown.
- **Shift+F5** takes the breakpoints out and tells the server to let the chip run on. If the server does not do it, Kernel says that the chip stands still. When Kernel was closed before the server answered, it says so at its next start.

Picture of memory, Raw memory and Machine code are not there for a chip yet.

## Errors while you type
They come from each language's own server, such as clangd or rust-analyzer. If it is missing, **Problems** says so with a **Get it** button. Tried for real so far: C, Python, Rust and TypeScript. The others are known, not tried. The line it runs is shown first, and it runs in your terminal.

## Format, rename, fix
- **Shift+Alt+F** formats the file with the program of its language: rustfmt, ruff, prettier, gofmt, clang-format and others. One that your project brings along comes first. In Settings you can have it done whenever you save with Ctrl+S or Save All.
- **F2** renames what is under the cursor, in every file that uses it.
- **Ctrl+.** shows the fixes and other changes that the language server offers for this place.

## Analyze a Cortex-M hard fault
For a hard fault of a Cortex-M: M0, M0+, M3, M4, M7, M23, M33 and the newer ones. Click **Analyze a hard fault…** on the start page or in the File menu.

1. **Paste the fault registers and the stack dump** from a log or a debugger, or type them from a photo: CFSR, HFSR, MMFAR, BFAR, the stacked r0 to r3, r12, lr, pc and xPSR, and EXC_RETURN and a stack dump if you have them. If a line is longer than the box, use the bar below it, or hold Shift and turn the wheel. The output of GDB and J-Link, the fault messages of Zephyr, the nRF5 SDK, Mbed, RT-Thread, CmBacktrace and others, the dumps of NuttX and plain lists such as `pc = 0x08000050` are recognized.
2. **Select the ELF** of the build that crashed: the `.elf`, `.axf` or `.out`, not the `.hex`. Source lines need a build with `-g`. The program on the chip stays the same size.
3. **Read the analysis.** It updates while you type, and when the ELF or the RAM file changes on disk. When one of them changes while the save dialog is open, the report is not written, and Kernel names the file. The first line says if the build is not proven, and why is right below it: with the wrong ELF, every function name is wrong. Then come the fault status bits in plain words, whether the fault address is valid, the function and line of pc and lr with inlined functions, and the source if it is on this computer. Click **Source folder…** if it is not next to the ELF. The page shows one crash. When the text holds more core dumps, a warning says how many. When the folder of the file holds more dumps, a line under the ELF says so. Kernel looks at up to 300 files there, and at logs up to 1 MB. The line says when there was more.
4. **Save the report** for the ticket (`Ctrl+E`). The browser prints it as PDF. Or export it to Excel, or copy it as text. A copy is not a saved report. The text at the left is not stored anywhere else, since a dump holds memory: Kernel asks once before typed registers are lost.

**Size and pins, under the answer.** With an ELF selected, the end of the page lists the largest functions and constants in flash and in RAM. No limit is checked there. **Check pins in a folder** holds the pin names in your code against the KiCad board or schematic in that folder. It says that all agree only when every pin it compared agrees and nothing was left unchecked.

No file at hand? **Try the worked example** on the start page does all of it with a small made-up crash, board and header. It needs no Git, no compiler and no board.

**From the command line**, for a board that is not on your desk: `kernel-cli crash crash.txt --elf fw.elf --to page.html` reads the same texts, and a Zephyr core dump as a log, as bytes or from its flash partition. It writes the same page. It ends with 0 only when the build is proven (by its build ID or by the program memory, see below) and the kind of fault, its place and the call stack are known, 3 when the ELF is another build (then no function is named), 5 when something is not known (also when two fault bits are set, because one may be left from an earlier fault), and 2 when there is no crash in the file. That is new and not tested as a whole yet.

### Registers and RAM from a debugger
You can use a debugger's registers with the RAM as a file. In GDB, while the board is halted, before you reset it:

```
info registers
dump binary memory ram.bin 0x20000000 0x20020000
x/5xw 0xE000ED28
```

Save what GDB printed as `regs.txt`. Then choose **RAM file** on the page and write its address, or type `kernel-cli crash regs.txt --ram ram.bin@0x20000000 --elf firmware.elf`. The text needs xPSR, msp and psp. When the board stands in its fault handler, Kernel finds the registers of the crash in the RAM. When registers and RAM do not fit each other, it says so, shows no calls and reads nothing else from the file. When nothing shows that the file is of this crash and begins at the address you gave, its values are "not proven", and a variable you asked for is Not checked. After a fault, msp and psp in the text settle that for the file that holds the saved registers. An sp alone does not.

In two cases more is needed: the board was halted outside a fault handler, or there is more than one RAM file. Then add some words of each file's memory to `regs.txt`, with the address as a number: `x/32xw 0x20004fd0` for the stack, with the value of sp, and `x/32xw 0x20000000` for a file that begins there. When all of them are the same in the file, and at least two are different and not 0, the address is shown. The report names the address to use for each file. A J-Link and OpenOCD can save the RAM too.

A dump of CrashCatcher opens like any other text or file. All of this is new and was not tried on a real board yet.

### Prove the build without a build ID
Most projects print no build ID. Then the program memory of the chip can prove that the ELF is the build that crashed. Read it out with a debugger before you program the chip again, and give it to the command:

```
dump binary memory flash.bin 0x08000000 0x08020000
kernel-cli crash crash.txt --elf firmware.elf --flash flash.bin@0x08000000
```

The first line is for GDB. Use the addresses of your chip. A J-Link, OpenOCD and STM32CubeProgrammer can save the memory too. The file has to be plain bytes, not an ELF, Intel HEX, S-record or UF2 file: for those the answer says what to do. Every byte that the ELF loads is compared, also the initial values of variables. In the window, use **RAM file** for this file.

- **Program memory matches**: all of the program is there and the same. It is the program that crashed, unless the chip was programmed again in the meantime.
- **Different build**: the code is different. No function is named. Check the address of the file first: a wrong address looks the same.
- **Not proven**: a part of the program is missing (the answer names the addresses), constants are different and no build ID matches, or the chip is protected and reads as 00 or FF.
- **Not proven** also when the text has a build ID and the ELF has none: the crash may be from a different build. Select the ELF with that ID. If the text is only a version or a commit, remove that line.
- Code that the ELF loads into the RAM has to be there too. Read out the RAM at the addresses that the answer names, and add it with `--ram`.
- **May be a different build**: something in the crash does not fit the ELF, although the memory or the build ID matches. The chip may have been programmed again before it was read out.
- A core dump that holds the program memory itself needs no file.
- **Constants that are different**: the report always says how many bytes, and the first address. A checksum or settings that were written after the link look like this. When a build ID matches, the build still passes. A value that is read from the different bytes is Not checked. Values from the rest of the memory keep their result.
- Words in the first 32 bytes that are 0 in the ELF may be different. A signed image for MCUboot and a checksum in the vector table are written there after the link. The answer says so.

A Zephyr core dump without its log has no fault registers. Its header has the number that Zephyr gave the fault, and the report names the kind of fault by it, such as 25 for a precise bus fault. The fault address is not in the dump. If you add a file with the fault registers (`--ram scb.bin@0xe000ed28`), its values are used and not the number. When its CFSR does not show the fault that the number names, the kind of fault is Not checked, since the registers may have been cleared before they were read. Zephyr gives one fault only, so an error while the registers were saved can be hidden behind it. The place and the call stack pass only when the saved registers fit the program: xPSR has its Thumb bit, pc is at an instruction, and lr is a return address (or the stack confirms the caller without it). When the dump shows the tasks, the registers also have to be in the stack of the task that ran. After a stack overflow the place, the call stack and the locals are Not checked, also when the log names the fault. All of this is new and was not tried on a real board yet.

### Variables at the crash
Below the confirmed call stack stand the arguments and locals of each function. To see another variable, write it into **Variables to show**, with commas between them: `state`, `buf[2]`, `s->scale`, `*p`. On the command line it is `--show state --show "s->scale"`. That is new and not tested as a whole yet.

- A name is first looked up in the function that crashed, and then in the whole program.
- **Optimized away**: the compiler kept nothing of it at this place. A build with `-Og` keeps more.
- **Not known**: it was in a register that was not saved. Print r4 to r11 in the fault handler, or use a core dump. A local is not known either when no call is confirmed, for example after a stack overflow.
- **Not in the dump**: its memory was not saved. A pasted stack holds no globals. A core dump holds those that you choose.
- **Not proven**: it is from a memory file, and nothing shows that the file is of this crash and begins at the address you gave. Or the memory and the ELF have different bytes there.
- **From the ELF**: it is a constant in the flash, which the program cannot change.

### Every task at the crash
When the ELF has Zephyr or FreeRTOS and the dump holds the RAM, the report lists every task: its state, its priority, how much of its stack was in use, and the calls that it was in. It is there in the window and with `kernel-cli crash`. With `--tasks` the command passes only when every task was found. That is new, and it was not tried on a real board yet.

- The RAM comes with a core dump of Zephyr that saves all of it (`CONFIG_DEBUG_COREDUMP_MEMORY_DUMP_LINKER_RAM`).
- Zephyr needs `CONFIG_THREAD_MONITOR`, and `CONFIG_THREAD_NAME` for the names. With `CONFIG_INIT_STACKS` the highest use of each stack is known.
- FreeRTOS has to be built with debug information (`-g`), since it has no table of its own. The size of a stack is known with `configRECORD_STACK_HIGH_ADDRESS`, or when the stack is an array of its own.
- A task whose saved registers do not fit is listed without calls, and it says why.
- FreeRTOS on several cores, and Zephyr with `CONFIG_USE_SWITCH`, are not read.

### Halted in the fault handler
The registers that a debugger shows there are the handler's own. The stacked registers of the crash are on the stack. Two commands read all that is needed, in GDB or in the **Debugger Console** view of STM32CubeIDE:

```
x/5xw 0xE000ED28
x/16xw $msp
```

The first one reads CFSR, HFSR, MMFAR and BFAR. The second one reads the stack. **GDB commands** on the page shows them, ready to copy. With an RTOS, the crashed task mostly uses the process stack: `p/x $lr` shows a number such as `0xfffffffd`, and if it ends in `d` or `c`, use `x/16xw $psp`. Paste the commands together with their output, because Kernel reads from them which stack it was.

A handler often pushes a few words of its own first, above all in a build without optimization. Kernel searches for the exception frame after them: the one position at which lr, pc and xPSR are consistent. If there is none, or more than one, it says so and shows no line. Then read more words, such as `x/32xw $msp`. A Cortex-M0, M0+ or M23 only needs the second command.

### Input format for unlabeled values
- `frame:` and the words from the stack pointer on, if the command is not in the text. The exception frame holds r0, r1, r2, r3, r12, lr, pc and xPSR, in this order.
- `stack:` and then the words, starting with the one at the stack pointer. Lines such as `20004fd0: 080000dc 080000bc` work too.
- `build id:` and the ID that the device printed. Link with `--build-id` to get one. Without it, nothing proves that the ELF is the program that ran, and the report says so.
- Write numbers with `0x`. Without it, `8200` can be hexadecimal or decimal. Kernel uses it only if the rest of the text shows which, such as `10F2D` or `1073741824` in the same dump. Otherwise it shows both readings and uses neither.
- An ESP32's crash is read by its own reader: paste the panic from the serial log (from "Guru Meditation Error" to the backtrace and "ELF file SHA256") and select the ELF of the build. The page names the backtrace's functions, files and lines; the fault bits of a Cortex-M are not there. This page does not read ESP-IDF's core dumps (the base64 between CORE DUMP START and END). On the command line, `kernel-cli crash-blobs FILE --elf ELF` reads those in ELF format. That is new and not tested as a whole yet.

### What to know
- The report shows what the processor rejected and where. It never names the root cause.
- The memory regions are those of the Cortex-M address map. Kernel does not know which memory your chip has.
- After an imprecise bus fault, pc is not the faulting instruction. MMFAR and BFAR count only if their valid bit is set.
- If pc is in a library (compiler, newlib, CMSIS or a downloaded package) or in code without line information, the first line also names the nearest function outside it. It says "possibly called from" if that is not certain.
- The source is read from your computer. Nothing proves that this is the source of the build that crashed. Check out the right version first.
- Registers that a debugger shows inside the fault handler are the handler's own. Kernel says so if xPSR, lr or the name of the function shows it.
- A stripped ELF, or several names for one piece of code, makes the result less certain. The report says so in both cases.
- The report has two call stacks. The confirmed one follows the frame information of the ELF (`.debug_frame`) through the saved registers and the stack, and each return address stands behind a call to the function below it. It needs `EXC_RETURN` when the chip has an FPU, and the stack with its addresses. Where something is missing it ends and says what. The possible one lists the other words of the stack that look like return addresses. Some of them may be old: they stay on the stack until they are overwritten.
- A Cortex-M0, M0+ and M23 have no registers that report the type of fault.
- A pc in the middle of an instruction, or an lr with no call before it, is a sign of a different build. With a different build ID, no line is shown at all.
- The code that an interrupt stopped is not determined, and split debug files (`.dwo`) are not supported.

No code is run and nothing is sent.

## The serial line of a board
**View, Serial monitor…** shows what a board says, and the numbers in its lines as curves. It was not tried on a real board yet.

## The signals in a CAN log
`kernel-cli can-signals drive.log --dbc motor.dbc` lists each signal of a saved log with its count, its range and its unit. This is only on the command line. It reads logs of candump, and ASC files with classic frames.

- `--limits limits.csv` holds signals against limits. The table has the columns `signal`, `least`, `most` and `unit`, and the unit is written as in the DBC file. A value that is exactly on the limit passes.
- `--out values.csv` writes every value with its time.
- `--bus can0` takes the frames of one bus, when the log has more than one.

A limit is Not checked when a line of the log could not be read, when a frame is too short for the signal, when the units differ, or when the value beyond the limit has a name in the DBC file. The same holds when a value inside the limit may be no measurement: its name in the DBC file says so ("Not available", "Sensor fault"), it is the last raw number and has a name, it is beyond the range of the DBC file, or every value of a quantity has a name. A signal is a quantity when it has a unit, a factor or an offset, when some of its values have no name, when only one value has a name, or when the names are only for the last raw numbers, such as 254 and 255. A list of states, such as 0 "Stopped" and 1 "Running", is held against its limit like a number.

An ASC file that begins a block and has no `End TriggerBlock` may be cut off, so its limits are Not checked. A log of candump has no such mark. When a copy of it stopped exactly at the end of a line, nobody can see it.

Try it with the files in `apps/kernel/examples/can`. One value of the speed is 0.25 rpm over its limit.

## C on Windows
Nothing to set up. If Windows has no C tools, Kernel builds and checks memory in the Linux inside it (WSL), while the project stays in its Windows folder. Errors are told in plain words under **Build**.

## See what an agent did
1. Press the star at the right, then **Start**. It is your own Claude Code, or [another agent](agents.md), with your own login.
2. Press **Put every turn on the timeline** once for each project. You see the two lines it adds first.
3. Open **Changes** and pick a point. Every file that changed since is listed, also those that shell commands changed.

**Was it tested?** `kernel-cli agent-proof --repo FOLDER --session LOG.jsonl` tells for each file that Claude Code edited whether its tests ran after the last edit. The logs are in `~/.claude/projects`.
- **PASS**: all tests ran after the last edit and passed, and no later command may have changed the file. Building, cleaning and flashing do not count as a change.
- When the test stood in a pipe, as in `ctest | tail -5`, its exit code is lost. Kernel then reads the test's own summary in the log, and says so. It needs a count above zero and no failure.
- **Not checked**: only some tests ran (`ctest -R ramp`), the code was only built or flashed, or the output is cut, or a filter such as `head` may hide a failure. Also when the build before `ctest` failed, since `ctest` then tests the old program.
- **Not checked** too, when the tests passed because they ask for less than in the last commit (or the one of `--since`): a limit such as `MAX_DUTY` was loosened or taken out, or became `None` or `UINT32_MAX`, the tighter of two `#define MAX_DUTY` lines was taken out and the looser one is left, `min(d, 70)` became `min(d, 100)`, or a test was skipped, taken out, or left with fewer or looser checks. The answer names the limit and the test. A tighter limit, a call with its `timeout=5` that is gone or stands elsewhere, a test with a new name, and a test that was skipped before are no reason. A test that has a new name and a different body counts as taken out.
- When the text does not tell whether a changed number is looser, such as `CELL_LOW_MV`, two lines that set one limit and changed places, or a check that expects a different value (`== 70` became `== 100`), the answer stays PASS and says "Look at this yourself" with the change.
- **FAIL**: the test failed, or no test ran after the last edit.

If a line is too much for Kernel, such as `ctest || true` or `(cd build && ctest)`, it says so. Then let the agent run the test on a line of its own.

A pass shows that these tests passed, not that they test this file. Kernel compares the limits and the tests by their text. It does not see everything: a number in an ordinary comparison such as `if d > 70`, a limit that is still there but not used any more, a line that was written anew with other words, a test that returns early, or a changed file that was never committed. Read those changes yourself. `ctest` builds nothing: when Kernel saw no build after the edit, it says so beside the PASS.

## What a name in the code is elsewhere
Let the pointer rest on a name, and Kernel says what the other files of the project know of it:
- `PIN_IMU_CS`: the net on the KiCad board, and which pins it joins.
- `ICM42688_WHO_AM_I`: which part on the board this chip is.
- `MC_ROLL_P`: its value in your settings, and in the newest flight.
- `amps_predict`: a model from Entropy, and how good it was.

When a pin has another number in the code than on the board, that stands first. It works for pins that the board calls GPIO4, IO4 or GP4, as on an ESP32 or a Pico. The command **Open what this name is on the board or in the flight** opens the file in Voltage, Pilot or Entropy.

## Review two versions
Before a board or a firmware is released, someone has to state what changed since the last release, which inconsistencies remain, what was accepted, and what was not checked.

1. Open the project folder. On its first page, click **Review two versions…**. It is also on **Changes** and in the **View** menu.
2. Kernel compares the last release with the folder as it is now. If nothing came after the last release, it compares the last two. Click a version to select a different one: a release by its name, a date such as `2024-03-01` or `1 March 2024`, or the folder as it is now. A date means the last change up to the end of that day, on the branch that is open now. Work from a different branch counts from the date on which it was merged.
3. Read the findings at the top. Click a place to go there. If a finding is not a problem, click **Accept** and enter the reason. The reason, your Git user name and the date are shown in the report. Without a reason, the report says that none was given. You accept exactly what the finding shows: if the name appears in a new place, the finding is open again.
4. Click **Accept** on each file that you reviewed, if you want that in the report too.
5. Click **Save report…**. It opens in the browser, which prints it or saves it as a PDF. **Export to Excel…** writes the same as a workbook.

The report begins with what was not read or not compared. Then come the findings, then the changes on each board: parts, values, footprints, every other field of a part, its "do not fit" mark (DNP), nets and their pins. Then BOMs, flights and models, the code with its lines added and removed, and all other files. Each file has the Git hash of both versions (`git hash-object FILE` gives the same one), and each file that was compared has its SHA-256. The checks made and the method are at the end.

**No history?** A folder that was downloaded as a ZIP has no older versions in it. Open the newer folder, click **Review two versions…**, then **Older folder…**, and select the older one. Files are paired by their path.

Limits:
- A schematic with several sheets is compared as one board. A part that moved to a different sheet is not a change. Parts are paired by reference designator, so after renumbering many of them differ.
- The same value in a different format, such as 0.1uF and 100nF, is listed but not counted.
- For a net that is in both versions, the table shows only the pins that left or joined, and how many stayed.
- Each schematic is compared with the layout of the same name. A part with a different value there is a finding.
- Not compared: positions of parts and tracks, zones, the pins that a schematic's wires connect, and unnamed nets. The pins on named nets come from the board file. Schematics of KiCad 5 and older are listed as not compared.
- Names such as `VGA` or `10k` are too generic to search for. The report lists the removed parts and nets that were not searched for.
- A submodule is listed with its two commits, and its changes are not compared. Files listed in `.gitignore` are not compared either. The report lists the first of them, or those that differ between two folders.
- Names are searched for in the files of the newer version, not in the current content of the folder.
- For code, only the changed lines are counted. Their function is not checked.
- Nothing in the project is built, run or sent, and none of its files are changed. Git is only read. Your decisions are stored in your own data folder, by the path of the project: if you move the project, they start again. Decisions that came with a project are shown as such and never counted. Your name comes from your own Git settings, not from those of the project.
- The review compares names, not meaning. It never says that a machine is acceptable: that is for you to decide.

## Review of changes
Open **Changes**. If more than code changed, the first entry is **All changes**: the board, the code, the frame, the flights and the tests together, each in the words of the app that knows it. The findings are at the top:

- A part that was replaced on the board but is still named in the firmware.
- A net that was renamed, and code that uses the old name.
- A pin with a different number in the code than on the board.
- A flight with settings that differ from the project's parameter file.
- Code or a board that changed, with no flight or test since.

Click a place of a finding to go there. A changelog that names the replaced part, or a document line that names the old and the new part, is a note below the files and not a finding. The line under the title shows how many items were not checked. Click it to go to that list. **Copy for a pull request** copies the review as text. It compares with the checkpoint you selected, or with the last commit if there is none.

**Decide file by file.** Click **Accept** on each file that you reviewed. **Put back…** shows its plan and reverts that one file. The rest stays. It needs a checkpoint from before the change. **Accept all …** accepts every file without a decision, also those not shown, and **Undo** takes that back. A decision is about one version of a file: if the file changes again, it is open again.

Below a file is what the agent was asked when it changed the file, from Claude Code and Codex.

**Save report…** and **Export to Excel…** work here too. They also have what was asked, what you accepted and put back, and what is still open. **Save as Markdown…** writes the same for a repository or a wiki.

The review compares names, not meaning: a part with a different name in your code is not found. Try it with **Review a small drone** on the start page.

It reads KiCad schematics and boards (6 and later), BOMs, scope captures, PX4 logs, flight tables, STEP models, machine parts lists, run results, and parameter files from QGroundControl and Mission Planner.

## Why is this line here
Put the cursor on a line. At its end stands who wrote it and what was asked for. **Why**, under the code (Ctrl+Shift+W), shows the request, what the agent said right before, and what the line was before that. **Open the conversation** goes to that place in it.

Kernel reads the files of Claude Code and Codex on this computer, so it also knows sessions from before you had Kernel. It finds lines that a shell command wrote, too: by their text in the command, or by the checkpoint after the turn. Lines it cannot place show what Git knows. Nothing is sent anywhere, and Kernel keeps only where things are, never the words. Turn it off in Settings, **Coding agents**.

## Comment on lines
Pick lines and press **Alt+Enter**. Write what should change, and go on reading. **Give all** to your agent puts your comments in its box as one message, each with its lines. You press Enter there.

## Put it back
Checkpoints and put back need a separate Quarter engine that is not part of the open-source Kernel. Without it the window says that they are off.

Pick a point, press **Put back to here**, read the list, confirm. Files that Git ignores, such as `.env` and SQLite databases, are in it too. Your files are saved first, and **Redo** goes back to that.

Put back is still in development. A long random check on Windows and Linux lost no file. Then one run on Windows gave a wrong report: a file that Git knows under two spellings was put back, and also named as left alone. That is repaired in the engine, and not proven yet. Not tested at all: a Mac, a power cut, and disks without hard links.

## Git, GitHub and GitLab
**Git** at the left: tick files, write a line, press Enter. Below are pull requests, checks and issues, through your own `gh` or `glab`. Rest the pointer on one to check out a branch, or to ask Claude Code why a check failed.

## Keys
| Key | Does |
|---|---|
| Ctrl+O | Open a folder |
| Ctrl+P | Find a file. `>` command, `@` function, `:` line |
| Ctrl+K, Ctrl+Shift+A | Find a command |
| Ctrl+Shift+F | Search in all files |
| Ctrl+Shift+B | Build |
| F5 | Debug: start, or go on |
| Shift+F5 | Debug: stop |
| F9 | Breakpoint on this line |
| F10, F11, Shift+F11 | Step over, into, out. F10 and F11 go one instruction while Machine code is in front. On Windows and Linux F10 goes to the menus while nothing is being debugged |
| Ctrl+Shift+C | Copy the result as text. On the page of a hard fault: the whole report of the fault. Elsewhere: what the Debug panel shows, also below a review of changes. With the panel closed or empty: the whole report of the review. In a terminal it copies what is selected |
| F12, Shift+F12 | Go to where this is defined, where it is used |
| F2 | Rename everywhere |
| Ctrl+. | Fixes for this place |
| Shift+Alt+F | Format the file |
| Ctrl+Space | Offer what could come next |
| Ctrl+Shift+W | Why is this line here |
| Alt+Enter | Comment on the picked lines for the agent |
| Ctrl+Shift+S | Take a checkpoint now |
| Ctrl+E | Save report… |
| Ctrl+, | Settings |

On a Mac, Cmd takes the place of Ctrl. The VS Code and JetBrains sets change many of these: [settings and keys](settings.md).

## If it stops
Text you had not saved comes back with its file. When another program changed that file since you opened it, Kernel says so, and the first save writes nothing: look at both versions first. Undo shows the one on disk. The report stays on your computer.

[24 things to do with it](kernel-uses.md)
