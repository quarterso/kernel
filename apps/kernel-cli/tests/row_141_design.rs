//! Row 141, architecture and detailed design by safety class, through the program: a pump of class C with a logger of class A
//! beside its motor. The document is held against the requirements, the classes and what the code really includes.

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;

const ITEMS: &str = "item,parent,class,purpose,interfaces,requirements,design,source,segregation\npump,,C,gives the dose,serial line,,,,\nmotor,pump,,turns the screw,speed in; logger for events,R1,\"ramp up, hold, ramp down; stop on a fault\",src/motor.c,\nlogger,pump,A,keeps events,text in,R2,,src/log,a fault of it cannot reach the motor: no call back and its own memory\n";
const REQS: &str = "id,text\nR1,the dose is right within 2 %\nR2,each event is kept\n";

#[test]
fn row_141_the_design_is_whole_for_its_class_and_says_what_the_code_does() {
    let p = Project::new("design141", &[
        ("items.csv", ITEMS),
        ("reqs.csv", REQS),
        ("src/motor.h", "void motor(void);\n"),
        ("src/motor.c", "#include <stdint.h>\n#include \"motor.h\"\n#include \"log/log.h\"\nvoid motor(void) { keep(\"on\"); }\n"),
        ("src/log/log.h", "void keep(const char *s);\n"),
        ("src/log/log.c", "#include \"log.h\"\n/*\n#include \"../motor.h\"\n*/\nvoid keep(const char *s) { (void)s; }\n"),
    ]);
    let ask = |more: &[&str]| p.cli(&[&["design-doc", "items.csv", "--requirements", "reqs.csv", "--repo", "."][..], more].concat());
    let (code, out) = ask(&["--out", "design.md"]);
    assert_eq!(code, 0, "{out}");
    let doc = p.read("design.md");
    for part in ["| motor | pump | C | turns the screw |", "| logger | pump | A | keeps events |", "## What uses what, from the code", "| motor | logger | src/motor.c |", "### motor (class C)", "ramp up, hold, ramp down; stop on a fault"] {
        assert!(doc.contains(part), "{part} is not in:\n{doc}");
    }
    assert!(!doc.contains("| logger | motor |"), "an include in a comment is none: {doc}");
    let changed = |file: &str, from: &str, to: &str, holds: &str| {
        let whole = p.read(file);
        assert!(whole.contains(from), "{from}");
        p.put(file, &whole.replace(from, to));
        let (code, out) = ask(&[]);
        assert!(code == 3 && out.contains(holds), "{holds}: {code} {out}");
        p.put(file, &whole);
    };
    // The logger of class A reaches into the motor of class C, and the design does not say so.
    changed("src/log/log.c", "/*\n#include \"../motor.h\"\n*/", "#include \"../motor.h\"", "interfaces do not name motor");
    changed("items.csv", "speed in; logger for events", "speed in", "interfaces do not name logger");
    changed("items.csv", "\"ramp up, hold, ramp down; stop on a fault\"", "", "no detailed design");
    changed("items.csv", "a fault of it cannot reach the motor: no call back and its own memory", "", "no segregation reason");
    changed("reqs.csv", "R2,each event is kept\n", "R2,each event is kept\nR3,it stops in 100 ms\n", "Requirement R3");
    // A header in a folder of its own that no item has: who it belongs to is not known. The same for what Rust uses.
    let motor = p.read("src/motor.c");
    p.put("include/hal.h", "void hal(void);\n");
    p.put("src/motor.c", &format!("#include \"hal.h\"\n{motor}"));
    let (code, out) = ask(&[]);
    assert!(code == 5 && out.contains("include/hal.h belongs to no item"), "{out}");
    p.put("src/motor.c", &motor);
    p.put("src/log/ring.rs", "use crate::motor;\n");
    let (code, out) = ask(&[]);
    assert!(code == 5 && out.contains("in Rust is not followed"), "{out}");
    std::fs::remove_file(p.root.join("src/log/ring.rs")).unwrap();
    p.put("src/alarm.c", "int alarm;\n");
    let (code, out) = ask(&[]);
    assert!(code == 3 && out.contains("Source file src/alarm.c"), "{out}");
}
