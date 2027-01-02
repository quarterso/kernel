//! Row 21: the code that sets clocks and pins is made from a list, and made again without the loss of a person's code. The C is
//! built for the chip, and is run here against registers that are kept in the memory: the values that must stand in them
//! afterwards were worked out by hand from RM0090. No real chip was tried. The .ioc was written by hand in the form that
//! STM32CubeMX saves, for the same board as the list, so the same registers must come out.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run, tools};

const BOARD: &str = "# Nucleo
clock hse=8MHz pllm=4 plln=168 pllp=4 pllq=7 ahb=1 apb1=2 apb2=1 latency=2 vos=2
limit sysclk=84MHz apb1=42MHz apb2=84MHz
pin PA5  output LED start=1
pin PC13 input  BUTTON pull=up
pin PA2  af7    USART2_TX
pin PB9  af4    I2C1_SDA type=open-drain pull=up speed=high
pin PA0  analog POT
";

/// Registers in the memory. The chip's own answers: a clock that is switched on is ready, and SWS follows SW.
const FAKE: &str = "#include <stdint.h>
#include <stdio.h>
static uint32_t mem[0x24000 / 4], pwr;
static uint32_t *fake(uint32_t a)
{
    uint32_t *cr = &mem[0x3800 / 4], *cfgr = &mem[0x3808 / 4];
    *cr = (*cr & ~(1u << 1 | 1u << 17 | 1u << 25)) | (*cr & (1u << 0 | 1u << 24)) << 1 | (NO_CRYSTAL ? 0 : (*cr & 1u << 16) << 1);
    *cfgr = (*cfgr & ~12u) | (*cfgr & 3u) << 2;
    return a == 0x40007000u ? &pwr : &mem[(a - 0x40020000u) / 4];
}
#define BOARD_REG(a) (*fake(a))
#include \"board_init.c\"
int main(void)
{
    mem[0x3804 / 4] = 0x24003010u; mem[0x3800 / 4] = 0x83u; mem[0] = 0xA8000000u; pwr = 0xC000u;
    printf(\"clock %d\\n\", board_clock_init());
    board_pins_init();
    printf(\"PLLCFGR %08x CFGR %08x ACR %08x PWR %08x\\n\", *fake(0x40023804u), *fake(0x40023808u), *fake(0x40023C00u), pwr);
    printf(\"ENR %x A %08x %08x %08x B %08x %08x %08x %08x %08x C %08x %08x\\n\", *fake(0x40023830u), *fake(0x40020000u), *fake(0x40020018u), *fake(0x40020020u),
        *fake(0x40020400u), *fake(0x40020404u), *fake(0x40020408u), *fake(0x4002040Cu), *fake(0x40020424u), *fake(0x40020800u), *fake(0x4002080Cu));
    return 0;
}
";

#[test]
fn row_21_init_code_is_made_again_and_hand_edits_are_kept() {
    let p = Project::new("init-code", &[("board.txt", BOARD), ("src/fake.c", FAKE)]);
    let (code, out) = p.cli(&["init-code", "board.txt", "--out", "src"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("sysclk 84 MHz, APB1 42 MHz, APB2 84 MHz, the output Q of the PLL 48 MHz\n5 pins"), "{out}");
    // Without the compilers the code is not run, and all that does not need them is held.
    let builds = tools(&["arm-none-eabi-gcc", "gcc"]);
    let build = |more: &str| {
        run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-Wall", "-Wextra", "-Werror", "-O2", "-ffreestanding", "-c", "board_init.c", "-o", "board_init.o"], &p.root.join("src"));
        run("gcc", &["-Wall", "-Werror", &format!("-DNO_CRYSTAL={more}"), "fake.c", "-o", "fake"], &p.root.join("src"));
        run(p.root.join("src/fake").to_str().unwrap(), &[], &p.root.join("src"))
    };
    // PLLCFGR: Q 7 at 24, the crystal at 22, P/2-1 = 1 at 16, N 168 at 6, M 4: 07400000 + 10000 + 2a00 + 4, and the 2 at 28 that
    // was there. CFGR: SW and SWS 2, APB1 /2 = 4 at 10. ACR: 2 wait states and 7 at 8. PWR: 2 at 14.
    // Port A, mode: a8000000 with 1 at 10 (PA5), 2 at 4 (PA2) and 3 at 0 (PA0). PA5 high: bit 5. PA2: 7 at 8.
    // Port B, PB9: mode 2, speed 2 and pull 1 at 18, open drain bit 9, function 4 at 4 of the high word. PC13: pull 1 at 26.
    let want = "clock 0\nPLLCFGR 27412a04 CFGR 0000100a ACR 00000702 PWR 00008000\nENR 7 A a8000423 00000020 00000700 B 00080000 00000200 00080000 00040000 00000040 C 00000000 04000000\n";
    if builds {
        assert_eq!(build("0"), want);
        assert!(build("1").starts_with("clock 1\n"), "a crystal that does not run is said, not waited for without an end");
    }

    // A person writes into two sections. The list gets one more pin, and the code is made again.
    let c = p.read("src/board_init.c");
    let mine = "    /* kept: \u{e4}, \t and  spaces */\n    extern int before;\n    before = 1;\n";
    let edited = c.replace("    /* USER CODE BEGIN clock begin */\n", &format!("    /* USER CODE BEGIN clock begin */\n{mine}")).replace("/* USER CODE BEGIN functions */\n", "/* USER CODE BEGIN functions */\nint before;\n");
    assert_ne!(edited, c);
    p.put("src/board_init.c", &edited);
    p.put("board.txt", &format!("{BOARD}pin PD12 output LED2\n"));
    let (code, out) = p.cli(&["init-code", "board.txt", "--out", "src"]);
    assert!(code == 0 && out.contains("board_init.c: written, 2 section(s) with code of your own kept") && out.contains("6 pins"), "{out}");
    let again = p.read("src/board_init.c");
    assert!(again.contains(mine) && again.contains("BEGIN functions */\nint before;\n/* USER CODE END functions */") && again.contains("/* PD12 LED2 */") && p.read("src/board_init.h").contains("#define LED2_PIN 12u"), "{again}");
    assert!(!builds || build("0").contains("ENR f "));
    // The same list again changes nothing, and taking the pin away gives the file from before, with the person's code.
    let (_, out) = p.cli(&["init-code", "board.txt", "--out", "src"]);
    assert!(out.contains("board_init.c: up to date") && p.read("src/board_init.c") == again, "{out}");
    p.put("board.txt", BOARD);
    assert_eq!(p.cli(&["init-code", "board.txt", "--out", "src"]).0, 0);
    assert_eq!(p.read("src/board_init.c"), edited);

    // An edit elsewhere, a mark that is gone, a section of the person's own making, a file that is not ours: nothing is written.
    for (what, text) in [
        ("outside", edited.replace("return 3;", "return 33;")),
        ("mark", edited.replace("/* USER CODE END functions */\n", "")),
        ("foreign", "int board_clock_init(void) { return 0; }\n".to_string()),
    ] {
        p.put("src/board_init.c", &text);
        p.put("board.txt", &format!("{BOARD}pin PD12 output LED2\n"));
        let (code, out) = p.cli(&["init-code", "board.txt", "--out", "src"]);
        assert!(code == 3 && out.contains("Nothing was written"), "{what}: {out}");
        assert!(p.read("src/board_init.c") == text && !p.read("src/board_init.h").contains("LED2"), "{what}");
    }

    // Over a limit; and lists that cannot be right.
    let (code, out) = {
        p.put("fast.txt", &BOARD.replace("pllp=4", "pllp=2"));
        p.cli(&["init-code", "fast.txt", "--out", "new"])
    };
    assert!(code == 3 && out.contains("sysclk is 168 MHz, at most 84 MHz is allowed") && !p.root.join("new").exists(), "{out}");
    // Too few wait states crash the chip at the switch; over 168 MHz it needs what is not made here.
    p.put("slow.txt", &BOARD.replace("latency=2", "latency=1"));
    let (code, out) = p.cli(&["init-code", "slow.txt", "--out", "new"]);
    assert!(code == 3 && out.contains("latency=1 is too few") && !p.root.join("new").exists(), "{out}");
    p.put("over.txt", &BOARD.replace("plln=168 pllp=4", "plln=180 pllp=2").replace("latency=2", "latency=5").replace("apb1=2 apb2=1", "apb1=4 apb2=2").replace("sysclk=84MHz apb1=42MHz apb2=84MHz", "sysclk=180MHz apb1=45MHz apb2=90MHz"));
    let (code, out) = p.cli(&["init-code", "over.txt", "--out", "new"]);
    assert!(code == 3 && out.contains("over-drive"), "{out}");
    // The PLL at 8 MHz / 4 * 90 = 180 MHz is too slow for an STM32F401 and right for an F405. At 8 / 4 * 60 / 8 = 15 MHz it gives less
    // than the 24 MHz of both datasheets.
    let list = |n: u32, by: u32, most: u32| BOARD.replace("plln=168 pllp=4", &format!("plln={n} pllp={by}")).replace("sysclk=84MHz", &format!("sysclk={most}MHz"));
    for (n, by, most, code, say) in [(90, 4, 84, 3, "needs 192 to 432 MHz"), (90, 4, 168, 0, "sysclk 45 MHz"), (60, 8, 168, 3, "at least 24 MHz"), (96, 8, 84, 0, "sysclk 24 MHz")] {
        p.put("pll.txt", &list(n, by, most));
        let (got, out) = p.cli(&["init-code", "pll.txt", "--out", "new", "--print"]);
        assert!(got == code && out.contains(say) && !p.root.join("new").exists(), "{n} {by} {most}: {got} {out}");
    }
    for (from, to) in [("PA5 ", "PA2 "), ("PA5 ", "PA13"), ("PA5 ", "PZ5 "), ("LED start", "POT start"), ("af7 ", "af16"), ("pllp=4", "pllp=3"), ("limit ", "#limit "), ("start=1", "start=1 speed=warp")] {
        assert!(BOARD.contains(from));
        p.put("bad.txt", &BOARD.replacen(from, to, 1));
        assert_eq!(p.cli(&["init-code", "bad.txt", "--out", "new"]).0, 2, "{from} -> {to}");
    }
}

const IOC: &str = "#MicroXplorer Configuration settings - do not modify
Mcu.CPN=STM32F401RET6
Mcu.Family=STM32F4
Mcu.IP0=RCC
Mcu.Name=STM32F401R(D-E)Tx
Mcu.Pin0=PC13-ANTI_TAMP
Mcu.Pin1=PH0 - OSC_IN
Mcu.Pin2=PA0-WKUP
Mcu.Pin3=PA2
Mcu.Pin4=PA5
Mcu.Pin5=PA13
Mcu.Pin6=PB9
Mcu.Pin7=VP_SYS_VS_Systick
Mcu.PinsNb=8
PA0-WKUP.Signal=ADCx_IN0
PA13.Mode=Serial_Wire
PA13.Signal=SYS_JTMS-SWDIO
PA2.Mode=Asynchronous
PA2.Signal=USART2_TX
PA5.GPIOParameters=PinState,GPIO_Label
PA5.GPIO_Label=LED [Green]
PA5.Locked=true
PA5.PinState=GPIO_PIN_SET
PA5.Signal=GPIO_Output
PB9.GPIOParameters=GPIO_Speed,GPIO_PuPd
PB9.GPIO_PuPd=GPIO_PULLUP
PB9.GPIO_Speed=GPIO_SPEED_FREQ_HIGH
PB9.Mode=I2C
PB9.Signal=I2C1_SDA
PC13-ANTI_TAMP.GPIOParameters=GPIO_PuPd,GPIO_Label,GPIO_ModeDefaultEXTI
PC13-ANTI_TAMP.GPIO_Label=BUTTON
PC13-ANTI_TAMP.GPIO_ModeDefaultEXTI=GPIO_MODE_IT_FALLING
PC13-ANTI_TAMP.GPIO_PuPd=GPIO_PULLUP
PC13-ANTI_TAMP.Signal=GPXTI13
PH0\\ -\\ OSC_IN.Mode=HSE-External-Oscillator
PH0\\ -\\ OSC_IN.Signal=RCC_OSC_IN
RCC.48MHZClocksFreq_Value=48000000
RCC.APB1CLKDivider=RCC_HCLK_DIV2
RCC.APB1Freq_Value=42000000
RCC.APB2Freq_Value=84000000
RCC.HCLKFreq_Value=84000000
RCC.HSE_VALUE=8000000
RCC.PLLCLKFreq_Value=84000000
RCC.PLLM=4
RCC.PLLN=168
RCC.PLLP=RCC_PLLP_DIV4
RCC.PLLSourceVirtual=RCC_PLLSOURCE_HSE
RCC.SYSCLKFreq_VALUE=84000000
RCC.SYSCLKSource=RCC_SYSCLKSOURCE_PLLCLK
RCC.VCOInputFreq_Value=2000000
RCC.VCOOutputFreq_Value=336000000
board=custom
";

#[test]
fn row_21_a_cubemx_project_gives_the_code_and_hand_edits_are_kept() {
    let p = Project::new("init-ioc", &[("node.ioc", IOC), ("src/fake.c", FAKE)]);
    let make = || p.cli(&["init-code", "node.ioc", "--out", "src"]);
    let builds = tools(&["arm-none-eabi-gcc", "gcc"]);
    let build = || {
        run("arm-none-eabi-gcc", &["-mcpu=cortex-m4", "-mthumb", "-Wall", "-Wextra", "-Werror", "-O2", "-ffreestanding", "-c", "board_init.c", "-o", "board_init.o"], &p.root.join("src"));
        run("gcc", &["-Wall", "-Werror", "-DNO_CRYSTAL=0", "fake.c", "-o", "fake"], &p.root.join("src"));
        run(p.root.join("src/fake").to_str().unwrap(), &[], &p.root.join("src"))
    };
    let (code, out) = make();
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("sysclk 84 MHz, APB1 42 MHz, APB2 84 MHz, the output Q of the PLL 48 MHz\n5 pins") && out.contains("PC13 is set as an input: its interrupt is not switched on here") && out.contains("PA13 (SYS_JTMS-SWDIO) is left"), "{out}");
    // PLLQ (7) is not in the file, as CubeMX leaves out some values: 336 / 48. The rest is the board of the list, but the
    // voltage scale, which stays as the chip has it.
    if builds {
        assert_eq!(build(), "clock 0\nPLLCFGR 27412a04 CFGR 0000100a ACR 00000702 PWR 0000c000\nENR 7 A a8000423 00000020 00000700 B 00080000 00000200 00080000 00040000 00000040 C 00000000 04000000\n");
    }
    let header = p.read("src/board_init.h");
    assert!(header.contains("#define LED_PIN 5u") && header.contains("#define BUTTON_PIN 13u") && header.contains("#define USART2_TX_PIN 2u"), "{header}");

    // A person writes into a section, somebody adds a pin and slows APB2 in CubeMX, and the code is made again.
    let c = p.read("src/board_init.c");
    let edited = c.replace("    /* USER CODE BEGIN pins end */\n", "    /* USER CODE BEGIN pins end */\n    extern int ready;\n    ready = 1;\n").replace("/* USER CODE BEGIN functions */\n", "/* USER CODE BEGIN functions */\nint ready;\n");
    assert_ne!(edited, c);
    p.put("src/board_init.c", &edited);
    p.put("node.ioc", &IOC.replace("Mcu.PinsNb=8", "Mcu.Pin8=PD12\nMcu.PinsNb=9\nPD12.Signal=GPIO_Output\nPD12.GPIO_Label=LED2").replace("RCC.APB2Freq_Value=84000000", "RCC.APB2Freq_Value=42000000\nRCC.APB2CLKDivider=RCC_HCLK_DIV2"));
    let (code, out) = make();
    assert!(code == 0 && out.contains("board_init.c: written, 2 section(s) with code of your own kept") && out.contains("6 pins"), "{out}");
    let again = p.read("src/board_init.c");
    assert!(again.contains("    ready = 1;\n") && again.contains("\nint ready;\n") && again.contains("/* PD12 LED2 */"), "{again}");
    // APB2 / 2 is 4 at bit 13 of CFGR.
    assert!(!builds || build().contains("CFGR 0000900a ACR 00000702"), "{again}");

    // A divider that is not what the frequencies say, a chip that is not known, and a function that is not known.
    for (from, to, why) in [
        ("RCC.PLLN=168", "RCC.PLLN=160", "RCC.PLLN is 160, and the frequencies of the file say 168"),
        ("RCC.48MHZClocksFreq_Value=48000000\n", "", "neither RCC.PLLQ nor the frequencies"),
        ("Mcu.CPN=STM32F401RET6", "Mcu.CPN=STM32F746ZGT6", "STM32F746ZGT6: only the STM32F401"),
        ("PA2.Signal=USART2_TX", "PA2.Signal=EVENTOUT", "--af PA2=NUMBER"),
    ] {
        assert!(IOC.contains(from));
        p.put("bad.ioc", &IOC.replace(from, to));
        let (code, out) = p.cli(&["init-code", "bad.ioc", "--out", "new"]);
        assert!(code == 2 && out.contains(why) && !p.root.join("new").exists(), "{why}: {out}");
    }
    let (code, out) = p.cli(&["init-code", "bad.ioc", "--out", "new", "--af", "PA2=15"]);
    assert!(code == 0 && p.read("new/board_init.c").contains("| 15u << 8;"), "{out}");
}

/// A project that brings `board_init.c.part` as a link: the code was written through it, over a file of the person.
#[cfg(unix)]
#[test]
fn a_link_that_the_project_brings_is_not_written_through() {
    let p = Project::new("init-code-link", &[("board.txt", BOARD), ("src/keep.txt", "")]);
    let mine = p.base.join("mine.txt");
    std::fs::write(&mine, "mine\n").unwrap();
    for f in ["board_init.c.part", "board_init.h.part"] {
        std::os::unix::fs::symlink(&mine, p.root.join("src").join(f)).unwrap();
    }
    let (code, out) = p.cli(&["init-code", "board.txt", "--out", "src"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "mine\n");
    assert!(!p.root.join("src/board_init.c").is_symlink() && p.read("src/board_init.c").contains("board_clock_init"));
}
