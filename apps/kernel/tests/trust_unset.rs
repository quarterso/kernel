//! Without a settings folder nobody can say what is trusted. Then nothing is. Alone in its file: the settings folder is set
//! once for a whole program, and here it never is.

use kernel::trust;

#[test]
fn without_a_settings_folder_no_folder_is_trusted() {
    let d = std::env::temp_dir().join(format!("kernel-trust-unset-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    assert!(!trust::allowed(&d));
    assert!(trust::check(&d).unwrap_err().starts_with(trust::ASK));
    assert!(kernel::git::stage(&d, &["a.c".to_string()]).unwrap_err().starts_with(trust::ASK));
    assert!(trust::trust_now(&d, false).is_err(), "and none can be kept");
    let _ = std::fs::remove_dir_all(d);
}
