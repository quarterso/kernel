# Core dumps of real chips

`esp32c3.b64` and `esp32s2.b64` are `tests/esp32c3/coredump.b64` and `tests/esp32s2/coredump.b64` of
https://github.com/espressif/esp-coredump at commit 8aabb5bc14763c1a73cb1e133b36d6adfb0737e1, unchanged.
Copyright Espressif Systems (Shanghai) CO LTD, Apache License 2.0 (https://www.apache.org/licenses/LICENSE-2.0).

What `expected_output` beside them says, and the tests ask for:

| Chip | Core | pc of the task that crashed | Function |
|---|---|---|---|
| ESP32-C3 | RISC-V | 0x40380698 | panic_abort+18 |
| ESP32-S2 | Xtensa | 0x40029a74 | panic_abort+16 |
