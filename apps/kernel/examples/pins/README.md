# Pins and clocks

Open this folder in Kernel and press **Pins and clocks** on the overview. Pick `node.ioc`.

- `node.ioc`: a board with an STM32F401: a lamp on PA5, a button on PC13, a serial line on PA2, I2C on PB9, and 84 MHz from a crystal of 8 MHz.
- `bring-up.ioc`: a second project for the same chip. It names three more pins, so Kernel offers them for `node.ioc` too.

Try it: press PA5 and make it an input. Press PA2 and make it an output: Kernel refuses, as USART2_TX is on it. Set `pllp` to 2: Kernel refuses, as 168 MHz is over the 84 MHz of this chip.

Both files were written by hand in the form that STM32CubeMX saves. They were not made by it. To see every pin and every function of the chip, press **Choose the pin file** and take `STM32F401R(D-E)Tx.xml` from the folder `db/mcu` of your STM32CubeMX. It is not in this folder.
