//! `pin-config` on the example project: it lists, saves only the lines of the change, and refuses with exit 3.

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;

const NODE: &str = include_str!("../../kernel/examples/pins/node.ioc");
const OTHER: &str = include_str!("../../kernel/examples/pins/bring-up.ioc");

#[test]
fn pins_and_clocks_are_listed_saved_and_refused() {
    let p = Project::new("pin-config", &[("node.ioc", NODE), ("bring-up.ioc", OTHER)]);
    let (code, out) = p.cli(&["pin-config", "node.ioc"]);
    assert!(code == 0 && out.contains("STM32F401RET6\n") && out.contains("PA2   USART2_TX") && out.contains("PC6   Not used") && out.contains("can be: USART6_TX") && out.contains("sysclk 84 MHz, HCLK 84 MHz, APB1 42 MHz, APB2 84 MHz, the output Q of the PLL 48 MHz\n"), "{out}");

    let (code, out) = p.cli(&["pin-config", "node.ioc", "--label", "PA5=LAMP", "--print"]);
    assert!(code == 0 && out.contains("-PA5.GPIO_Label=LED [Green]\n+PA5.GPIO_Label=LAMP\nNothing was written") && p.read("node.ioc") == NODE, "{out}");

    // One refusal, and the changes before it are not written either.
    for (args, why) in [(["--label", "PA5=LAMP", "--set", "PA2=output"], "PA2 is used by USART2_TX"), (["--label", "PA5=LAMP", "--clock", "pllp=2"], "sysclk is 168 MHz, at most 84 MHz is allowed")] {
        let (code, out) = p.cli(&[&["pin-config", "node.ioc"][..], &args[..]].concat());
        assert!(code == 3 && out.contains(why) && out.contains("Nothing was written") && p.read("node.ioc") == NODE, "{out}");
    }
    assert_eq!(p.cli(&["pin-config", "node.ioc", "--start", "PA5=2"]).0, 2);

    let (code, out) = p.cli(&["pin-config", "node.ioc", "--set", "PB3=output", "--label", "PB3=DOOR", "--pull", "PC13=down"]);
    assert!(code == 0 && out.contains("Saved node.ioc"), "{out}");
    let now = p.read("node.ioc");
    assert!(now.contains("PB3.GPIOParameters=GPIO_Label\nPB3.GPIO_Label=DOOR\nPB3.Locked=true\nPB3.Signal=GPIO_Output\n") && now.contains("Mcu.Pin8=PB3\nMcu.PinsNb=9\n"), "{now}");
    // The rest of the file is as it was.
    let rest: Vec<&str> = now.lines().filter(|l| !l.starts_with("PB3.") && !l.starts_with("Mcu.Pin8") && !l.starts_with("Mcu.PinsNb") && !l.contains("GPIO_PuPd=GPIO_PULLDOWN")).collect();
    let was: Vec<&str> = NODE.lines().filter(|l| !l.starts_with("Mcu.PinsNb") && *l != "PC13-ANTI_TAMP.GPIO_PuPd=GPIO_PULLUP").collect();
    assert_eq!(rest, was);
    // The C code follows the saved file.
    let (code, out) = p.cli(&["init-code", "node.ioc", "--out", "src"]);
    assert!(code == 0 && p.read("src/board_init.h").contains("#define DOOR_PIN 3u"), "{out}");
}
