//! micro-ROS transport and memory settings (row 151): `kernel-cli microros colcon.meta --transport serial|udp|custom
//! (--code FILE-OR-FOLDER | --need nodes=N,publishers=N,...) --message BYTES [--best-effort] [--built FOLDER]`.
//!
//! With `--code` the nodes, publishers, subscriptions, services and clients are counted in the firmware: the calls of
//! `rclc_..._init...` and `rcl_..._init`. A count is only used when each call can be seen to run once: not in a loop, not in
//! a function that is called from two places, that a pointer or a timer calls, or that something outside the files starts,
//! but for `main`, `app_main`, `appMain`, `setup` and a task that is created once. Otherwise that line is Not checked. The
//! code also has to choose the transport that the settings have. A call behind an `if` or an `#if`, or of a kind that is also
//! taken away again (`..._fini`), counts as the most there can be: room for it passes, and no room is Not checked.
//!
//! The settings are the `cmake-args` `-DNAME=VALUE` of the packages `rmw_microxrcedds` and `microxrcedds_client`. A setting
//! that is not written is Not checked: the defaults differ between releases and are not assumed. With `--built` the numbers
//! come from the two `config.h` that the build of the library made (`rmw_microxrcedds_c/config.h`, `uxr/client/config.h`), and
//! a setting of colcon.meta that the library was not built with fails. The largest message of a
//! reliable stream is MTU times RMW_UXRCE_STREAM_HISTORY, of a best-effort one the MTU. When RMW_UXRCE_STREAM_HISTORY_INPUT
//! and _OUTPUT are both written they count instead, and the smaller one is held (rmw_microxrcedds, `config.h.in`). The
//! protocol's own headers come out of each MTU, so a message within 64 bytes and 16 for each MTU of the limit is Not checked.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::c_code::{self, Source, Sources};
use crate::complexity::{self, K, Tok};
use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli microros colcon.meta --transport serial|udp|custom (--code FILE-OR-FOLDER | --need nodes=1,publishers=2,subscriptions=1,services=0,clients=0) --message BYTES [--best-effort] [--built FOLDER] [--json]\n\n  --code     count them in the firmware (C or C++); it can be given more than once\n  --need     how many of each the firmware makes (all five)\n  --message  the largest serialized message, in bytes\n  --built    the include folder of the library as it was built: its config.h files say what is really in it\n\nExit 0 all hold, 3 one does not, 5 something is not checked, 2 bad input.";

const KINDS: [(&str, &str); 5] = [("nodes", "RMW_UXRCE_MAX_NODES"), ("publishers", "RMW_UXRCE_MAX_PUBLISHERS"), ("subscriptions", "RMW_UXRCE_MAX_SUBSCRIPTIONS"), ("services", "RMW_UXRCE_MAX_SERVICES"), ("clients", "RMW_UXRCE_MAX_CLIENTS")];

/// What a call makes, by its name.
fn made(name: &str) -> Option<&'static str> {
    Some(match name {
        "rclc_node_init_default" | "rclc_node_init_with_options" | "rcl_node_init" => "nodes",
        "rclc_publisher_init" | "rclc_publisher_init_default" | "rclc_publisher_init_best_effort" | "rcl_publisher_init" => "publishers",
        "rclc_subscription_init" | "rclc_subscription_init_default" | "rclc_subscription_init_best_effort" | "rcl_subscription_init" => "subscriptions",
        "rclc_service_init" | "rclc_service_init_default" | "rclc_service_init_best_effort" | "rcl_service_init" => "services",
        "rclc_client_init" | "rclc_client_init_default" | "rclc_client_init_best_effort" | "rcl_client_init" => "clients",
        _ => return None,
    })
}

/// What a call takes away again, by its name.
fn freed(name: &str) -> Option<&'static str> {
    Some(match name {
        "rcl_node_fini" => "nodes",
        "rcl_publisher_fini" => "publishers",
        "rcl_subscription_fini" => "subscriptions",
        "rcl_service_fini" => "services",
        "rcl_client_fini" => "clients",
        _ => return None,
    })
}

/// Calls that make several of them inside the library.
fn makes_more(name: &str) -> bool {
    name.starts_with("rclc_parameter_server_init") || name.starts_with("rclc_make_node_a_lifecycle") || name.starts_with("rclc_lifecycle_") || (name.starts_with("rclc_action_") || name.starts_with("rcl_action_")) && name.contains("_init")
}

/// Calls that choose the custom transport: of the rmw, and of the Arduino and PlatformIO libraries.
fn custom_transport(name: &str) -> bool {
    name == "rmw_uros_set_custom_transport" || name == "set_microros_transports" || name.starts_with("set_microros_") && name.ends_with("_transports")
}

/// What starts a task with a function: that function runs once for each call.
const STARTS: [&str; 7] = ["xTaskCreate", "xTaskCreateStatic", "xTaskCreatePinnedToCore", "xTaskCreateStaticPinnedToCore", "osThreadNew", "k_thread_create", "pthread_create"];
/// Functions that the system calls once.
const ONCE: [&str; 4] = ["main", "app_main", "appMain", "setup"];

/// The words in front of the open round brackets around a token, the innermost first.
fn around(t: &[Tok], lo: usize, at: usize) -> Vec<&str> {
    let (mut out, mut depth) = (vec![], 0);
    for i in (lo..at).rev() {
        match t[i].text.as_str() {
            ")" => depth += 1,
            "(" if depth > 0 => depth -= 1,
            "(" => out.push(i.checked_sub(1).map_or("", |k| t[k].text.as_str())),
            ";" | "{" | "}" if depth == 0 => break,
            _ => {}
        }
    }
    out
}

/// The end of the bracket that opens at `open`.
fn round(t: &[Tok], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (i, x) in t.iter().enumerate().skip(open) {
        match x.text.as_str() {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// The end of the statement that begins at `body`.
fn end_of(t: &[Tok], body: usize, hi: usize) -> usize {
    match t[body].text.as_str() {
        "{" => complexity::matching(t, body).unwrap_or(hi),
        ";" => body,
        // Another statement without braces around it: to the end of the function.
        "for" | "while" | "do" | "if" | "switch" => hi,
        _ => (body..hi).find(|k| t[*k].text == ";").unwrap_or(hi),
    }
}

/// Whether this token may not run each time that the function does: behind an `if`, or after a `return`.
pub(crate) fn in_choice(t: &[Tok], lo: usize, hi: usize, at: usize) -> bool {
    let start = (lo..at).rev().find(|i| matches!(t[*i].text.as_str(), ";" | "{" | "}")).map_or(lo, |i| i + 1);
    if t[start..at].iter().any(|x| matches!(x.text.as_str(), "?" | "&&" | "||")) || t[lo..start].iter().any(|x| x.text == "return") {
        return true;
    }
    (lo..at).filter(|i| matches!(t[*i].text.as_str(), "if" | "else" | "switch")).any(|i| {
        let body = if t[i].text == "else" { Some(i + 1) } else { round(t, i + 1).map(|c| c + 1) };
        // The condition itself always runs.
        body.filter(|b| *b < hi).is_none_or(|b| b <= at && at <= end_of(t, b, hi))
    })
}

/// Whether a loop of the function holds this token. What cannot be followed counts as a loop.
pub(crate) fn in_loop(t: &[Tok], lo: usize, hi: usize, at: usize) -> bool {
    (lo..at).filter(|i| matches!(t[*i].text.as_str(), "for" | "while" | "do")).any(|i| {
        let body = if t[i].text == "do" { Some(i + 1) } else { round(t, i + 1).map(|c| c + 1) };
        let Some(body) = body.filter(|b| *b < hi) else { return true };
        at <= end_of(t, body, hi)
    })
}

/// The names of a file that stand in no function that was read.
fn outside(s: &Source) -> impl Iterator<Item = usize> + '_ {
    (0..s.lexed.toks.len()).filter(move |i| s.lexed.toks[*i].kind == K::Ident && !s.parsed.funcs.iter().any(|f| (f.lo..=f.hi).contains(i)))
}

/// Why this place in a function may run more than once, or not be known to run. Nothing: it runs once, or with `maybe` not at all.
fn not_once(src: &Sources, s: &Source, func: usize, at: usize, seen: &mut Vec<String>, maybe: &mut bool) -> Option<String> {
    let f = &s.parsed.funcs[func];
    let t = &s.lexed.toks;
    let place = format!("{}:{}", s.name, t[at].line);
    if in_loop(t, f.lo + 1, f.hi, at) {
        return Some(format!("{place} is in a loop"));
    }
    if in_choice(t, f.lo + 1, f.hi, at) || crate::sleep_check::regions(s).iter().any(|(a, b)| (*a..*b).contains(&at)) {
        *maybe = true;
    }
    if t[f.lo..f.hi].iter().any(|x| x.text == "goto") {
        return Some(format!("{} has a goto", f.name));
    }
    // A macro around the call can repeat it: `while (fn != OK)`.
    for name in around(t, f.lo + 1, at) {
        for (_, _, body) in src.files.iter().flat_map(c_code::defines).filter(|d| d.0 == name) {
            let end = body.iter().position(|w| w == ")").unwrap_or(0);
            let looped = body.iter().position(|w| w == "while" || w == "for");
            // `#fn` is the text of the call, and does not run it.
            let uses: Vec<usize> = (end..body.len()).filter(|i| body[*i].starts_with(|c: char| c.is_alphabetic() || c == '_') && body[..end].contains(&body[*i]) && (*i == 0 || body[*i - 1] != "#")).collect();
            let used = uses.last().copied();
            let twice = uses.iter().enumerate().any(|(n, i)| uses[..n].iter().any(|k| body[*k] == body[*i]));
            // `do { ... } while (0)` runs once.
            let once = [["while", "(", "0", ")"], ["while", "(", "false", ")"]].iter().any(|e| body.len() >= 4 && body[body.len() - 4..].iter().zip(e).all(|(a, b)| a == b));
            let again = !once && body.iter().position(|w| w == "do").is_some_and(|d| used.is_some_and(|u| d < u));
            if twice || again || looped.is_some_and(|l| used.is_some_and(|u| l < u)) {
                return Some(format!("the macro {name} at {place} can repeat it"));
            }
        }
    }
    if seen.contains(&f.name) {
        return Some(format!("{} calls itself", f.name));
    }
    seen.push(f.name.clone());
    if src.files.iter().flat_map(|x| &x.parsed.funcs).filter(|x| x.name == f.name).count() > 1 {
        return Some(format!("there are several functions called {}", f.name));
    }
    if src.files.iter().flat_map(c_code::defines).any(|(_, _, body)| body.contains(&f.name)) {
        return Some(format!("a macro uses {}", f.name));
    }
    let mut uses: Vec<(&Source, usize, usize)> = vec![];
    for x in &src.files {
        // A table of functions, or a macro that makes a task. A declaration has the bracket behind the name and no `=` before it.
        let all = &x.lexed.toks;
        if let Some(i) = outside(x).find(|i| all[*i].text == f.name && (all.get(i + 1).is_none_or(|k| k.text != "(") || *i > 0 && all[*i - 1].text == "=")) {
            return Some(format!("{} is used outside of a function at {}:{}", f.name, x.name, all[i].line));
        }
        for (n, g) in x.parsed.funcs.iter().enumerate() {
            uses.extend((g.lo..g.hi).filter(|i| x.lexed.toks[*i].kind == K::Ident && x.lexed.toks[*i].text == f.name).map(|i| (x, n, i)));
        }
    }
    match uses[..] {
        [] if ONCE.contains(&f.name.as_str()) => None,
        [] => Some(format!("what calls {} is not in the files given", f.name)),
        [(x, n, i)] => {
            let toks = &x.lexed.toks;
            let called = toks.get(i + 1).is_some_and(|k| k.text == "(");
            if !called && !around(toks, x.parsed.funcs[n].lo + 1, i).first().is_some_and(|w| STARTS.contains(w)) {
                return Some(format!("{} is called through a pointer", f.name));
            }
            not_once(src, x, n, i, seen, maybe)
        }
        _ => Some(format!("{} is used in {} places", f.name, uses.len())),
    }
}

/// What the firmware makes, counted in its code.
#[derive(Default)]
struct Counted {
    /// Of each kind, the places that make one.
    places: BTreeMap<&'static str, Vec<String>>,
    /// Why the count of a kind may be wrong.
    doubts: BTreeMap<&'static str, String>,
    /// The same for every kind.
    doubt: Option<String>,
    /// Kinds of which fewer may be there at one time than were counted.
    fewer: BTreeSet<&'static str>,
    custom: Option<String>,
    /// A custom transport that is set inside an #if.
    custom_if: Option<String>,
}

fn count(paths: &[String]) -> Result<Counted, String> {
    let src = c_code::read(paths)?;
    let mut out = Counted { doubt: src.problems.first().map(|p| format!("not all of the code was read: {p}")), ..Counted::default() };
    for s in &src.files {
        for (name, line, body) in c_code::defines(s) {
            if let Some(w) = body.iter().find(|w| made(w).is_some() || makes_more(w)) {
                out.doubt.get_or_insert(format!("the macro {name} in {}:{line} uses {w}", s.name));
            }
        }
        // What was not read as a function, such as a lambda that is kept in a variable. A declaration has its type before the name.
        let all = &s.lexed.toks;
        for i in outside(s).filter(|i| made(&all[*i].text).is_some() || makes_more(&all[*i].text)) {
            let declared = i > 0 && (all[i - 1].kind == K::Ident && all[i - 1].text != "return" || all[i - 1].text == "*");
            if !declared {
                out.doubt.get_or_insert(format!("{} at {}:{} is outside of the functions that were read", all[i].text, s.name, all[i].line));
            }
        }
        let regions = crate::sleep_check::regions(s);
        for (n, f) in s.parsed.funcs.iter().enumerate() {
            // The library itself, when its source lies in the project.
            if f.name.starts_with("rclc_") || f.name.starts_with("rcl_") {
                continue;
            }
            let t = &s.lexed.toks;
            for i in (f.lo + 1..f.hi).filter(|i| t[*i].kind == K::Ident) {
                let (w, place) = (t[i].text.as_str(), format!("{}:{}", s.name, t[i].line));
                let called = t.get(i + 1).is_some_and(|k| k.text == "(");
                let inside = regions.iter().any(|(a, b)| (*a..*b).contains(&i));
                if custom_transport(w) && called {
                    let set = if inside { &mut out.custom_if } else { &mut out.custom };
                    set.get_or_insert(place);
                    continue;
                }
                out.fewer.extend(freed(w));
                if makes_more(w) {
                    out.doubt.get_or_insert(format!("{w} at {place} makes several of them inside the library"));
                    continue;
                }
                let Some(kind) = made(w) else { continue };
                let why = if !called {
                    Some(format!("{w} is used as a pointer at {place}"))
                } else if inside {
                    Some(format!("{place} is inside an #if"))
                } else {
                    let mut maybe = false;
                    let why = not_once(&src, s, n, i, &mut vec![], &mut maybe);
                    if maybe {
                        out.fewer.insert(kind);
                    }
                    why
                };
                if let Some(why) = why {
                    out.doubts.entry(kind).or_insert(why);
                }
                out.places.entry(kind).or_default().push(place);
            }
        }
    }
    if out.places.is_empty() {
        out.doubt.get_or_insert("no call that makes a node, a publisher or another of them was found".into());
    }
    Ok(out)
}

fn defines(meta: &Value) -> Result<BTreeMap<String, String>, String> {
    let names = meta.get("names").and_then(Value::as_object).ok_or("there is no \"names\" object: this is not a colcon.meta")?;
    let mut m = BTreeMap::new();
    for pkg in ["rmw_microxrcedds", "microxrcedds_client"] {
        let Some(args) = names.get(pkg).and_then(|p| p.get("cmake-args")) else { continue };
        for a in args.as_array().ok_or_else(|| format!("{pkg}: cmake-args is not a list"))? {
            let a = a.as_str().ok_or_else(|| format!("{pkg}: a cmake argument is not text"))?;
            let Some(d) = a.strip_prefix("-D") else { continue };
            let (k, v) = d.split_once('=').ok_or_else(|| format!("{pkg}: {a} has no value"))?;
            let k = k.split(':').next().unwrap_or(k);
            if m.insert(k.to_string(), v.to_string()).is_some_and(|old| old != v) {
                return Err(format!("{k} is set twice with different values"));
            }
        }
    }
    Ok(m)
}

/// Each transport with its profile in the client and the name of its MTU in the client's config.h.
const PROFILES: [(&str, &str, &str); 3] = [("UCLIENT_UDP_TRANSPORT_MTU", "UCLIENT_PROFILE_UDP", "UXR_CONFIG_UDP_TRANSPORT_MTU"), ("UCLIENT_SERIAL_TRANSPORT_MTU", "UCLIENT_PROFILE_SERIAL", "UXR_CONFIG_SERIAL_TRANSPORT_MTU"), ("UCLIENT_CUSTOM_TRANSPORT_MTU", "UCLIENT_PROFILE_CUSTOM_TRANSPORT", "UXR_CONFIG_CUSTOM_TRANSPORT_MTU")];
const HISTORIES: [&str; 2] = ["RMW_UXRCE_STREAM_HISTORY_INPUT", "RMW_UXRCE_STREAM_HISTORY_OUTPUT"];

/// Every `#define NAME VALUE` of the one header with this end of its path. Two copies have to be the same.
fn header(files: &[std::path::PathBuf], end: &str) -> Result<Vec<(String, String)>, String> {
    let mut found: Option<String> = None;
    for f in files.iter().filter(|f| f.ends_with(end)) {
        let text = field::read_text(&f.to_string_lossy())?;
        if found.as_ref().is_some_and(|old| *old != text) {
            return Err(format!("--built: there are several {end} and they differ: name the folder of the library that is linked"));
        }
        found = Some(text);
    }
    let text = found.ok_or_else(|| format!("--built: there is no {end}"))?;
    let defines = text.lines().filter_map(|l| l.trim().strip_prefix("#define ")).map(|l| {
        let (name, value) = l.trim().split_once(char::is_whitespace).unwrap_or((l.trim(), ""));
        (name.to_string(), value.trim().to_string())
    });
    Ok(defines.collect())
}

/// The settings that the library was built with, by the names that colcon.meta has for them.
fn built(folder: &str) -> Result<BTreeMap<String, String>, String> {
    let w = crate::walk::walk(&[folder.to_string()], &[".git"], Some(&["h"][..]))?;
    if let Some(p) = w.problems.first() {
        return Err(format!("--built: {p}"));
    }
    let (rmw, client) = (header(&w.files, "rmw_microxrcedds_c/config.h")?, header(&w.files, "uxr/client/config.h")?);
    let mut m = BTreeMap::new();
    // A name can be written twice, once in each branch of an #if. Only one of them has a number.
    let number = |all: &[(String, String)], name: &str| -> Option<String> {
        let v: BTreeSet<&String> = all.iter().filter(|(n, v)| n == name && v.parse::<i64>().is_ok()).map(|(_, v)| v).collect();
        if v.len() == 1 { v.first().map(|v| v.to_string()) } else { None }
    };
    let has = |all: &[(String, String)], name: &str| all.iter().any(|(n, _)| n == name);
    let on: Vec<&str> = ["udp", "tcp", "serial", "custom"].into_iter().filter(|t| has(&rmw, &format!("RMW_UXRCE_TRANSPORT_{}", t.to_uppercase()))).collect();
    if let [one] = on[..] {
        m.insert("RMW_UXRCE_TRANSPORT".to_string(), one.to_string());
    }
    for key in KINDS.iter().map(|(_, key)| *key).chain(["RMW_UXRCE_MAX_TOPICS"]).chain(HISTORIES) {
        if let Some(v) = number(&rmw, key) {
            m.insert(key.to_string(), v);
        }
    }
    for (mtu, profile, name) in PROFILES {
        let on = has(&client, profile);
        m.insert(profile.to_string(), if on { "ON" } else { "OFF" }.to_string());
        if let Some(v) = number(&client, name).filter(|_| on) {
            m.insert(mtu.to_string(), v);
        }
    }
    Ok(m)
}

fn is_off(v: &str) -> bool {
    ["OFF", "0", "FALSE", "NO"].contains(&v.to_uppercase().as_str())
}

/// Whether the library was built with what colcon.meta writes.
fn same_as_built(written: &BTreeMap<String, String>, built: &BTreeMap<String, String>) -> Line {
    let what = "The library was built with these settings";
    let both = HISTORIES.iter().all(|k| written.get(*k).is_some_and(|v| !v.is_empty()));
    let (mut same, mut other, mut unknown, mut left) = (0, vec![], vec![], vec![]);
    for (key, v) in written {
        // The one history stands for both, unless both are written; one of the two alone does nothing.
        let names: Vec<&str> = match key.as_str() {
            "RMW_UXRCE_STREAM_HISTORY" if both => continue,
            "RMW_UXRCE_STREAM_HISTORY" => HISTORIES.to_vec(),
            k if HISTORIES.contains(&k) && !both => continue,
            // The size of a transport that is not in the library.
            k if PROFILES.iter().any(|(mtu, profile, _)| *mtu == k && built.get(*profile).is_some_and(|p| p == "OFF")) => continue,
            k if k == "RMW_UXRCE_TRANSPORT" || k == "RMW_UXRCE_MAX_TOPICS" || HISTORIES.contains(&k) || KINDS.iter().any(|x| x.1 == k) || PROFILES.iter().any(|x| x.0 == k || x.1 == k) => vec![k],
            k => {
                if k.starts_with("RMW_UXRCE_") || k.starts_with("UCLIENT_") {
                    left.push(k);
                }
                continue;
            }
        };
        for name in names {
            match built.get(name) {
                None => unknown.push(name.to_string()),
                Some(b) if PROFILES.iter().any(|x| x.1 == name) && is_off(b) == is_off(v) || b == v => same += 1,
                Some(b) => other.push(format!("{key}={v} is written and the library has {b}")),
            }
        }
    }
    if !other.is_empty() {
        Line::new(verdict(what, None, other.join(", "), None, None, "", answer(false)), "build the library again")
    } else if !unknown.is_empty() {
        Line::open(what, format!("the config.h files do not say {}", unknown.join(", ")))
    } else if same == 0 {
        Line::open(what, "colcon.meta writes none of the settings that are held here")
    } else {
        Line::new(verdict(what, None, format!("{same} are the same{}", if left.is_empty() { String::new() } else { format!(", not compared: {}", left.join(", ")) }), None, None, "", answer(true)), "")
    }
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["transport", "need", "message", "code", "built"], &["json", "best-effort"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let meta: Value = serde_json::from_str(&field::read_text(path)?).map_err(|e| format!("{}: not JSON: {e}", field::name_of(path)))?;
    let written = defines(&meta)?;
    let from_build = o.one("built")?.map(built).transpose()?;
    let set = from_build.as_ref().unwrap_or(&written);
    let transport = o.need("transport", USAGE)?;
    if !["serial", "udp", "custom"].contains(&transport) {
        return Err(format!("--transport {transport}: write serial, udp or custom"));
    }
    let code: Vec<String> = o.many("code").iter().map(|p| p.to_string()).collect();
    if code.is_empty() == o.one("need")?.is_none() {
        return Err(format!("give --code or --need, one of them\n\n{USAGE}"));
    }
    let counted = if code.is_empty() { None } else { Some(count(&code)?) };
    let mut need: BTreeMap<&str, u64> = BTreeMap::new();
    if let Some(c) = &counted {
        need.extend(KINDS.iter().map(|(k, _)| (*k, c.places.get(k).map_or(0, Vec::len) as u64)));
    }
    for w in o.one("need")?.into_iter().flat_map(|n| n.split(',')) {
        let (k, v) = w.split_once('=').ok_or_else(|| format!("--need: \"{w}\" is not KIND=N"))?;
        let (k, _) = KINDS.iter().find(|(n, _)| *n == k.trim()).ok_or_else(|| format!("--need: {k} is not known"))?;
        let v: u64 = v.trim().parse().map_err(|_| format!("--need {k}: {v} is not a whole number"))?;
        if need.insert(k, v).is_some() {
            return Err(format!("--need: {k} is there twice"));
        }
    }
    let message: u64 = o.need("message", USAGE)?.parse().ok().filter(|v| *v > 0).ok_or("--message: a size in bytes above 0")?;
    let mut lines: Vec<Line> = from_build.iter().map(|b| same_as_built(&written, b)).collect();
    match set.get("RMW_UXRCE_TRANSPORT") {
        None => lines.push(Line::open("Transport", "RMW_UXRCE_TRANSPORT is not set")),
        Some(t) => lines.push(Line::new(verdict("Transport", None, format!("RMW_UXRCE_TRANSPORT={t}, the firmware uses {transport}"), None, None, "", answer(t == transport)), "")),
    }
    let profile = match transport {
        "serial" => "UCLIENT_PROFILE_SERIAL",
        "udp" => "UCLIENT_PROFILE_UDP",
        _ => "UCLIENT_PROFILE_CUSTOM_TRANSPORT",
    };
    if let Some(v) = set.get(profile).filter(|v| is_off(v)) {
        lines.push(Line::new(verdict("The client has the transport", None, format!("{profile}={v}"), None, None, "", answer(false)), ""));
    }
    if let Some(c) = &counted {
        let what = "The code uses this transport";
        lines.push(match (&c.custom, transport == "custom") {
            (Some(at), yes) => Line::new(verdict(what, None, format!("a custom transport is set at {at}"), None, None, "", answer(yes)), ""),
            (None, _) if c.custom_if.is_some() => Line::open(what, format!("a custom transport is set inside an #if at {}", c.custom_if.clone().unwrap_or_default())),
            (None, true) => Line::open(what, "no call that sets a custom transport was found"),
            (None, false) if c.doubt.is_some() => Line::open(what, c.doubt.clone().unwrap_or_default()),
            (None, false) => Line::new(verdict(what, None, "no custom transport is set".into(), None, None, "", answer(true)), ""),
        });
    }
    let number = |k: &str| -> Result<u64, String> {
        let v = set.get(k).ok_or_else(|| format!("{k} is not set"))?;
        v.parse().map_err(|_| format!("{k}={v} is not a whole number"))
    };
    let fewer = |kinds: &[&str]| counted.as_ref().is_some_and(|c| kinds.iter().any(|k| c.fewer.contains(k)));
    for (kind, key) in KINDS {
        let what = format!("Room for {kind}");
        let doubt = counted.as_ref().and_then(|c| c.doubt.as_ref().or_else(|| c.doubts.get(kind)));
        if let Some(why) = doubt {
            lines.push(Line::open(&what, format!("{} found in the code, and the real number is not known: {why}", need.get(kind).copied().unwrap_or(0))));
            continue;
        }
        lines.push(match (need.get(kind), number(key)) {
            (None, _) => Line::open(&what, format!("--need does not say how many {kind}")),
            (_, Err(e)) => Line::open(&what, e),
            (Some(n), Ok(have)) if *n > have && fewer(&[kind]) => Line::open(&what, format!("{n} are made in the code and {key}={have}, but not all of them may be there at one time")),
            (Some(n), Ok(have)) => Line::new(verdict(&what, None, format!("needs {n}, {key}={have}"), None, None, "", answer(*n <= have)), ""),
        });
    }
    // Written, it is a limit of its own for the topics of publishers and subscriptions; -1 is their sum.
    if let Some(v) = set.get("RMW_UXRCE_MAX_TOPICS").filter(|v| *v != "-1") {
        let sure = counted.as_ref().is_none_or(|c| c.doubt.is_none() && !c.doubts.contains_key("publishers") && !c.doubts.contains_key("subscriptions"));
        let topics = need.get("publishers").zip(need.get("subscriptions")).map(|(a, b)| a.saturating_add(*b));
        lines.push(match (topics.filter(|_| sure), v.parse::<u64>()) {
            (Some(n), Ok(have)) if n > have && fewer(&["publishers", "subscriptions"]) => Line::open("Room for topics", format!("{n} are made in the code and RMW_UXRCE_MAX_TOPICS={have}, but not all of them may be there at one time")),
            (Some(n), Ok(have)) => Line::new(verdict("Room for topics", None, format!("needs {n}, RMW_UXRCE_MAX_TOPICS={have}"), None, None, "", answer(n <= have)), ""),
            _ => Line::open("Room for topics", format!("RMW_UXRCE_MAX_TOPICS={v}, and how many are needed is not known")),
        });
    }
    let mtu_key = format!("UCLIENT_{}_TRANSPORT_MTU", transport.to_uppercase());
    let reliable = !o.flag("best-effort");
    // Two histories count when both are written, and the one for all when not.
    let history = if !reliable {
        Ok(1)
    } else if HISTORIES.iter().all(|k| set.get(*k).is_some_and(|v| !v.is_empty())) {
        number(HISTORIES[0]).and_then(|a| number(HISTORIES[1]).map(|b| a.min(b)))
    } else {
        number("RMW_UXRCE_STREAM_HISTORY")
    };
    let limit = history.and_then(|h| number(&mtu_key).and_then(|m| m.checked_mul(h).ok_or_else(|| "too large".to_string())).map(|l| (l, h.saturating_mul(16).saturating_add(64))));
    let what = format!("A {message} byte message fits a {} stream", if reliable { "reliable" } else { "best-effort" });
    lines.push(match limit {
        Err(e) => Line::open(&what, e),
        Ok((l, _)) if message > l => Line::new(verdict(&what, None, format!("the stream holds {l} bytes"), None, None, "", answer(false)), ""),
        Ok((l, room)) if message.saturating_add(room) > l => Line::open(&what, format!("within {room} bytes of the {l} of the stream, and the headers take some of it")),
        Ok((l, _)) => Line::new(verdict(&what, None, format!("the stream holds {l} bytes"), None, None, "", answer(true)), ""),
    });
    let mut facts: Vec<(String, String)> = set.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    facts.extend(counted.iter().flat_map(|c| &c.places).map(|(kind, at)| (format!("{kind} in the code"), at.join(", "))));
    let mut notes = vec![if from_build.is_some() { "the config.h files are taken to be those of the library that is linked; the RAM these take is in the Size page" } else { "only what colcon.meta writes is read: the library must have been rebuilt after the last change (--built holds it against the library); the RAM these take is in the Size page" }.to_string()];
    if counted.is_some() {
        notes.push("only the files given with --code are counted: give every folder of your own that makes nodes, publishers or services".into());
    }
    let out = Out { title: "micro-ROS transport and memory settings".into(), head: vec![], facts, lines, notes, differs: false };
    Ok(field::finish(&out, o.flag("json")))
}
