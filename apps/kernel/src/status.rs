//! A project status report for a manager (row 143): `kernel-cli status-report --repo FOLDER --since YYYY-MM-DD
//! [--tests JUNIT.xml]... [--elf ELF] [--open ITEMS.csv] --out REPORT.md|REPORT.xlsx`.
//!
//! From git (read only): the commits since the date (by the date of the commit, not of the author), what is not committed and not pushed. From the test reports: passed,
//! failed, skipped. From the ELF: flash and RAM. ITEMS.csv: `id,title,owner,due,state` (state open or done). What is not
//! given is Not checked, so a report without tests is never green.

use std::path::Path;

use quarter_report::{Cell, Report, Table};

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet::{self, md};

pub const USAGE: &str = "kernel-cli status-report --repo FOLDER --since YYYY-MM-DD [--today YYYY-MM-DD] [--tests JUNIT.xml]... [--elf ELF] [--open ITEMS.csv] --out REPORT.md|REPORT.xlsx\n\n  ITEMS.csv  id,title,owner,due,state (open or done)\n\nExit 0 green, 3 a test failed or an item is late, 5 something is not in the report, 2 bad input.";

/// (tests, failed with errors, skipped) of the suites of a JUnit file, counted from its testcase elements.
pub(crate) fn junit(text: &str, name: &str) -> Result<(usize, usize, usize), String> {
    let bare = crate::deps::elements(text);
    let t = bare.trim_end();
    // The end must be the end of the element that the file begins with.
    let root = t.match_indices('<').map(|(i, _)| &t[i + 1..]).find(|r| !r.starts_with(['?', '!'])).map(|r| r.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>()).unwrap_or_default();
    let closed = t.ends_with(&format!("</{root}>")) || (t.ends_with("/>") && t.rfind('<').is_some_and(|i| t[i + 1..].starts_with(&root)));
    if !(root == "testsuites" || root == "testsuite") || !closed {
        return Err(format!("{name}: the <{root}> it begins with is not closed at the end: cut off, or not JUnit"));
    }
    if let Some(fault) = crate::deps::junit_fault(text) {
        return Err(format!("{name} {fault}"));
    }
    let cases = crate::deps::cases(text);
    let of = |o: crate::deps::Outcome| cases.iter().filter(|c| c.outcome == o).count();
    let (mut n, mut bad, skip) = (cases.len(), of(crate::deps::Outcome::Failed), of(crate::deps::Outcome::Skipped));
    let first = t.find(&format!("<{root}")).map_or("", |i| &t[i..i + t[i..].find('>').unwrap_or(0)]);
    let said = first.split(" tests=\"").nth(1).and_then(|v| v.split('"').next()).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    if said > n {
        return Err(format!("{name}: it says {said} tests and holds {n}: cut off"));
    }
    // A suite that says it failed outside of its test cases (a set-up that crashed) is a failure too.
    for key in [" failures=\"", " errors=\""] {
        for part in t.split(key).skip(1) {
            let said: usize = part.split('"').next().and_then(|v| v.parse().ok()).ok_or_else(|| format!("{name}: a count of failures is not a number"))?;
            if said > bad {
                bad = said;
                n = n.max(bad + skip);
            }
        }
    }
    Ok((n, bad, skip))
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "since", "today", "tests", "elf", "open", "out"], &[], USAGE)?;
    o.files(0, USAGE)?;
    let root = Path::new(o.need("repo", USAGE)?);
    let date = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| format!("\"{s}\" is not YYYY-MM-DD"));
    let since = date(o.need("since", USAGE)?)?;
    let today = match o.one("today")? {
        Some(t) => date(t)?,
        None => chrono::Utc::now().date_naive(),
    };
    let out_path = o.need("out", USAGE)?;
    let kind = if out_path.ends_with(".xlsx") {
        "xlsx"
    } else if out_path.ends_with(".md") {
        "md"
    } else {
        return Err("--out ends in .md or .xlsx".into());
    };
    let git = quarter_engine::git::reads(root);
    // The day on which a commit was made as it is now: work that was rebased keeps the author's older date.
    // The date of each commit is read and held here: git's own reading of a bare date takes the time of day of now.
    let log = git.text(&["log", "--date=short", "--format=%cd%x09%h%x09%an%x09%s", "-n", "5000", "--"]).map_err(|e| format!("{}: git cannot list the commits: {e}", root.display()))?;
    let commits: Vec<Vec<String>> = log.lines().map(|l| l.splitn(4, '\t').map(str::to_string).collect::<Vec<_>>()).filter(|c| c.len() == 4 && date(&c[0]).is_ok_and(|d| d >= since)).collect();
    let dirty = git.text(&["status", "--porcelain", "--untracked-files=all"]).map_err(|e| format!("git cannot tell what is changed: {e}"))?.lines().count();
    let mut lines = vec![];
    if log.lines().count() >= 5000 {
        lines.push(Line::open("Commits", "only the newest 5000 commits were read"));
    }
    let line = |what: &str, found: String, ok: bool| Line::new(verdict(what, None, found, None, None, "", answer(ok)), "");
    let mut facts = vec![("period".to_string(), format!("{since} to {today}")), ("commits".to_string(), commits.len().to_string()), ("files not committed".to_string(), dirty.to_string())];
    match git.text(&["rev-list", "--count", "@{upstream}..HEAD"]) {
        Ok(n) => facts.push(("commits not pushed".into(), n.trim().to_string())),
        Err(_) => facts.push(("commits not pushed".into(), "not known: no upstream branch".into())),
    }
    let files = o.many("tests");
    if files.is_empty() {
        lines.push(Line::open("Tests", "no test report was given"));
    }
    for f in files {
        let name = field::name_of(f);
        match junit(&field::read_text(f)?, &name) {
            Ok((0, _, _)) => lines.push(Line::open(&format!("Tests of {name}"), "no test case in it")),
            Ok((n, bad, skip)) => {
                lines.push(line(&format!("Tests of {name}"), format!("{} passed, {bad} failed, {skip} skipped of {n}", n.saturating_sub(bad + skip)), bad == 0));
                if skip > 0 {
                    lines.push(Line::open(&format!("Skipped tests of {name}"), format!("{skip} were not run")));
                }
            }
            Err(e) => lines.push(Line::open(&format!("Tests of {name}"), e)),
        }
    }
    match o.one("elf")? {
        Some(p) => {
            let u = quarter_elf_size::total(&quarter_elf_size::Elf::open(Path::new(p))?);
            facts.push(("flash used".into(), format!("{} B", u.flash)));
            facts.push(("RAM used".into(), format!("{} B", u.ram)));
        }
        None => lines.push(Line::open("Size", "no --elf")),
    }
    let mut items: Vec<Vec<String>> = vec![];
    match o.one("open")? {
        None => lines.push(Line::open("Open items", "no --open file")),
        Some(p) => {
            let t = sheet::read(p, &["id", "title", "owner", "due", "state"], &[])?;
            for r in &t.rows {
                let g = |c: &str| t.get(r, c).to_string();
                let what = format!("Item {}", g("id"));
                match g("state").as_str() {
                    "done" => continue,
                    "open" => {}
                    s => {
                        lines.push(Line::open(&what, format!("the state \"{s}\" is not open or done")));
                        continue;
                    }
                }
                match date(&g("due")) {
                    Err(_) => lines.push(Line::open(&what, "no due date")),
                    Ok(d) if d < today => lines.push(line(&what, format!("late, due {d}: {} ({})", g("title"), g("owner")), false)),
                    Ok(_) => {}
                }
                items.push(vec![g("id"), g("title"), g("owner"), g("due")]);
            }
            facts.push(("open items".into(), items.len().to_string()));
        }
    }
    if lines.is_empty() {
        lines.push(line("Status", "nothing failed and nothing is late".into(), true));
    }
    let out = Out { title: "Project status report".into(), head: vec![], facts, lines, notes: vec![], differs: false };
    let (text, code) = field::finish(&out, false);
    let commit_head = ["date", "commit", "author", "subject"];
    let item_head = ["id", "title", "owner", "due"];
    let bytes = if kind == "md" {
        let table = |head: &[&str], rows: &[Vec<String>]| {
            let mut t = format!("| {} |\n|{}\n", head.join(" | "), "---|".repeat(head.len()));
            for r in rows {
                t += &format!("| {} |\n", r.iter().map(|c| md(c)).collect::<Vec<_>>().join(" | "));
            }
            t
        };
        let mut d = format!("# Project status, {since} to {today}\n\n## Summary\n\n");
        for (k, v) in &out.facts {
            d += &format!("- {k}: {v}\n");
        }
        d += "\n## Checks\n\n";
        for l in &out.lines {
            d += &format!("- {}: {}{}{}\n", l.v.answer.word(), md(&l.v.what), if l.v.found.is_empty() { "" } else { ": " }, md(if l.v.found.is_empty() { &l.note } else { &l.v.found }));
        }
        d += &format!("\n## Open items\n\n{}\n## Commits\n\n{}", table(&item_head, &items), table(&commit_head, &commits));
        d.into_bytes()
    } else {
        let sheet_of = |title: &str, head: &[&str], rows: &[Vec<String>]| Table { title: title.into(), head: head.iter().map(|s| (*s).to_string()).collect(), rows: rows.iter().map(|r| r.iter().map(|c| Cell::Text(c.clone())).collect()).collect() };
        let facts: Vec<Vec<String>> = out.facts.iter().map(|(k, v)| vec![k.clone(), v.clone()]).collect();
        let parts = vec![sheet_of("Summary", &["what", "value"], &facts), sheet_of("Open items", &item_head, &items), sheet_of("Commits", &commit_head, &commits)];
        let rep = Report { title: "Project status report".into(), date: today.to_string(), verdicts: out.lines.iter().map(|l| l.v.clone()).collect(), parts: parts.into_iter().map(quarter_report::Part::Table).collect(), ..Report::default() };
        quarter_report::book::book(&rep)?
    };
    sheet::write_new(Path::new(out_path), &bytes)?;
    Ok((format!("{text}The report is in {out_path}.\n"), code))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test ran, one is disabled and one could not start: 1 passed, none failed, 2 skipped, of 3.
    #[test]
    fn a_disabled_test_is_counted_as_skipped() {
        let xml = "<testsuite name=\"(empty)\">\n\t<testcase name=\"off\" status=\"disabled\">\n\t\t<system-out>Disabled</system-out>\n\t</testcase>\n\t<testcase name=\"ran\" status=\"run\">\n\t</testcase>\n\t<testcase name=\"nr\" status=\"notrun\"/>\n</testsuite>\n";
        assert_eq!(junit(xml, "a.xml"), Ok((3, 0, 2)));
    }

    #[test]
    fn a_status_of_fail_in_the_tag_is_counted_as_failed() {
        let xml = "<testsuite><testcase name=\"f\" status=\"fail\"/><testcase name=\"g\" status=\"failed\"></testcase><testcase name=\"s\" status=\"skipped\"/><testcase name=\"p\"/></testsuite>";
        assert_eq!(junit(xml, "a.xml"), Ok((4, 2, 1)));
    }

    /// A name may hold a > in quotes. Cut there, the first test lost its status and passed. Of 4 tests, one failed, one is off and
    /// two passed.
    #[test]
    fn a_sign_in_a_name_does_not_end_the_tag() {
        let xml = "<testsuite tests=\"4\"><testcase name=\"temp > 85\" status=\"fail\"></testcase><testcase name=\"temp > 125\" status=\"disabled\"></testcase><testcase name=\"temp > 0\"/><testcase name=\"p\"/></testsuite>";
        assert_eq!(junit(xml, "a.xml"), Ok((4, 1, 1)));
    }

    #[test]
    fn a_ctest_pass_whose_library_counted_a_failure_is_failed() {
        let case = |n: &str, out: &str| format!("<testcase name=\"{n}\" classname=\"{n}\" status=\"run\"><system-out>{out}\n</system-out></testcase>\n");
        let xml = format!("<testsuite tests=\"3\" failures=\"0\">{}{}{}</testsuite>\n", case("a", "1 Tests 1 Failures 0 Ignored"), case("b", "1 Tests 0 Failures 1 Ignored"), case("c", "1 Tests 0 Failures 0 Ignored"));
        assert_eq!(junit(&xml, "a.xml"), Ok((3, 1, 1)));
    }

    #[test]
    fn what_a_test_printed_is_not_counted() {
        let xml = "<testsuite><testcase name=\"a\"><system-out><![CDATA[<error> sensor timeout]]></system-out></testcase></testsuite>";
        assert_eq!(junit(xml, "a.xml"), Ok((1, 0, 0)));
        assert!(junit("<testsuite><testcase name=\"a\"><system-out><![CDATA[x</system-out></testcase></testsuite>", "a.xml").is_err());
    }

    /// A repository of its own, and the report on it as text. Each step is a day for the author, one for the commit, and the
    /// words of Git.
    fn report_on(tag: &str, files: &[&str], steps: &[(&str, &str, &[&str])], since: &str) -> String {
        let d = std::env::temp_dir().join(format!("kernel-status-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("r")).unwrap();
        for (author, commit, args) in steps {
            let ok = std::process::Command::new("git").current_dir(d.join("r")).env("GIT_AUTHOR_DATE", format!("{author}T12:00:00Z")).env("GIT_COMMITTER_DATE", format!("{commit}T12:00:00Z")).args(["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]).args(*args).status().unwrap().success();
            assert!(ok, "{args:?}");
        }
        for f in files {
            let p = d.join("r").join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        let at = |f: &str| d.join(f).to_string_lossy().into_owned();
        let args = ["--repo", &at("r"), "--since", since, "--today", "2026-12-24", "--out", &at("s.md")].map(str::to_string);
        let (_, err, code) = cli(&args);
        assert_ne!(code, 2, "{err}");
        let text = std::fs::read_to_string(d.join("s.md")).unwrap();
        std::fs::remove_dir_all(d).unwrap();
        text
    }

    #[test]
    fn each_file_of_a_new_folder_is_counted() {
        let steps: [(&str, &str, &[&str]); 2] = [("2026-12-01", "2026-12-01", &["init", "-q"]), ("2026-12-01", "2026-12-01", &["commit", "-q", "--allow-empty", "-m", "one"])];
        let text = report_on("folder", &["new/a.c", "new/b.c", "new/deep/c.c"], &steps, "2026-12-01");
        assert!(text.contains("- files not committed: 3"), "{text}");
    }

    /// Written on 1 December and rebased on the 20th: it came into the line on the 20th.
    #[test]
    fn a_rebased_commit_stands_on_the_day_it_was_committed() {
        let steps: [(&str, &str, &[&str]); 2] = [("2026-12-01", "2026-12-01", &["init", "-q"]), ("2026-12-01", "2026-12-20", &["commit", "-q", "--allow-empty", "-m", "pump loop"])];
        let text = report_on("rebased", &[], &steps, "2026-12-15");
        assert!(text.contains("- commits: 1") && text.contains("| 2026-12-20 |") && text.contains("pump loop"), "{text}");
    }
}
