//! Row 79 for STM32 code: the pins of a CubeMX main.h and of plain names against a KiCad board written here.

use std::process::Command;

const BOARD: &str = r#"(kicad_pcb (version 20240108) (net 1 "/LD2") (net 2 "/BUTTON") (net 3 "/IMU_CS") (net 4 "GND")
  (footprint "LQFP64" (layer "F.Cu") (property "Reference" "U1" (at 0 0)) (property "Value" "STM32F411RETx" (at 0 0))
    (pad "21" smd rect (net 1 "/LD2") (pinfunction "PA5")) (pad "34" smd rect (net 2 "/BUTTON") (pinfunction "PB13")) (pad "58" smd rect (net 3 "/IMU_CS") (pinfunction "PB6")) (pad "1" smd rect (net 4 "GND") (pinfunction "VSS"))))
"#;

const MAIN_H: &str = "#define LD2_Pin GPIO_PIN_5\n#define LD2_GPIO_Port GPIOA\n#define BUTTON_Pin GPIO_PIN_13\n#define BUTTON_GPIO_Port GPIOC\n#define IMU_CS PB6\n";

#[test]
fn row_79_stm32_pins_against_the_board() {
    let d = std::env::temp_dir().join(format!("kernel-pins-stm32-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("board.kicad_pcb"), BOARD).unwrap();
    let run = |header: &str| {
        std::fs::write(d.join("main.h"), header).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["pins", "--repo"]).arg(&d).output().unwrap();
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
    };
    let (code, out) = run(MAIN_H);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("BUTTON is PC13 here, and PB13 of U1 on the board"), "{out}");
    assert!(out.contains("agree: 2") && out.contains("differ: 1"), "{out}");
    let right = MAIN_H.replace("GPIOC", "GPIOB");
    let (code, out) = run(&right);
    assert!(code == 0 && out.contains("3 agree with the board"), "{out}");
    // A pin without its port, and a net that the code no longer names, are not a pass.
    let (code, out) = run(&right.replace("#define LD2_GPIO_Port GPIOA\n", ""));
    assert!(code == 5 && out.contains("LD2_GPIO_Port"), "{out}");
    let (code, out) = run(&right.replace("#define IMU_CS PB6\n", ""));
    assert!(code == 5 && out.contains("Net IMU_CS"), "{out}");
    let _ = std::fs::remove_dir_all(&d);
}
