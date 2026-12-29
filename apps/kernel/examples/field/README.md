# Examples for the field commands of round 8

Every file here is made up. They are the inputs of the commands in `CHANGELOG.md` for `limits`, `link-check`, `clocks`,
`fixed-point`, `pwm-check`, `rollback`, `trace` and `hexview`, and the test `apps/kernel-cli/tests/field_examples_exit.rs`
runs each one. Run them from the top folder of the repository.

```text
kernel-cli limits apps/kernel/examples/field/limits.txt --elf crates/elf-size/tests/data/gnu-i386-v1.elf --map crates/elf-size/tests/data/gnu-i386-v1.map --measurements apps/kernel/examples/field/measurements.csv
kernel-cli link-check apps/kernel/examples/field/firmware.ld --map crates/elf-size/tests/data/gnu-i386-v1.map --min-free FLASH=60KiB
kernel-cli clocks --input 8MHz --step "/8" --step "*336" --step "/4" --target 84MHz --max-error 0.1% --baud 115200 --oversampling 16 --frac-bits 0 --max-baud-error 1% --reg-min 1 --reg-max 65535
kernel-cli fixed-point apps/kernel/examples/field/step.csv --b "0.1,0.1" --a "-0.8" --word 16 --frac 15 --coef-frac 15 --acc-bits 32 --round nearest --overflow saturate --max-error 0.0001 --max-rms 0.0001 --min-headroom-bits 2
kernel-cli pwm-check --timer-clock 72MHz --period-counts 3600 --dead-time 200ns --duty-min 5% --duty-max 95% --duty-steps 3600 --min-frequency 15kHz --max-frequency 25kHz --min-dead-time 150ns --min-pulse 300ns --min-resolution-bits 10
kernel-cli rollback apps/kernel/examples/field/rollback-record.csv --release 2.0.0 --counter 3 --security-fix yes
kernel-cli trace apps/kernel/examples/field/trace/requirements.csv --links apps/kernel/examples/field/trace/links.csv --results apps/kernel/examples/field/trace/results.csv --tests-list apps/kernel/examples/field/trace/tests.txt
kernel-cli hexview apps/kernel/examples/field/demo.hex --find "DE AD BE EF" --dump 0x08000008 --length 32
```
