# Kernel

Kernel is a desktop app for firmware and code, written in Rust: editor, terminal, Git, builds, debugger, serial monitor and hard fault reports, with a command line, `kernel-cli`, that also serves AI agents over MCP. It uses the Git, compilers and board tools that are on your computer. It needs no account.

## How far it is

From our own list of the daily and weekly jobs of this field, as of 14 to 16 December 2026. "Works" means done from start to end in the app and checked by a test, a second program or by hand. It does not mean an engineer has used it. Later changes are not all in this list, and some were never run.

**Works:** finding files and words; editing; completion and errors while typing (tried with C, Python, Rust and TypeScript); build, load and tasks; reading diffs; commits, branches and pull requests through `gh`; reviewing what an agent changed; memory faults in C in plain words.

**Partly:** serial monitor (no real board was tried); stepping through code (tried on Linux with gdb, never on Windows or a chip); explaining a crash of a chip (Cortex-M); test lists; firmware pins against the board; release checks on a firmware image (not tried on a vendor image, and no signature check).

**Not there:** work over SSH, several agents side by side, seeing registers by name, running firmware with no board, flash and memory use by function in this list, merge conflicts, secrets and security scan.

## What is not proven

- **This is pre-release software, built with Claude Code.** No engineer outside the project is known to have used it for real work. Do not rely on an answer without your own check.
- This copy was built and its tests were run on 31 December 2026 on Ubuntu under Windows (WSL). It has not been tried by a person on Windows or macOS, and the ten minute try below has not been run on it.
- **Checkpoints and put back** need a separate engine that is not part of this source. Without it Kernel says they are off.
- Some tests need files that are not in this repository. They were removed, and other tests may fail for the same reason.

The app answers PASS, FAIL or Not checked. Something that is missing or cannot be read is meant to show as Not checked, never as a pass. If you see otherwise, that is a bug. What it never checks is in [docs/guide/kernel-limits.md](docs/guide/kernel-limits.md).

## Install

Downloads are under [Releases](../../releases). If there are none yet, build the app as shown below.

| System | File | Steps |
|---|---|---|
| Windows 10 or 11, 64 bit | `Kernel-VERSION-windows-x64.exe` | Run it. It installs for you only and needs no administrator |
| The same, without installing | `Kernel-VERSION-windows-x64.zip` | Unpack it and open `Kernel\Kernel.exe`. Keep the folder together |
| macOS 12 or newer | `Kernel-VERSION-macos-arm64.dmg` for Apple Silicon, `-macos-x64.dmg` for Intel | Open it and drag Kernel to Applications |
| Linux, 64 bit, glibc 2.35 or newer | `Kernel-VERSION-linux-x64.tar.xz` | Unpack it and start `Kernel/Kernel`. `./add-to-menu.sh` in that folder adds it to your menu. You need a Vulkan driver |

**The builds are not signed.** Windows and macOS cannot tell who made them, and they warn you:

- **Windows** shows "Windows protected your PC" (SmartScreen). Choose **More info**, then **Run anyway**.
- **macOS** says that Apple could not verify the app (Gatekeeper). Close the message with **Done**. Open **System Settings**, **Privacy & Security**, scroll down, and choose **Open Anyway** beside Kernel. You do this once for each version.

That allows this one app. Leave SmartScreen and Gatekeeper switched on. Take the file only from the Releases page of this repository, and compare it with `SHA256SUMS` there: `Get-FileHash FILE` on Windows, `shasum -a 256 FILE` on macOS, `sha256sum FILE` on Linux. If you see a different warning, or a virus scanner removes the file, do not go around it: open an issue.

## Build

You need Git and [rustup](https://rustup.rs). The system packages for Linux, Windows and macOS are in [BUILD.md](BUILD.md).

    cargo app

This is short for a release build of the window and the command line. Do not add `--locked`: the lock file was trimmed from a larger workspace, and Cargo drops what is not needed on the first build. The versions that stay do not change.

## Try it in ten minutes

After the build, start `target/release/kernel`.

1. On the start page press **Try the worked example**. No compiler, Git or board is needed.
2. Follow the five steps on the page: from a made-up crash to the line that caused it, a saved report, size by function, and one wrong pin against the board.

## More

The guide starts at [docs/guide](docs/guide/README.md). To send a change, read [CONTRIBUTING.md](CONTRIBUTING.md). The licence is Apache 2.0, in [LICENSE](LICENSE), with [NOTICE](NOTICE).
