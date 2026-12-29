//! Kernel does not carry the other apps' engines. It asks the app that is installed, and when none is, says which app
//! explains a file. The small KiCad reader for firmware pins is its own.

/// The dependencies Kernel ships with: none of the four engines. They may be dev-dependencies, for the tests.
#[test]
fn kernel_carries_no_other_apps_engine() {
    for (name, toml) in [("apps/kernel", include_str!("../Cargo.toml")), ("crates/explain", include_str!("../../../crates/explain/Cargo.toml")), ("apps/kernel-ui", include_str!("../../kernel-ui/Cargo.toml"))] {
        let shipped = toml.split("[dev-dependencies]").next().unwrap();
        for engine in ["statics =", "pilot =", "voltage =", "entropy ="] {
            assert!(!shipped.lines().any(|l| l.trim_start().starts_with(engine)), "{name} depends on {engine}");
        }
    }
    assert!(include_str!("../Cargo.toml").contains("quarter-board ="), "the small KiCad reader stays");
}

/// With no other Quarter app installed, the review of a parts list names Voltage and says it is not installed.
#[test]
fn with_no_app_installed_kernel_names_the_app() {
    let none = std::env::temp_dir().join(format!("kernel-thin-cards-{}", std::process::id()));
    std::fs::create_dir_all(&none).unwrap();
    let t = quarter_explain::explain_here(std::path::Path::new("hw/bom.csv"), b"Reference,Value\nR1,1k\n", b"Reference,Value\nR1,2k\n", Some(&none)).unwrap();
    assert_eq!(t.headline, "Install Voltage to see what changed in this circuit parts list");
    assert!(t.not_checked[0].contains("Voltage is not installed"), "{t:?}");
    let _ = std::fs::remove_dir_all(&none);
}
