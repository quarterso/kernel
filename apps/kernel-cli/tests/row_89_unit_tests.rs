//! Row 89, unit tests of firmware logic on the host, through the program and the computer's own C compiler: a debounce that
//! needs three equal samples, tested by a program that counts as Unity does. No CMake is needed.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, tools};

const LOGIC: &str = "#include \"debounce.h\"\nint debounce(struct key *k, int raw)\n{\n    if (raw == k->last) { if (k->same < 3) k->same++; } else { k->last = raw; k->same = 1; }\n    if (k->same >= 3) k->state = raw;\n    return k->state;\n}\n";
const HEAD: &str = "struct key { int last, same, state; };\nint debounce(struct key *k, int raw);\n";
/// Two cases, reported in Unity's words. It always ends with 0, as a program does that forgets to return the count.
const TEST: &str = "#include <stdio.h>\n#include \"debounce.h\"\nstatic int bad;\nstatic void is(int line, const char *name, int want, int got) { if (want == got) printf(\"test_debounce.c:%d:%s:PASS\\n\", line, name); else { bad++; printf(\"test_debounce.c:%d:%s:FAIL: Expected %d Was %d\\n\", line, name, want, got); } }\nint main(void)\n{\n    struct key k = { 0, 0, 0 };\n    debounce(&k, 1); debounce(&k, 1);\n    is(9, \"two_are_not_enough\", 0, k.state);\n    debounce(&k, 1);\n    is(11, \"three_are\", 1, k.state);\n    printf(\"2 Tests %d Failures 0 Ignored\\n\", bad);\n    return 0;\n}\n";

#[test]
fn row_89_firmware_logic_is_built_and_tested_on_the_host() {
    if !tools(&[if cfg!(windows) { "gcc" } else { "cc" }]) {
        return;
    }
    // A failed assert ends a program by a signal. Windows has none: the older C library ends it with 3, the newer one as a crash.
    let fell: &[&str] = if cfg!(windows) { &["ended with 3", "crashed, and Windows ended it with 0xC0000409"] } else { &["signal"] };
    let p = Project::new("unit89", &[("src/debounce.c", LOGIC), ("inc/debounce.h", HEAD), ("test/test_debounce.c", TEST)]);
    let ask = || p.cli(&["unit-tests", "test", "--with", "src/debounce.c", "--include", "inc", "--seconds", "5"]);
    let (code, out) = ask();
    assert!(code == 2 && out.contains("trust"), "nothing runs before the person's yes: {out}");
    p.trust();
    let (code, out) = ask();
    assert!(code == 0 && out.contains("1 passed of 1"), "{out}");
    // Two samples are enough by mistake: the program ends with 0, and its count says that a case failed.
    p.put("src/debounce.c", &LOGIC.replace("k->same >= 3", "k->same >= 2"));
    let (code, out) = ask();
    assert!(code == 3 && out.contains("two_are_not_enough:FAIL: Expected 0 Was 1"), "{out}");
    p.put("src/debounce.c", LOGIC);
    p.put("test/test_debounce.c", &TEST.replace("0 Ignored", "1 Ignored"));
    assert_eq!(ask().0, 5, "a case that did not run is no pass");
    p.put("test/test_debounce.c", TEST);
    for (other, why) in [("#include <assert.h>\nint main(void) { assert(1 + 1 == 3); return 0; }\n", fell), ("int main(void) { for (;;) {} }\n", &["did not end in 5 s"][..]), ("int main(void) { return gone(); }\n", &["not built"][..]), ("int main(void) { return 4; }\n", &["ended with 4"][..])] {
        p.put("test/more_test.c", other);
        let (code, out) = ask();
        assert!(code == 3 && why.iter().any(|w| out.contains(w)) && out.contains("1 passed of 2"), "{why:?}: {out}");
    }
    p.put("test/more_test.c", "#include <stdio.h>\nint main(void) { puts(\"0 Tests 0 Failures 0 Ignored\"); return 0; }\n");
    let (code, out) = ask();
    assert!(code == 5 && out.contains("ran no case"), "{out}");
    p.put("test/more_test.c", "#include <stdio.h>\nint main(void) { puts(\"10 Tests 0 Failures 0 Ignored\"); return 0; }\n");
    assert_eq!(ask().0, 0);
    p.put("test/test_other.cpp", "int main() { return 1; }\n");
    let (code, out) = ask();
    assert!(code == 5 && out.contains("Test test_other.cpp"), "{out}");
    let (code, out) = p.cli(&["unit-tests", "inc", "--with", "src/debounce.c"]);
    assert!(code == 5 && out.contains("No test_*.c"), "{out}");
    // The yes was for this folder, and not for a file beside it.
    std::fs::write(p.base.join("other.c"), "int other;\n").unwrap();
    let (code, out) = p.cli(&["unit-tests", "test", "--with", "../other.c"]);
    assert!(code == 2 && out.contains("is outside of"), "{out}");
}
