# Firmware with no board

A small program for QEMU's board mps2-an386 (Cortex-M4). You need `arm-none-eabi-gcc`, `make` and QEMU.

1. Build (the Build button, or `make`).
2. Run menu, **Run With No Board**, pick **Cortex-M4 (mps2-an386)**. The serial monitor shows the temperatures.
3. After a few readings it faults on purpose. Press **Analyze this fault** to go to the line.
4. **Debug** on the card attaches the debugger. The tab **Peripherals** reads UART0 by name (the file mps2.svd).
5. Without the debugger, **Read the RTT log of the chip** in the Debug panel shows the same text through RTT.
