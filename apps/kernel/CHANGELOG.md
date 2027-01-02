# Changelog

## 0.3.1 (2027-01-01)

Early work. Tested automatically on Linux. No person has tried these on Windows or macOS, and the builds are not signed.

Version 0.3.0 was never released. This is that version with these faults mended:

- A PLL that runs below 192 MHz in an STM32F401, or that gives less than 24 MHz, is refused. Both are limits of ST's datasheets that Kernel did not hold to.
- Numbers of the PLL and of the crystal are no longer written without a check when the system clock runs from another source.
- USB is held against its 48 MHz there too, and is Not checked when the file does not have every number of the PLL.
- "Move it here" keeps the name of a pin, or says which name and settings are gone.

New since 0.2.0:

- Pins and clocks of an STM32CubeMX project, edited in place. Not yet tried with ST's own files or with CubeMX.
- Smaller programs. The Linux download is a .tar.xz file.

## 0.1.9 

The first source release. Early work.
