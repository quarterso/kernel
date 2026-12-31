# Kernel: getting started

> Downloads, when there are any, are under Releases. How to install one is under Install in the [README](../../README.md). To build the app yourself, see [BUILD.md](../../BUILD.md).

Kernel is the app for code and firmware: build, flash, read the serial line, commit.

## Install: a plain folder
Nothing is installed and no administrator is needed. To remove Kernel, delete the folder. If you added it to the Start menu of Windows, delete that entry too: right-click it, **Open file location**. Your settings stay, [see where](settings.md#files). You need no account.

| System | Steps | The warning, because nothing is signed yet |
|---|---|---|
| Windows 10 or 11, 64 bit | Right-click the zip, **Properties**, tick **Unblock** if it is there. Unpack. Open `Kernel\Kernel.exe` | "Windows protected your PC": **More info**, **Run anyway** |
| macOS 12 or newer | Open the `.dmg`, drag the app to Applications. Open `Kernel.app` | macOS says it cannot check the app: **System Settings**, **Privacy & Security**, **Open Anyway** |
| Linux with a desktop | Unpack. In a terminal: `chmod +x Kernel/Kernel`, then `./Kernel/Kernel` | None |

Run only what you got from us. Check it first with `SHA256SUMS` from the same page ([how](start.md#check-the-download)).

## Your first task
No files of your own are needed.

1. On the start page press **Try the worked example**.
2. Follow the five steps on the page, about ten minutes: from a made-up crash to the line that caused it, a saved report, size by function, and one wrong pin against the board. No compiler, Git or board is needed.

Then open your own folder (`Ctrl+O`, on a Mac `Cmd+O`) and press **Ctrl+Shift+B** to build. Git, compilers and board tools are not inside Kernel: it uses the ones on your computer. **Checkpoints and put back need a separate Quarter engine that is not part of the open-source Kernel.** Without it Kernel says **Checkpoints are off**: keep your work in Git.

## Next
[Kernel: how to](kernel.md) · [what it never checks](kernel-limits.md) · [every command](commands-kernel.md)

An answer looks wrong? [Tell us](report.md). Every check says PASS, FAIL or Not checked, and Not checked is never a pass.
