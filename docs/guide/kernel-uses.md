# Kernel: 24 uses

**First projects**
1. **C on any computer.** Open the folder, press Build, read the error in plain words, fix it, press Check memory.
2. **Find a leak.** Check memory names the line where the memory was asked for and never given back.
3. **Send what you think you send.** The overview shows how many files differ from the last commit.
4. **Read someone's code.** The outline lists every function; F12 goes to where a name comes from.

**Firmware**

5. **PlatformIO.** Open the folder: build, upload and serial monitor are under Run, with one upload for each board.
6. **ESP-IDF.** Build, flash and monitor, menuconfig and size, without remembering `idf.py`.
7. **Zephyr.** `west build`, flash and debug. Devicetree and Kconfig files are in colour.
8. **Arduino.** Compile, upload and the serial monitor for a sketch, through `arduino-cli`.
9. **Raspberry Pi Pico.** Build and load onto the board. PIO programs are in colour.
10. **Rust on a chip.** Flash and run through `cargo embed`.
11. **Linker scripts, assembly, G-code and PLC code** are read and coloured too.

**Web, mobile and servers**

12. **Any npm, pnpm, yarn, Bun or Deno project.** Its own scripts are the tasks.
13. **Django, Rails and Laravel.** Run the server, test, migrate.
14. **Flutter and Dart.** Run, test, analyze.
15. **Docker.** Containers of this project with ports and logs; compose up and down under Run.
16. **Terraform.** Plan and validate by a press. Apply is left to you, because it changes real machines.
17. **Look into a database.** Open a SQLite file or a CSV as a table.

**With a coding agent**

18. **Let it work and see everything it did**, one point for each turn, also what its shell commands changed.
19. **Ask why a check failed.** One press on the failed check in GitHub.
20. **Start on an issue.** One press, and it reads the issue and makes a plan.
21. **Give it other tools.** Settings, Coding agents: GitHub, Figma, Linear, Playwright and 23 more, each added by one press.

**With hardware in the same project**

22. **A changed parts list in words.** "R1 value 10k to 4.7k, D1 added", told by Voltage.
23. **A new flight log in words.** "alt_m highest 412 to 451", told by Pilot.
24. **A changed 3D model in words.** Parts renamed or added, told by Statics, with what it could not check.

**Also there:** a debugger for C, C++ and Rust (**F5**), and, on the command line only, work on a project on another computer (`kernel-cli remote`). Kernel has no notebooks: Entropy has them.
