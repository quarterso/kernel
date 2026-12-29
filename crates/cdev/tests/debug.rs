//! Real programs under each real debugger that is installed.

mod common;

use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use common::{Folder, cc, compile, has, line_of, needs};
use quarter_cdev::debug::{
    Adapter, BEFORE_UNKNOWN, Breakpoint, DebugEvent, DebugRequest, Debugger, Instruction,
    MEMORY_HINT, MOST_BYTES, MOST_INSTRUCTIONS, NO_SOURCE, SOURCE_ELSEWHERE, StackFrame, Variable,
    adapters,
};
use quarter_cdev::picture::{Area, Pointer, draw};

const WAIT: Duration = Duration::from_secs(60);

struct Run {
    debugger: Debugger,
    events: Receiver<DebugEvent>,
    folder: Folder,
    printed: String,
}

impl Run {
    fn new(
        adapter: Adapter,
        source: &str,
        stdin: &str,
        entry: bool,
        breakpoints: impl Fn(&Folder) -> Vec<Breakpoint>,
    ) -> Run {
        let folder = Folder::new();
        let program = compile(&folder, source, cc(), &["-g"]);
        let request = DebugRequest {
            program,
            args: vec!["two words".into()],
            stdin: stdin.into(),
            cwd: folder.0.clone(),
            env: vec![("CDEV_MARK".into(), "it's = set".into())],
            stop_at_entry: entry,
        };
        let (send, events) = mpsc::channel();
        let debugger = Debugger::launch_with(adapter, &request, &breakpoints(&folder), move |e| {
            let _ = send.send(e);
        })
        .unwrap();
        Run {
            debugger,
            events,
            folder,
            printed: String::new(),
        }
    }

    fn next(&mut self) -> DebugEvent {
        loop {
            match self.events.recv_timeout(WAIT).expect("an event") {
                DebugEvent::Output { category, text } => {
                    if category != "console" || text.starts_with("log ") {
                        self.printed.push_str(&text);
                    }
                }
                DebugEvent::Continued => {}
                other => return other,
            }
        }
    }

    fn stop(&mut self) -> (String, u32) {
        match self.next() {
            DebugEvent::Stopped {
                reason, path, line, ..
            } => {
                assert!(path.starts_with(&self.folder.0), "{}", path.display());
                (reason, line)
            }
            other => panic!("expected a stop, got {other:?}\n{}", self.printed),
        }
    }

    fn locals(&self) -> (StackFrame, Vec<Variable>) {
        let frame = self.debugger.stack().remove(0);
        let scopes = self.debugger.scopes(frame.id);
        let wanted = scopes
            .iter()
            .filter(|s| s.name != "Registers" && s.name != "Globals");
        (
            frame,
            wanted
                .flat_map(|s| self.debugger.variables(s.reference))
                .collect(),
        )
    }
}

fn each(test: impl Fn(Adapter)) {
    if !needs(&[cc()]) {
        return;
    }
    let found = adapters(&std::env::temp_dir());
    if found.is_empty() {
        println!("skipped: no debugger installed here");
    }
    for adapter in found {
        println!("with {adapter:?}");
        test(adapter);
    }
}

fn at(folder: &Folder, source: &str, text: &str) -> Breakpoint {
    Breakpoint {
        path: folder.0.join(source),
        line: line_of(source, text),
        ..Breakpoint::default()
    }
}

fn find<'a>(all: &'a [Variable], name: &str) -> &'a Variable {
    all.iter()
        .find(|v| v.name == name)
        .unwrap_or_else(|| panic!("{name} is not in {all:#?}"))
}

#[test]
fn a_list_at_a_breakpoint() {
    each(|adapter| {
        // gdb on Windows has no way to give the program its input, so there the stop is one step earlier.
        let typed = !cfg!(windows);
        let here = if typed { "stop here" } else { "if (fgets(" };
        let mut run = Run::new(adapter, "list.c", "typed\n", false, |f| {
            vec![at(f, "list.c", here)]
        });
        assert_eq!(
            run.stop(),
            ("breakpoint".to_string(), line_of("list.c", here))
        );
        let (frame, locals) = run.locals();
        assert!(frame.function == "main" && frame.yours);

        let nums = find(&locals, "nums");
        let elements = run.debugger.variables(nums.reference);
        assert_eq!(
            elements
                .iter()
                .map(|e| (e.name.as_str(), e.value.as_str()))
                .collect::<Vec<_>>(),
            [("[0]", "1"), ("[1]", "2"), ("[2]", "3"), ("[3]", "4")]
        );
        assert_eq!(elements[2].address, Some(nums.address.unwrap() + 8));
        assert_eq!(find(&locals, "mid").points_to, elements[2].address);
        let pos = find(&locals, "pos");
        assert_eq!(run.debugger.variables(pos.reference)[1].value, "4");
        assert_eq!(
            run.debugger
                .evaluate("head->next->value + 10", frame.id)
                .unwrap()
                .value,
            "11"
        );
        assert_eq!(
            run.debugger.read_memory(nums.address.unwrap(), 8).unwrap(),
            [1, 0, 0, 0, 2, 0, 0, 0]
        );
        assert!(run.debugger.read_memory(8, 4).is_err());
        assert!(run.debugger.evaluate("nothing_here", frame.id).is_err());

        let start = Instant::now();
        let picture = draw(&run.debugger, frame.id);
        println!(
            "{adapter:?} drew {} boxes in {:?}\n{:#?}",
            picture.nodes.len(),
            start.elapsed(),
            picture.notes
        );
        let node = |title: &str| {
            picture
                .nodes
                .iter()
                .find(|n| n.title == title)
                .unwrap_or_else(|| panic!("no {title}: {picture:#?}"))
        };
        let head = node("Node *head");
        let (mut at, mut values) = (head.fields[0].points_to, vec![]);
        while let Some(id) = at {
            let n = &picture.nodes[id];
            assert_eq!((n.id, n.place), (id, Area::Heap));
            values.push(n.fields[0].value.clone());
            at = n.fields[1].points_to;
        }
        assert_eq!(values, ["2", "1", "0"]);
        assert_eq!(node("Node *none").fields[0].pointer, Pointer::Null);
        assert_eq!(node("int *far").fields[0].pointer, Pointer::Dangling);
        assert_eq!(node("int *late").fields[0].pointer, Pointer::Dangling);
        let mid = &node("int *mid").fields[0];
        assert_eq!(
            (mid.points_to, mid.points_to_field),
            (Some(node("int nums[4]").id), Some(2))
        );
        let total = &picture.nodes[node("int *global").fields[0].points_to.unwrap()];
        assert_eq!(
            (total.place, total.fields[0].value.as_str()),
            (Area::Static, "7")
        );
        let word = &picture.nodes[node("const char *word").fields[0].points_to.unwrap()];
        assert_eq!(
            (word.place, word.fields[0].value.as_str()),
            (Area::Static, "\"hello\"")
        );
        let many = &picture.nodes[node("int *many").fields[0].points_to.unwrap()];
        assert_eq!(
            (many.place, many.fields[0].value.as_str()),
            (Area::Heap, "0")
        );
        if cfg!(target_os = "linux") {
            assert_eq!(
                (
                    many.fields.len(),
                    many.fields[3].value.as_str(),
                    many.fields[3].spare
                ),
                (10, "9", false)
            );
            let names = &picture.nodes[node("char **names").fields[0].points_to.unwrap()];
            assert_eq!(
                picture.nodes[names.fields[0].points_to.unwrap()].fields[0].value,
                "\"ada\""
            );
            assert_eq!(
                node("int *gone").fields[0].pointer,
                Pointer::Dangling,
                "{:?}",
                picture.notes
            );
        }
        assert!(
            picture
                .notes
                .iter()
                .any(|n| n == "`head` starts a linked list of 3 nodes, joined by `next`."),
            "{:?}",
            picture.notes
        );

        run.debugger.go().unwrap();
        assert_eq!(run.next(), DebugEvent::Exited(3));
        assert_eq!(run.next(), DebugEvent::Ended);
        assert!(
            run.printed.contains("[it's = set] [yes]"),
            "{:?}",
            run.printed
        );
        assert!(
            run.printed.contains("got typed") == typed && run.printed.contains("two words"),
            "{:?}",
            run.printed
        );
        assert!(run.debugger.go().is_err() || run.debugger.stack().is_empty());
    });
}

#[test]
fn stepping_changing_and_running_to_a_line() {
    each(|adapter| {
        let line = |text: &str| line_of("list.c", text);
        let mut run = Run::new(adapter, "list.c", "", true, |_| vec![]);
        let (reason, first) = run.stop();
        assert!(
            reason == "entry" && first >= line("int main") && first <= line("Node *none"),
            "{reason} {first}"
        );

        let path = run.folder.0.join("list.c");
        run.debugger.run_to(&path, line("sum += many[i]")).unwrap();
        assert_eq!(run.stop().1, line("sum += many[i]"));
        let (frame, locals) = run.locals();
        assert!(!find(&locals, "sum").changed);
        let many = run.debugger.evaluate("many[0]", frame.id).unwrap();
        assert_eq!(many.value, "0");

        // run_to leaves no breakpoint behind, so only this one stops it.
        let mut when = at(&run.folder, "list.c", "many[i] = i * i");
        when.condition = Some("i == 4".into());
        let mut log = at(&run.folder, "list.c", "sum += many[i]");
        log.log = Some("log {i}".into());
        let nowhere = Breakpoint {
            line: 9999,
            ..when.clone()
        };
        assert_eq!(
            run.debugger.set_breakpoints(&path, &[when, log, nowhere]),
            [true, true, false]
        );
        run.debugger.go().unwrap();
        assert_eq!(
            run.stop(),
            ("breakpoint".to_string(), line("many[i] = i * i"))
        );
        let (frame, locals) = run.locals();
        let sum = find(&locals, "sum");
        assert_eq!((sum.value.as_str(), sum.changed), ("14", true));
        assert_eq!(run.debugger.evaluate("i", frame.id).unwrap().value, "4");
        assert!(run.printed.contains("log 3"), "{:?}", run.printed);

        // Setting a local and an element of an array.
        let scope = run
            .debugger
            .scopes(frame.id)
            .into_iter()
            .find(|s| s.name == "Locals")
            .unwrap();
        run.debugger.variables(scope.reference);
        assert_eq!(
            run.debugger
                .set_variable(scope.reference, "sum", "100")
                .unwrap(),
            "100"
        );
        let nums = find(&locals, "nums").reference;
        run.debugger.variables(nums);
        run.debugger.set_variable(nums, "[2]", "50").unwrap();
        assert_eq!(
            run.debugger
                .evaluate("sum + nums[2]", frame.id)
                .unwrap()
                .value,
            "150"
        );

        assert_eq!(
            run.debugger
                .set_breakpoints(&path, &[at(&run.folder, "list.c", "head = push(head, i)")]),
            [true]
        );
        run.debugger.go().unwrap();
        run.stop();
        assert_eq!(run.debugger.set_breakpoints(&path, &[]), Vec::<bool>::new());
        run.debugger.step_in().unwrap();
        let (reason, at) = run.stop();
        assert!(
            reason == "step" && at >= line("static Node *push") && at <= line("n->value = value"),
            "{reason} {at}"
        );
        let stack = run.debugger.stack();
        assert_eq!(
            (stack[0].function.as_str(), stack[1].function.as_str()),
            ("push", "main")
        );
        run.debugger.step_over().unwrap();
        assert!(run.stop().1 > at);
        run.debugger.step_out().unwrap();
        run.stop();
        assert_eq!(run.debugger.stack()[0].function, "main");
        run.debugger.go().unwrap();
        assert_eq!(run.next(), DebugEvent::Exited(3));
    });
}

#[test]
fn a_crash_stops_on_the_persons_line() {
    each(|adapter| {
        let mut run = Run::new(adapter, "crash.c", "", false, |_| vec![]);
        assert_eq!(
            run.stop(),
            ("SIGSEGV".to_string(), line_of("crash.c", "strlen("))
        );
    });
}

#[test]
fn pause_and_drop_leave_nothing_running() {
    each(|adapter| {
        for pause in [true, false] {
            let mut run = Run::new(adapter, "forever.c", "", false, |_| vec![]);
            if pause {
                while !matches!(run.events.recv_timeout(WAIT).unwrap(), DebugEvent::Output { text, .. } if text.contains("up"))
                {
                }
                std::thread::sleep(Duration::from_millis(200));
                run.debugger.pause().unwrap();
                let (reason, _) = run.stop();
                assert_eq!(reason, "pause");
                assert!(run.debugger.stack()[0].yours);
                assert!(!find(&run.locals().1, "turns").value.is_empty());
            }
            let program = run.folder.0.join("forever");
            let start = Instant::now();
            drop(run.debugger);
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "{:?}",
                start.elapsed()
            );
            if has("pgrep") {
                std::thread::sleep(Duration::from_millis(300));
                let left = std::process::Command::new("pgrep")
                    .arg("-af")
                    .arg(&program)
                    .output()
                    .unwrap();
                assert!(
                    left.stdout.is_empty(),
                    "{adapter:?}: {}",
                    String::from_utf8_lossy(&left.stdout)
                );
            }
        }
    });
}

#[test]
fn a_missing_program_is_told_in_words() {
    let request = DebugRequest {
        program: "/no/such/program".into(),
        cwd: "/".into(),
        ..DebugRequest::default()
    };
    let Err(error) = Debugger::launch(&request, &[], |_| {}) else {
        panic!("it cannot start")
    };
    assert!(
        error.contains("Build the program first") || error.contains("No debugger"),
        "{error}"
    );
}

#[test]
fn a_stop_is_looked_at_as_a_whole() {
    use std::collections::HashSet;
    each(|adapter| {
        if adapter != Adapter::Gdb || cfg!(windows) {
            return;
        }
        let mut run = Run::new(adapter, "list.c", "typed\n", false, |f| vec![at(f, "list.c", "n->next = head")]);
        run.stop();
        let l = quarter_cdev::look::look(&run.debugger, None, &HashSet::new(), &["value + 1".into(), "nothing".into()]);
        assert_eq!((l.frames[l.frame].function.as_str(), l.frames[l.frame + 1].function.as_str()), ("push", "main"));
        let names: Vec<&str> = l.rows.iter().map(|r| r.name.as_str()).collect();
        assert!(names.contains(&"head") && names.contains(&"value") && names.contains(&"n"), "{names:?}");
        assert_eq!((l.plain["value"].as_str(), l.watches[0].1.as_ref().unwrap().value.as_str(), l.watches[1].1.is_err()), ("0", "1", true));
        // The caller, with a list opened two steps deep.
        let key = |r: &quarter_cdev::look::Look, n: &str| r.rows.iter().find(|r| r.name == n).unwrap().key.clone();
        let m = quarter_cdev::look::look(&run.debugger, Some(l.frame + 1), &HashSet::new(), &[]);
        let turned = HashSet::from([key(&m, "nums"), key(&m, "pos")]);
        let m = quarter_cdev::look::look(&run.debugger, Some(l.frame + 1), &turned, &[]);
        let i = m.rows.iter().position(|r| r.name == "nums").unwrap();
        assert!(m.rows[i].open && m.rows[i + 1].depth == m.rows[i].depth + 1 && m.rows[i + 3].value == "3", "{:#?}", m.rows);
        // A part can be set by its row.
        let r = &m.rows[i + 3];
        assert_eq!(run.debugger.set_variable(r.of, &r.name, "30").unwrap(), "30");
    });
}

// ---------- machine code: Kernel's field job 47

/// Machine code is proven with gdb on Linux, against binutils' objdump. The ways of lldb-dap and CodeLLDB are written but were
/// never run, so they are not tried here.
fn machine_here(adapter: Adapter) -> bool {
    if adapter != Adapter::Gdb || !cfg!(target_os = "linux") {
        println!("skipped for {adapter:?}: machine code is proven with gdb on Linux only so far");
        return false;
    }
    needs(&["objdump"])
}

/// What objdump says of a program, apart from any debugger: each instruction with its address in the file, its bytes and its
/// text, and where each function begins.
struct Dump {
    rows: Vec<(u64, Vec<u8>, String)>,
    functions: Vec<(String, u64)>,
}

impl Dump {
    fn of(program: &Path) -> Dump {
        let out = Command::new("objdump").arg("-d").arg(program).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let mut d = Dump { rows: vec![], functions: vec![] };
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            // "0000000000001139 <twice>:"
            if let Some((address, name)) = line.strip_suffix(">:").and_then(|l| l.split_once(" <")) {
                if let Ok(a) = u64::from_str_radix(address.trim(), 16) {
                    d.functions.push((name.to_string(), a));
                }
                continue;
            }
            // "    1139:\t55                   \tpush   %rbp". A long one goes on in a line of bytes alone.
            let Some((address, rest)) = line.split_once(":\t") else { continue };
            let Ok(address) = u64::from_str_radix(address.trim(), 16) else { continue };
            let (bytes, text) = rest.split_once('\t').unwrap_or((rest, ""));
            let bytes: Vec<u8> = bytes.split_whitespace().filter_map(|b| u8::from_str_radix(b, 16).ok()).collect();
            match d.rows.last_mut() {
                Some(last) if text.trim().is_empty() => last.1.extend(bytes),
                _ => d.rows.push((address, bytes, text.trim().to_string())),
            }
        }
        d
    }

    fn function(&self, name: &str) -> u64 {
        self.functions.iter().find(|f| f.0 == name).unwrap_or_else(|| panic!("objdump has no {name}: {:?}", self.functions)).1
    }

    /// Where the function after this one begins.
    fn end_of(&self, name: &str) -> u64 {
        let start = self.function(name);
        self.functions.iter().map(|f| f.1).filter(|a| *a > start).min().unwrap_or(u64::MAX)
    }

    /// The instruction that begins at this address of the running program, which is loaded `bias` higher than its file says.
    fn at(&self, address: u64, bias: u64) -> &(u64, Vec<u8>, String) {
        self.rows.iter().find(|r| r.0.wrapping_add(bias) == address).unwrap_or_else(|| panic!("objdump has no instruction that begins at {address:#x}"))
    }
}

/// An instruction as both write it: one space between its words, and no comment or name behind it.
fn plain(text: &str) -> String {
    let text = text.split(" #").next().unwrap_or(text);
    let text = text.split(" <").next().unwrap_or(text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// gdb and objdump write the same instruction. A jump or a call names its target, which gdb gives where the program is loaded.
fn same_instruction(gdb: &str, objdump: &str, bias: u64) -> bool {
    let (g, o) = (plain(gdb), plain(objdump));
    let target = |s: &str| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok();
    g == o
        || match (g.split_once(' '), o.split_once(' ')) {
            (Some((gm, ga)), Some((om, oa))) => gm == om && matches!((target(ga), target(oa)), (Some(a), Some(b)) if a == b.wrapping_add(bias)),
            _ => false,
        }
}

/// How much higher than in its file the program is loaded. A position independent program goes where the system puts it.
fn bias(run: &Run, dump: &Dump) -> u64 {
    let frame = run.debugger.stack().remove(0);
    let main = run.debugger.evaluate("&main", frame.id).unwrap().points_to.expect("the address of main");
    main.wrapping_sub(dump.function("main"))
}

fn pc(run: &Run) -> u64 {
    run.debugger.stack()[0].instruction_pointer.expect("gdb says where the program stands")
}

/// Job 47. At a breakpoint the machine code around the program counter is read. The instruction there is in the list, marked,
/// with the line of the breakpoint, and some come before it and some after. Each one of main is the instruction that objdump
/// reads at that address, with the same bytes and the same text: objdump reads the file, and not the program under gdb.
#[test]
fn machine_code_at_a_breakpoint_is_what_objdump_reads() {
    each(|adapter| {
        if !machine_here(adapter) {
            return;
        }
        let line = line_of("machine.c", "straight line");
        let mut run = Run::new(adapter, "machine.c", "", false, |f| vec![at(f, "machine.c", "straight line")]);
        assert_eq!(run.stop(), ("breakpoint".to_string(), line));
        let can = run.debugger.can();
        assert!(can.disassemble && can.step_instruction && can.instruction_breakpoints, "{can:?}");
        let frame = run.debugger.stack().remove(0);
        let here = frame.instruction_pointer.expect("gdb says where the program stands");
        assert_eq!(run.debugger.evaluate("$pc", frame.id).unwrap().points_to, Some(here));
        let shown = run.debugger.disassemble(here, 12, 12).unwrap();
        let at = shown.at.expect("the instruction at the program counter is in the list");
        let now = &shown.instructions[at];
        assert_eq!((now.address, now.line, now.path.file_name().and_then(|n| n.to_str())), (here, line, Some("machine.c")), "{now:?}");
        assert!(now.path.is_file(), "{}", now.path.display());
        assert!(at >= 3 && shown.instructions.len() == at + 12, "{} instructions, the program counter at {at}", shown.instructions.len());
        assert_ne!(shown.instructions[at - 1].line, line, "the breakpoint is on the first instruction of its line");
        assert_eq!(shown.note(), None, "this code has its source");
        let dump = Dump::of(&run.folder.0.join("machine"));
        let bias = bias(&run, &dump);
        let (main, end) = (dump.function("main").wrapping_add(bias), dump.end_of("main").wrapping_add(bias));
        let mut compared = 0;
        for i in shown.instructions.iter().filter(|i| (main..end).contains(&i.address)) {
            let want = dump.at(i.address, bias);
            assert_eq!(i.bytes, want.1, "the bytes at {:#x}", i.address);
            assert!(same_instruction(&i.text, &want.2, bias), "at {:#x} gdb says {:?} and objdump {:?}", i.address, i.text, want.2);
            let into = i.address - main;
            assert_eq!(i.symbol, if into == 0 { "main".to_string() } else { format!("main+{into}") });
            compared += 1;
        }
        assert!(compared >= 15, "only {compared} instructions of main were compared");
        run.debugger.go().unwrap();
        assert_eq!(run.next(), DebugEvent::Exited(0));
    });
}

/// Job 47. One instruction at a time: each step moves the program counter by the length of the instruction that was there, as
/// objdump reads it, and `$pc` says the same. The line stays until its last instruction is done, then the next line begins.
#[test]
fn one_instruction_at_a_time() {
    each(|adapter| {
        if !machine_here(adapter) {
            return;
        }
        let line = |text: &str| line_of("machine.c", text);
        let mut run = Run::new(adapter, "machine.c", "", false, |f| vec![at(f, "machine.c", "straight line")]);
        assert_eq!(run.stop().1, line("straight line"));
        let dump = Dump::of(&run.folder.0.join("machine"));
        let bias = bias(&run, &dump);
        let mut steps = 0;
        loop {
            let was = pc(&run);
            let length = dump.at(was, bias).1.len() as u64;
            let shown = run.debugger.disassemble(was, 0, 1).unwrap();
            assert_eq!((shown.at, shown.instructions[0].bytes.len() as u64), (Some(0), length));
            run.debugger.step_over_instruction().unwrap();
            let (reason, now) = run.stop();
            steps += 1;
            let frame = run.debugger.stack().remove(0);
            assert_eq!((reason.as_str(), frame.instruction_pointer), ("step", Some(was + length)), "step {steps}");
            assert_eq!(run.debugger.evaluate("$pc", frame.id).unwrap().points_to, Some(was + length));
            if now != line("straight line") {
                assert_eq!(now, line("a call"), "after {steps} instructions");
                break;
            }
            assert!(steps < 30, "the line never changed");
        }
        assert!(steps >= 3, "a line of arithmetic took only {steps} instructions");
        run.debugger.go().unwrap();
        assert_eq!(run.next(), DebugEvent::Exited(0));
    });
}

/// Job 47. At a call a step into one instruction lands on the first instruction of the function called, where objdump says it
/// begins. Out again, the program stands right after the call. A step over one instruction goes over a whole call.
#[test]
fn into_and_over_a_call_by_one_instruction() {
    each(|adapter| {
        if !machine_here(adapter) {
            return;
        }
        let mut run = Run::new(adapter, "machine.c", "", false, |f| vec![at(f, "machine.c", "a call")]);
        assert_eq!(run.stop().1, line_of("machine.c", "a call"));
        let dump = Dump::of(&run.folder.0.join("machine"));
        let bias = bias(&run, &dump);
        let to_call = |run: &mut Run| -> Instruction {
            for _ in 0..12 {
                let shown = run.debugger.disassemble(pc(run), 0, 1).unwrap();
                let here = shown.instructions[shown.at.expect("the program counter")].clone();
                if here.text.starts_with("call") {
                    return here;
                }
                run.debugger.step_over_instruction().unwrap();
                run.stop();
            }
            panic!("no call came");
        };
        let call = to_call(&mut run);
        let twice = dump.function("twice").wrapping_add(bias);
        let want = dump.at(call.address, bias);
        assert!(same_instruction(&call.text, &want.2, bias) && want.2.ends_with("<twice>"), "{call:?} {want:?}");
        run.debugger.step_in_instruction().unwrap();
        let (reason, line) = run.stop();
        let stack = run.debugger.stack();
        assert_eq!((reason.as_str(), stack[0].instruction_pointer), ("step", Some(twice)), "the first instruction of twice");
        assert_eq!((stack[0].function.as_str(), stack[1].function.as_str(), line), ("twice", "main", line_of("machine.c", "static int twice")));
        run.debugger.step_out().unwrap();
        run.stop();
        assert_eq!(pc(&run), call.address + call.bytes.len() as u64, "back right after the call");
        let printf = to_call(&mut run);
        run.debugger.step_over_instruction().unwrap();
        let (reason, _) = run.stop();
        let top = run.debugger.stack().remove(0);
        assert_eq!((reason.as_str(), top.function.as_str(), top.instruction_pointer), ("step", "main", Some(printf.address + printf.bytes.len() as u64)));
        run.debugger.go().unwrap();
        assert_eq!(run.next(), DebugEvent::Exited(0));
        assert_eq!(run.next(), DebugEvent::Ended);
        // Two arguments, so a is 6, b is 19 and twice gives 38.
        assert!(run.printed.contains("38\n"), "{:?}", run.printed);
    });
}

/// A program that we did not make, under gdb.
fn outside(program: &Path, args: &[&str], folder: &Folder) -> (Debugger, Receiver<DebugEvent>) {
    let request = DebugRequest { program: program.to_path_buf(), args: args.iter().map(|a| a.to_string()).collect(), cwd: folder.0.clone(), ..DebugRequest::default() };
    let (send, events) = mpsc::channel();
    let debugger = Debugger::launch_with(Adapter::Gdb, &request, &[], move |e| {
        let _ = send.send(e);
    })
    .unwrap();
    (debugger, events)
}

/// Why it stopped next, or None when it did not within the time. An end is said as a reason too.
fn stop_within(events: &Receiver<DebugEvent>, limit: Duration) -> Option<String> {
    let until = Instant::now() + limit;
    loop {
        match events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(DebugEvent::Stopped { reason, .. }) => return Some(reason),
            Ok(e @ (DebugEvent::Exited(_) | DebugEvent::Ended)) => return Some(format!("{e:?}")),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

/// Job 47, on programs that we did not make: Ubuntu's own sleep and sha256sum, which have no debug information.
///
/// Seen with gdb 17.1 on 22 December 2026: paused, sleep stands in the C library, right after the `syscall` that waits in the
/// kernel. That library has its debug information on this computer, and not its source, so its lines are named and their
/// files are not here. The calls of sleep itself have no line at all. A step of one instruction there does not come back
/// while the program sleeps, since the kernel starts the sleep again, and a second pause stops it where it was. sha256sum of
/// /dev/zero works without end and seldom waits in the kernel, so there a step of one instruction is seen to move by one. Its
/// pause landed in its own code once (sha256msg1, no source) and in the C library's __syscall_cancel once (lines, no files).
#[test]
fn machine_code_of_programs_we_did_not_make() {
    let found = |p: &str| Some(Path::new(p).to_path_buf()).filter(|p| p.is_file());
    let gdb = cfg!(target_os = "linux") && adapters(&std::env::temp_dir()).contains(&Adapter::Gdb);
    let Some(sleep) = found("/usr/bin/sleep").filter(|_| gdb) else {
        println!("skipped: this needs gdb and /usr/bin/sleep on Linux");
        return;
    };
    let folder = Folder::new();
    let (debugger, events) = outside(&sleep, &["30"], &folder);
    std::thread::sleep(Duration::from_millis(800));
    debugger.pause().unwrap();
    assert_eq!(stop_within(&events, WAIT).as_deref(), Some("pause"));
    let stack = debugger.stack();
    let stands = stack[0].instruction_pointer.expect("gdb says where it stands");
    assert!(!stack[0].yours, "{:?}", stack[0]);
    let shown = debugger.disassemble(stands, 8, 8).unwrap();
    let at = shown.at.expect("the instruction at the program counter is in the list");
    assert_eq!(shown.instructions[at].address, stands);
    assert!(at > 0 && shown.instructions[at - 1].text == "syscall", "it waits in the kernel: {:#?}", &shown.instructions[..=at]);
    assert!(shown.instructions.iter().all(|i| !i.text.is_empty() && !i.unreadable), "{shown:#?}");
    let lines = shown.instructions.iter().any(|i| i.line > 0);
    assert_eq!(shown.note(), Some(if lines { SOURCE_ELSEWHERE } else { NO_SOURCE }), "{shown:#?}");
    // The calls of sleep itself.
    let own = stack.iter().find(|f| f.path.as_os_str().is_empty()).unwrap_or_else(|| panic!("a call without a line: {stack:#?}"));
    let theirs = debugger.disassemble(own.instruction_pointer.unwrap(), 8, 8).unwrap();
    assert!(theirs.at.is_some() && theirs.instructions.iter().all(|i| i.line == 0 && !i.text.is_empty()), "{theirs:#?}");
    assert_eq!(theirs.note(), Some(NO_SOURCE));
    // Without a function name the instructions before are kept only where all readings agree, or else it says why. What is kept
    // ends where this call goes on after the call it made, so its last instruction is that call.
    let own_at = theirs.at.unwrap();
    assert_eq!(theirs.no_before, (own_at == 0).then_some(BEFORE_UNKNOWN), "{theirs:#?}");
    assert!(own_at == 0 || theirs.instructions[own_at - 1].text.starts_with("call"), "{theirs:#?}");
    // One instruction in the call that sleeps.
    debugger.step_over_instruction().unwrap();
    assert_eq!(stop_within(&events, Duration::from_secs(3)), None, "the step came back while the program sleeps");
    debugger.pause().unwrap();
    assert!(stop_within(&events, WAIT).is_some(), "a second pause stops it");
    assert_eq!(debugger.stack()[0].instruction_pointer, Some(stands), "where it was");
    drop(debugger);

    let Some(sum) = found("/usr/bin/sha256sum") else {
        println!("skipped: no /usr/bin/sha256sum here");
        return;
    };
    let (debugger, events) = outside(&sum, &["/dev/zero"], &folder);
    std::thread::sleep(Duration::from_millis(500));
    debugger.pause().unwrap();
    assert!(stop_within(&events, WAIT).is_some());
    // A call to the kernel that was cut by the pause starts again with the next step, and the program counter stays.
    for _ in 0..2 {
        debugger.step_over_instruction().unwrap();
        assert_eq!(stop_within(&events, WAIT).as_deref(), Some("step"));
    }
    for tried in 0.. {
        assert!(tried < 40, "no plain instruction came");
        let was = debugger.stack()[0].instruction_pointer.unwrap();
        let shown = debugger.disassemble(was, 0, 1).unwrap();
        let here = shown.instructions[shown.at.expect("the program counter")].clone();
        // A pause lands in sha256sum's own code, or in the C library, whose lines are known here without their files.
        assert_eq!(shown.note(), Some(if here.line > 0 { SOURCE_ELSEWHERE } else { NO_SOURCE }), "{here:?}");
        // Each of these may go elsewhere, or stay to be done again.
        let leaps = ["j", "call", "ret", "syscall", "rep", "loop", "bnd", "notrack"].iter().any(|w| here.text.starts_with(w));
        debugger.step_over_instruction().unwrap();
        assert_eq!(stop_within(&events, WAIT).as_deref(), Some("step"));
        if !leaps {
            assert_eq!(debugger.stack()[0].instruction_pointer, Some(was + here.bytes.len() as u64), "{here:?}");
            break;
        }
    }
}

/// Job 47, where there is no code: at address 0, in the first pages, and where no program can have anything, the answer comes
/// soon, in words, and nothing panics. A count beyond reason is cut, and the debugger answers as before after it.
#[test]
fn machine_code_where_there_is_none() {
    each(|adapter| {
        if !machine_here(adapter) {
            return;
        }
        let mut run = Run::new(adapter, "machine.c", "", false, |f| vec![at(f, "machine.c", "straight line")]);
        run.stop();
        for address in [0, 0x10, 0x1000, 0xdead_beef_0000] {
            let began = Instant::now();
            let said = run.debugger.disassemble(address, 8, 8);
            assert!(began.elapsed() < Duration::from_secs(10), "{:?} at {address:#x}", began.elapsed());
            match said {
                Err(e) => assert_eq!(e, format!("Nothing can be read at {address:#x}, so there is no machine code to show.")),
                Ok(d) => assert!(!d.instructions.is_empty() && d.instructions.iter().all(|i| i.unreadable), "{d:?}"),
            }
        }
        let stands = pc(&run);
        let began = Instant::now();
        let many = run.debugger.disassemble(stands, usize::MAX, usize::MAX).unwrap();
        assert!(began.elapsed() < Duration::from_secs(20), "{:?}", began.elapsed());
        let at = many.at.expect("the program counter is in the list");
        assert!(at <= MOST_INSTRUCTIONS && many.instructions.len() - at <= MOST_INSTRUCTIONS, "{} instructions, the program counter at {at}", many.instructions.len());
        assert_eq!(many.instructions[at].address, stands);
        assert_eq!(pc(&run), stands, "it still answers");
        run.debugger.go().unwrap();
        assert_eq!(run.next(), DebugEvent::Exited(0));
    });
}

// ---------- registers and raw memory: Kernel's field jobs 44 and 46

/// Registers in few lines, so that a failure shows them all: name=value#number, and * when marked.
fn short(r: &quarter_cdev::debug::Registers) -> String {
    let all: Vec<String> = r.list.iter().map(|g| format!("{}={}#{}{}", g.name, g.value, g.number.map_or("none".into(), |n| format!("{n:#x}")), if g.changed { "*" } else { "" })).collect();
    all.chunks(6).map(|c| c.join(" ")).collect::<Vec<_>>().join("\n")
}

/// The bytes of `pattern` in bytes.c, which `buf` copies, written out here by hand from its source.
const PATTERN: [u8; 16] = [0xde, 0xad, 0xbe, 0xef, b'H', b'i', b'!', 0x00, 0x01, 0x7f, 0x80, 0xff, 0x20, 0x41, 0x7e, 0x0a];

/// Job 44. At a breakpoint the general registers are read, and the ones for floating point and vectors are left out. The
/// program counter is where gdb says the call stands, `$pc`, and an instruction that objdump reads in main. The stack pointer
/// is `$sp`. Bit 1 of eflags is always 1 on x86, and IF is 1 in a program's own code, as Intel's manual says. A step over the
/// line `int r = a * 3;` leaves 18 in eax: two arguments make a 6. Marked are exactly the registers whose value is not the
/// one before, rax and rip among them, and they stay marked when read again at the same stop.
#[test]
fn registers_at_a_stop_and_what_a_step_changes() {
    each(|adapter| {
        if !machine_here(adapter) {
            return;
        }
        let line = |text: &str| line_of("bytes.c", text);
        let mut run = Run::new(adapter, "bytes.c", "", false, |f| vec![at(f, "bytes.c", "/* registers */")]);
        assert_eq!(run.stop(), ("breakpoint".to_string(), line("/* registers */")));
        let frame = run.debugger.stack().remove(0);
        // What gdb's own scope holds before anything is left out, printed so that a run shows what this gdb gives.
        let scope = run.debugger.scopes(frame.id).into_iter().find(|s| s.name == "Registers").expect("gdb gives a scope Registers");
        let all = run.debugger.variables(scope.reference);
        println!("gdb's scope Registers holds {}: {:?}", all.len(), all.iter().map(|v| format!("{}={} ({})", v.name, v.value, v.type_name)).collect::<Vec<_>>());
        let before = run.debugger.registers(frame.id).unwrap_or_else(|e| {
            let said: Vec<String> = all.iter().map(|v| format!("{}={}", v.name, v.value.chars().take(24).collect::<String>())).collect();
            panic!("{e}\ngdb's scope Registers holds {}:\n{}", all.len(), said.chunks(12).map(|c| c.join(" ")).collect::<Vec<_>>().join("\n"))
        });
        println!("{before:#?}");
        let names: Vec<&str> = before.list.iter().map(|r| r.name.as_str()).collect();
        for want in ["rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "rsp", "r8", "r15", "rip", "eflags"] {
            assert!(names.contains(&want), "{want} is not in {names:?}");
        }
        assert!(names.iter().all(|n| !["st", "xmm", "ymm", "zmm", "k", "mxcsr", "f"].iter().any(|p| n.starts_with(p) && *n != "fs" && *n != "fs_base")), "{names:?}");
        assert!(before.list.iter().all(|r| r.number.is_some() && !r.changed), "\n{}", short(&before));
        let pc = before.pc().and_then(|r| r.number);
        assert_eq!(pc, frame.instruction_pointer, "the program counter is where the call stands");
        assert_eq!(pc, run.debugger.evaluate("$pc", frame.id).unwrap().points_to);
        let dump = Dump::of(&run.folder.0.join("bytes"));
        let bias = bias(&run, &dump);
        let (main, end) = (dump.function("main").wrapping_add(bias), dump.end_of("main").wrapping_add(bias));
        assert!((main..end).contains(&pc.unwrap()), "{pc:x?} is not in main");
        dump.at(pc.unwrap(), bias);
        let sp = before.sp().and_then(|r| r.number);
        assert_eq!(sp, run.debugger.evaluate("$sp", frame.id).unwrap().points_to, "the stack pointer is $sp");
        let rbp = before.list.iter().find(|r| r.name == "rbp").and_then(|r| r.number).unwrap();
        assert!(sp.unwrap() <= rbp && rbp - sp.unwrap() < 4096, "main's frame lies between rsp {sp:x?} and rbp {rbp:#x}");
        let flags = before.flags().expect("the flags");
        assert_eq!(flags.name, "eflags");
        let bits = flags.number.expect("the flags as a number");
        assert!(bits & 0x2 != 0 && bits & 0x200 != 0, "eflags {bits:#x}: bit 1 and IF are 1");

        run.debugger.step_over().unwrap();
        assert_eq!(run.stop(), ("step".to_string(), line("/* a byte */")));
        let frame = run.debugger.stack().remove(0);
        let after = run.debugger.registers(frame.id).unwrap();
        let get = |list: &[quarter_cdev::debug::Register], name: &str| list.iter().find(|r| r.name == name).cloned().unwrap_or_else(|| panic!("no {name}"));
        let rax = get(&after.list, "rax");
        assert_eq!(rax.number.map(|n| n & 0xffff_ffff), Some(18), "a * 3 with a = 6: {rax:?}");
        for r in &after.list {
            let was = get(&before.list, &r.name);
            assert_eq!(r.changed, r.value != was.value, "{} was {} and is {}", r.name, was.value, r.value);
        }
        assert!(rax.changed && get(&after.list, "rip").changed, "\n{}", short(&after));
        assert!(!get(&after.list, "rbp").changed && !get(&after.list, "rsp").changed, "\n{}", short(&after));
        assert_eq!(run.debugger.registers(frame.id).unwrap(), after, "read again at the same stop, the marks stay");
        run.debugger.go().unwrap();
        assert_eq!(run.next(), DebugEvent::Exited(0));
    });
}

/// Job 44, the mark "changed since the last stop" where the call changes. Each time, a register is marked exactly when its
/// value is not the one read at the stop just before, in the innermost call there, whichever function that was: after F5 to a
/// breakpoint in another function, after a step out of it, after a step over, and after a step into the second call of the
/// same function, which is held against the stop just before and not against the first call. A call further out is held
/// against the same call at the stop before. rip is marked each time, since the program went on.
#[test]
fn register_marks_after_a_stop_elsewhere_a_step_out_and_a_step_into() {
    each(|adapter| {
        if !machine_here(adapter) {
            return;
        }
        let line = |text: &str| line_of("bytes.c", text);
        let mut run = Run::new(adapter, "bytes.c", "", false, |f| vec![at(f, "bytes.c", "/* a call */"), at(f, "bytes.c", "/* in twice */")]);
        let top = |run: &Run| run.debugger.stack().remove(0);
        let read = |run: &Run, frame: i64| run.debugger.registers(frame).unwrap_or_else(|e| panic!("{e}"));
        let held = |now: &quarter_cdev::debug::Registers, was: &quarter_cdev::debug::Registers, what: &str| {
            for r in &now.list {
                let old = was.list.iter().find(|b| b.name == r.name).unwrap_or_else(|| panic!("{what}: no {} before", r.name));
                assert_eq!(r.changed, r.value != old.value, "{what}: {} was {} and is {}\nnow:\n{}\nbefore:\n{}", r.name, old.value, r.value, short(now), short(was));
            }
            assert!(now.list.iter().any(|r| r.name == "rip" && r.changed), "{what}: rip is not marked\n{}", short(now));
            assert!(now.held, "{what}: the stop before was read, so these are held against it");
        };
        assert_eq!(run.stop(), ("breakpoint".to_string(), line("/* a call */")));
        let main = top(&run);
        assert_eq!(main.function, "main");
        let at_call = read(&run, main.id);
        assert!(at_call.list.iter().all(|r| !r.changed) && !at_call.held, "nothing was read before\n{}", short(&at_call));

        // F5 to the breakpoint in twice.
        run.debugger.go().unwrap();
        assert_eq!(run.stop(), ("breakpoint".to_string(), line("/* in twice */")));
        let stack = run.debugger.stack();
        assert_eq!((stack[0].function.as_str(), stack[1].function.as_str()), ("twice", "main"));
        let in_twice = read(&run, stack[0].id);
        held(&in_twice, &at_call, "a stop in twice after one in main");
        let outer = read(&run, stack[1].id);
        for r in &outer.list {
            let old = at_call.list.iter().find(|b| b.name == r.name).unwrap();
            assert_eq!(r.changed, r.value != old.value, "main further out: {} was {} and is {}", r.name, old.value, r.value);
        }
        assert_eq!(read(&run, stack[0].id), in_twice, "read again at the same stop, the marks stay");

        // Shift+F11 back into main.
        run.debugger.step_out().unwrap();
        let (_, back) = run.stop();
        assert_eq!(back, line("/* a call */"));
        let out = read(&run, top(&run).id);
        held(&out, &in_twice, "a step out of twice");

        // F10 to the second call, then F11 into it.
        run.debugger.step_over().unwrap();
        assert_eq!(run.stop().1, line("/* again */"));
        let again = read(&run, top(&run).id);
        held(&again, &out, "a step over in main");
        run.debugger.step_in().unwrap();
        assert_eq!(run.stop().1, line("/* in twice */"));
        let into = top(&run);
        assert_eq!(into.function, "twice");
        let second = read(&run, into.id);
        held(&second, &again, "a step into the second call of twice");
        run.debugger.go().unwrap();
        assert_eq!(run.next(), DebugEvent::Exited(0));
    });
}

/// Job 44 when steps come faster than a window reads. A window asks for the registers of a stop only after it was told of
/// the stop, and a person who holds F10 has gone on by then. With [`Debugger::keep_registers`] on, as while the tab Registers
/// is open, the debugger reads them at each stop itself. So after two steps that nobody read, the third stop still marks what
/// changed, rip at least. With it off, the stop before was not read, and the registers say so: nothing is marked, and they
/// are not held against a stop.
#[test]
fn register_marks_when_steps_come_faster_than_the_window_reads() {
    each(|adapter| {
        if !machine_here(adapter) {
            return;
        }
        let line = |text: &str| line_of("bytes.c", text);
        let mut run = Run::new(adapter, "bytes.c", "", false, |f| vec![at(f, "bytes.c", "/* registers */")]);
        run.debugger.keep_registers(true);
        assert_eq!(run.stop(), ("breakpoint".to_string(), line("/* registers */")));
        // Two steps, and nothing read at either stop by the one who pressed.
        run.debugger.step_over().unwrap();
        assert_eq!(run.stop().1, line("/* a byte */"));
        run.debugger.step_over().unwrap();
        assert_eq!(run.stop().1, line("/* the end */"));
        let top = run.debugger.stack().remove(0);
        let kept = run.debugger.registers(top.id).unwrap();
        assert!(kept.held && kept.list.iter().any(|r| r.name == "rip" && r.changed), "kept: the stop before was read\n{}", short(&kept));
        // Off: the stop on the line of the call is not read, so the next one has nothing to be held against.
        run.debugger.keep_registers(false);
        run.debugger.step_over().unwrap();
        assert_eq!(run.stop().1, line("/* a call */"));
        run.debugger.step_over().unwrap();
        assert_eq!(run.stop().1, line("/* again */"));
        let top = run.debugger.stack().remove(0);
        let lost = run.debugger.registers(top.id).unwrap();
        assert!(!lost.held && lost.list.iter().all(|r| !r.changed), "not kept: nothing was read at the stop before\n{}", short(&lost));
        run.debugger.go().unwrap();
        assert_eq!(run.next(), DebugEvent::Exited(0));
    });
}

/// Job 46. Raw bytes at an address or an expression. `buf` on the stack holds the bytes of its source, by its address, by
/// its name and by a number typed. The first bytes of main are the ones objdump reads in the file. At the edge of a page that
/// was given back the bytes before it are read and the ones after it are marked. Address 0, an address where nothing is, and
/// the last address of all give words. A length beyond reason is cut, and the stack is read up to where its pages end. What
/// is no address, and what could change the program, gives words, and nothing is changed: the program prints 18 66.
#[test]
fn raw_memory_at_an_address_or_an_expression() {
    each(|adapter| {
        if !machine_here(adapter) {
            return;
        }
        let mut run = Run::new(adapter, "bytes.c", "", false, |f| vec![at(f, "bytes.c", "/* registers */")]);
        run.stop();
        let frame = run.debugger.stack().remove(0).id;
        let read = |run: &Run, place: &str, len: usize| run.debugger.memory(place, len, frame);
        let pattern: Vec<Option<u8>> = PATTERN.map(Some).to_vec();
        let buf = read(&run, "&buf", 16).unwrap();
        assert_eq!(buf.bytes, pattern);
        assert_eq!((buf.wanted, buf.notes()), (16, Vec::<String>::new()));
        assert_eq!(Some(buf.address), run.debugger.evaluate("&buf", frame).unwrap().points_to);
        for place in ["buf".to_string(), format!("{:#x}", buf.address), buf.address.to_string(), format!("  {:#X}  ", buf.address).replace("0X", "0x")] {
            assert_eq!(read(&run, &place, 16).unwrap(), buf, "{place}");
        }
        assert_eq!(read(&run, "pattern", 16).unwrap().bytes, pattern, "the global array");
        // Code: what objdump reads in the file.
        let dump = Dump::of(&run.folder.0.join("bytes"));
        let main = dump.function("main");
        let want: Vec<Option<u8>> = dump.rows.iter().filter(|r| r.0 >= main).flat_map(|r| r.1.clone()).take(32).map(Some).collect();
        assert_eq!(want.len(), 32);
        assert_eq!(read(&run, "&main", 32).unwrap().bytes, want, "the first bytes of main");
        // The stack pointer.
        let sp = read(&run, "$sp", 64).unwrap();
        assert_eq!(Some(sp.address), run.debugger.evaluate("$sp", frame).unwrap().points_to);
        assert!(sp.bytes.iter().all(Option::is_some), "{sp:?}");
        // The edge of a page.
        let edge = read(&run, "edge", 16).unwrap();
        assert_eq!(edge.address % 4096, 4096 - 8);
        assert_eq!(edge.bytes[..8], b"EDGE1234".map(Some));
        assert!(edge.bytes[8..].iter().all(Option::is_none), "{edge:?}");
        assert_eq!(edge.notes(), ["8 of these bytes cannot be read: the program has no memory there. They are marked ??."]);
        // Nothing there.
        for place in ["0", "0x0", "(char *)0", "0xdead00000000"] {
            let began = Instant::now();
            let m = read(&run, place, 64).unwrap();
            assert!(began.elapsed() < Duration::from_secs(10), "{place}: {:?}", began.elapsed());
            assert!(m.bytes.len() == 64 && m.bytes.iter().all(Option::is_none), "{place}: {m:?}");
            assert_eq!(m.notes(), [format!("Nothing can be read at {:#x}: the program has no memory there.", m.address)], "{place}");
        }
        let top = read(&run, "0xfffffffffffffff8", 64).unwrap();
        assert_eq!((top.address, top.bytes.len(), top.wanted), (u64::MAX - 7, 8, 64));
        assert_eq!(top.notes(), ["Nothing can be read at 0xfffffffffffffff8: the program has no memory there.", "Only 8 bytes are shown: the addresses end there."]);
        // A length beyond reason.
        let began = Instant::now();
        let huge = read(&run, "$sp", usize::MAX).unwrap();
        assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
        assert_eq!((huge.address, huge.bytes.len(), huge.wanted), (sp.address, MOST_BYTES, usize::MAX));
        assert!(huge.notes().contains(&format!("Only the first {MOST_BYTES} bytes are shown, the most that is read at once.")), "{:?}", huge.notes());
        // Where the stack ends, it ends at the edge of a page, and nothing after it can be read.
        if let Some(k) = huge.bytes.iter().position(Option::is_none) {
            assert_eq!((huge.address + k as u64) % 4096, 0, "the stack ends at {:#x}", huge.address + k as u64);
            assert!(huge.bytes[k..].iter().all(Option::is_none));
        }
        // Words.
        let mut wrong: Vec<String> = vec![];
        for (place, len, words) in [
            ("", 16, MEMORY_HINT.to_string()),
            ("   ", 16, MEMORY_HINT.to_string()),
            ("&buf", 0, "A length of 0 shows no bytes. Give one such as 256.".into()),
            ("1.5", 16, "1.5 is no address: its value is 1.5, a double.".into()),
            ("nothing_here", 16, "nothing_here cannot be read here:".into()),
            ("a = 100", 16, "a = 100 could change the program, so it was not asked.".into()),
            ("buf[0]++", 16, "buf[0]++ could change the program, so it was not asked.".into()),
            ("puts(\"x\")", 16, "puts(\"x\") could change the program, so it was not asked.".into()),
            // A call in other spellings: with a space or a tab, through a pointer, in parentheses, inside other words.
            ("bump ()", 16, "bump () could change the program, so it was not asked.".into()),
            ("bump\t()", 16, "bump\t() could change the program, so it was not asked.".into()),
            ("puts (\"x\")", 16, "puts (\"x\") could change the program, so it was not asked.".into()),
            ("(bump)()", 16, "(bump)() could change the program, so it was not asked.".into()),
            ("(*through)()", 16, "(*through)() could change the program, so it was not asked.".into()),
            ("through ()", 16, "through () could change the program, so it was not asked.".into()),
            ("&(bump ())", 16, "&(bump ()) could change the program, so it was not asked.".into()),
            ("buf + bump ()", 16, "buf + bump () could change the program, so it was not asked.".into()),
            // A double with no point in it is still no address.
            ("whole", 16, "whole is no address: its value is 2, a double.".into()),
            // Also behind a typedef, whose name does not say that it is a float.
            ("gain", 16, "gain is no address: its value is 25, a float32_t.".into()),
        ] {
            // Every case is tried, and all that went wrong is said at once.
            match read(&run, place, len) {
                Ok(m) => wrong.push(format!("{place:?} was asked, and gave {} bytes at {:#x}", m.bytes.len(), m.address)),
                Err(said) if !said.starts_with(&words) => wrong.push(format!("{place:?} said {said:?}")),
                Err(_) => {}
            }
        }
        let bumped = run.debugger.evaluate("bumped", frame).map(|v| v.value);
        if bumped.as_deref() != Ok("0") {
            wrong.push(format!("bump ran: bumped is {bumped:?}"));
        }
        // Read where they live: an array behind a typedef, an array element with a sum in it, and a char pointer behind a
        // typedef.
        let grid = run.debugger.evaluate("&grid[2]", frame).map_err(|e| wrong.push(format!("&grid[2]: {e}"))).ok().and_then(|v| v.points_to);
        let wanted: [(&str, usize, Option<u64>, Vec<u8>); 3] = [("row", 4, None, vec![1, 2, 3, 4]), ("grid[1+1]", 4, grid, vec![9, 0, 0, 0]), ("said", 3, None, b"abc".to_vec())];
        for (place, len, at, want) in wanted {
            let got = read(&run, place, len).map(|m| (m.address, m.bytes.into_iter().map(|b| b.unwrap_or(0xaa)).collect::<Vec<u8>>()));
            let fits = got.as_ref().is_ok_and(|(address, bytes)| *bytes == want && at.is_none_or(|a| a == *address));
            if !fits {
                wrong.push(format!("{place:?} gave {got:x?}, not {want:x?}"));
            }
        }
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
        assert_eq!(read(&run, "&buf", 16).unwrap().bytes, pattern, "nothing was changed");
        // Two lines on, buf[2] is 0x42 and the rest as before.
        for _ in 0..2 {
            run.debugger.step_over().unwrap();
            run.stop();
        }
        let frame = run.debugger.stack().remove(0).id;
        let now = run.debugger.memory("&buf", 16, frame).unwrap();
        let mut want = pattern.clone();
        want[2] = Some(0x42);
        assert_eq!((now.address, now.bytes), (buf.address, want));
        run.debugger.go().unwrap();
        assert_eq!(run.next(), DebugEvent::Exited(0));
        assert_eq!(run.next(), DebugEvent::Ended);
        assert!(run.printed.lines().any(|l| l.starts_with("18 66 0x")), "{:?}", run.printed);
        assert!(!run.printed.lines().any(|l| l == "x"), "puts ran: {:?}", run.printed);
        assert!(run.printed.lines().any(|l| l.starts_with("bumped 0 twice ")), "bump ran: {:?}", run.printed);
    });
}

/// Jobs 44 and 46 on a program that we did not make: Ubuntu's own sleep, paused while it waits in the kernel. Its registers
/// are read: the program counter is where gdb says it stands, the stack pointer is `$sp`, and the memory there can be read.
/// The two bytes before the program counter are 0f 05, which is how Intel's manual writes the instruction syscall.
#[test]
fn registers_and_memory_of_a_program_we_did_not_make() {
    let gdb = cfg!(target_os = "linux") && cfg!(target_arch = "x86_64") && adapters(&std::env::temp_dir()).contains(&Adapter::Gdb);
    let Some(sleep) = Some(Path::new("/usr/bin/sleep")).filter(|p| gdb && p.is_file()) else {
        println!("skipped: this needs gdb and /usr/bin/sleep on Linux on x86-64");
        return;
    };
    let folder = Folder::new();
    let (debugger, events) = outside(sleep, &["30"], &folder);
    std::thread::sleep(Duration::from_millis(800));
    debugger.pause().unwrap();
    assert_eq!(stop_within(&events, WAIT).as_deref(), Some("pause"));
    let top = debugger.stack().remove(0);
    let regs = debugger.registers(top.id).unwrap();
    println!("{regs:#?}");
    let pc = regs.pc().and_then(|r| r.number);
    assert_eq!(pc, top.instruction_pointer);
    let sp = debugger.evaluate("$sp", top.id).unwrap().points_to;
    assert_eq!(regs.sp().and_then(|r| r.number), sp);
    assert!(regs.list.len() >= 18 && regs.flags().is_some_and(|f| f.number.is_some()), "\n{}", short(&regs));
    let stack = debugger.memory("$sp", 64, top.id).unwrap();
    assert_eq!(Some(stack.address), sp);
    assert!(stack.bytes.len() == 64 && stack.bytes.iter().all(Option::is_some), "{stack:?}");
    let code = debugger.memory(&format!("{:#x}", pc.unwrap() - 2), 2, top.id).unwrap();
    assert_eq!(code.bytes, [Some(0x0f), Some(0x05)], "syscall");
    drop(debugger);
}
