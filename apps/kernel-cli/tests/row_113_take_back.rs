//! Row 113, put one change or all of them back, through the program on a real repository: two changes in one file, a file
//! that is new, one that is gone and one that is no text.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};

const FIRST: &str = "a\nb\nc\nd\ne\nf\ng\n";

fn plan(out: &str) -> String {
    out.rsplit("--yes ").next().unwrap().trim().to_string()
}

#[test]
fn row_113_one_change_goes_back_and_then_all_of_them() {
    let p = Project::new("back113", &[("m.c", FIRST), ("gone.c", "x\n"), ("dir/n.c", "n\n")]);
    std::fs::write(p.root.join("pic.bin"), [0u8, 1, 255]).unwrap();
    let git = |a: &[&str]| run("git", &[&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"][..], a].concat(), &p.root);
    git(&["init", "-q"]);
    // Git for Windows is set to change line ends, and this test holds bytes.
    git(&["config", "core.autocrlf", "false"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "a"]);
    assert!(p.cli(&["take-back"]).1.contains("Nothing is changed"));
    // Two changes: b is another line, and a line comes behind f.
    p.put("m.c", "a\nB\nc\nd\ne\nf\nnew\ng\n");
    p.put("fresh.c", "f\n");
    p.put("dir/n.c", "N\n");
    std::fs::remove_file(p.root.join("gone.c")).unwrap();
    std::fs::write(p.root.join("pic.bin"), [0u8, 2, 255]).unwrap();
    let (code, out) = p.cli(&["take-back"]);
    assert!(code == 0 && out.contains("change 1:") && out.contains("change 2:") && out.contains("fresh.c: new") && out.contains("pic.bin: changed, with no lines"), "{out}");
    // The plan changes nothing, and a yes needs the trust of the folder.
    let one = ["take-back", "--file", "m.c", "--change", "1"];
    let (code, out) = p.cli(&one);
    assert!(code == 0 && out.contains("-b") && !out.contains("+new") && p.read("m.c").contains('B'), "{out}");
    let id = plan(&out);
    let yes = |args: &[&str], id: &str| p.cli(&[args, &["--yes", id][..]].concat());
    let (code, out) = yes(&one, &id);
    assert!(code == 2 && out.contains("trust") && p.read("m.c").contains('B'), "{out}");
    p.trust();
    let (code, out) = yes(&one, &id);
    assert_eq!(code, 0, "{out}");
    assert_eq!(p.read("m.c"), "a\nb\nc\nd\ne\nf\nnew\ng\n", "only the first change went back");
    assert!(p.read("fresh.c") == "f\n" && p.read("dir/n.c") == "N\n", "nothing else moved");
    assert!(p.read(&format!(".git/kernel-taken-back/{id}/m.c")).contains('B'), "what stood there is kept");
    // A plan for what stood there before is refused.
    let (_, out) = p.cli(&["take-back", "--all"]);
    let old = plan(&out);
    p.put("m.c", "a\nb\nc\nd\ne\nf\nnew\nmore\ng\n");
    let (code, out) = yes(&["take-back", "--all"], &old);
    assert!(code == 2 && out.contains("a file changed since") && p.read("m.c").contains("more"), "{out}");
    let (_, out) = p.cli(&["take-back", "--all"]);
    let id = plan(&out);
    let (code, out) = yes(&["take-back", "--all"], &id);
    assert_eq!(code, 0, "{out}");
    assert!(p.read("m.c") == FIRST && p.read("gone.c") == "x\n" && p.read("dir/n.c") == "n\n" && !p.root.join("fresh.c").exists());
    assert_eq!(std::fs::read(p.root.join("pic.bin")).unwrap(), [0u8, 1, 255]);
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert_eq!(p.read(&format!(".git/kernel-taken-back/{id}/fresh.c")), "f\n");
    // What is made ready for a commit would stay there.
    p.put("m.c", "z\n");
    git(&["add", "m.c"]);
    let (code, out) = p.cli(&["take-back", "--file", "m.c"]);
    assert!(code == 2 && out.contains("made ready"), "{out}");
}
