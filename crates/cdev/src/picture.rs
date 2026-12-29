//! A drawing of memory for learners: a box for each variable, array, struct and heap block, and an arrow for each
//! pointer. It reads the stopped program through the debugger and never changes it.

use std::collections::{HashSet, VecDeque};

use crate::debug::{Debugger, Variable, is_pointer};

/// How far pointers are followed, and how many boxes are drawn.
const DEPTH: u32 = 12;
const BOXES: usize = 60;
const ELEMENTS: usize = 32;
/// Elements drawn of a heap block, whose length C does not know.
const HEAP_ELEMENTS: u64 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    Stack,
    Heap,
    /// Global variables, static ones, and text in quotes.
    Static,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointer {
    /// Not a pointer at all.
    No,
    Null,
    Good,
    /// It holds an address that is not safe to use. A note says why.
    Dangling,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemPicture {
    pub nodes: Vec<Node>,
    /// Sentences about what is seen: lists, trees, pointers that lead nowhere.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// The place in `nodes`.
    pub id: usize,
    /// A variable as C declares it, such as `int nums[4]`. Only the type for a block without a name.
    pub title: String,
    pub fields: Vec<Field>,
    pub place: Area,
    pub address: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// Empty when the box holds a single value.
    pub name: String,
    pub value: String,
    /// The box the arrow ends at.
    pub points_to: Option<usize>,
    /// The field in that box, for a pointer into the middle.
    pub points_to_field: Option<usize>,
    pub pointer: Pointer,
    pub changed: bool,
    /// malloc rounds sizes up, so this last part may be room the program never asked for.
    pub spare: bool,
}

/// What the drawing needs from a stopped program.
pub(crate) trait Memory {
    /// The variables in sight, and true for the global ones.
    fn variables(&self) -> Vec<(Variable, bool)>;
    fn parts(&self, reference: i64) -> Vec<Variable>;
    fn evaluate(&self, expression: &str) -> Result<Variable, String>;
    fn read(&self, address: u64, len: usize) -> Option<Vec<u8>>;
    /// The part of the stack in use.
    fn stack(&self) -> Option<(u64, u64)>;
    fn is_static(&self, address: u64) -> bool;
    fn is_freed(&self, address: u64) -> bool;
}

struct Frame<'a>(&'a Debugger, i64);

impl Memory for Frame<'_> {
    fn variables(&self) -> Vec<(Variable, bool)> {
        let mut out = Vec::new();
        for scope in self.0.scopes(self.1) {
            let global = scope.name.starts_with("Global") || scope.name.starts_with("Static");
            if global || scope.name.starts_with("Arg") || scope.name.starts_with("Local") {
                out.extend(
                    self.0
                        .variables(scope.reference)
                        .into_iter()
                        .map(|v| (v, global)),
                );
            }
        }
        out
    }
    fn parts(&self, reference: i64) -> Vec<Variable> {
        self.0.variables(reference)
    }
    fn evaluate(&self, expression: &str) -> Result<Variable, String> {
        self.0.evaluate(expression, self.1)
    }
    fn read(&self, address: u64, len: usize) -> Option<Vec<u8>> {
        self.0
            .read_memory(address, len)
            .ok()
            .filter(|b| b.len() == len)
    }
    fn stack(&self) -> Option<(u64, u64)> {
        self.0.stack_range(self.1)
    }
    fn is_static(&self, address: u64) -> bool {
        self.0.is_static(address, self.1)
    }
    fn is_freed(&self, address: u64) -> bool {
        self.0.is_freed(address, self.1)
    }
}

/// Draws what one frame can see. `frame` is the id from [`Debugger::stack`].
pub fn draw(debugger: &Debugger, frame: i64) -> MemPicture {
    draw_from(&Frame(debugger, frame))
}

/// A box with what is needed to find what points into it.
struct Drawn {
    node: Node,
    size: u64,
    /// Where each field lives.
    places: Vec<Option<u64>>,
    /// The C type, for finding lists.
    type_name: String,
}

/// An arrow still to be drawn.
struct Open {
    node: usize,
    field: usize,
    target: Variable,
    depth: u32,
    /// How the notes call it.
    name: String,
    /// Maybe nobody set it, so a bad address here is no mistake.
    spare: bool,
}

struct Drawing<'a> {
    memory: &'a dyn Memory,
    boxes: Vec<Drawn>,
    open: VecDeque<Open>,
    notes: Vec<String>,
    stack: Option<(u64, u64)>,
    cut: bool,
}

pub(crate) fn draw_from(memory: &dyn Memory) -> MemPicture {
    let mut drawing = Drawing {
        memory,
        boxes: vec![],
        open: VecDeque::new(),
        notes: vec![],
        stack: memory.stack(),
        cut: false,
    };
    for (variable, global) in memory.variables() {
        if drawing.boxes.len() >= BOXES {
            drawing.cut = true;
            break;
        }
        // A static variable inside a function is listed with the locals, but it does not live on the stack.
        let place = if global
            || variable
                .address
                .is_some_and(|a| drawing.stack.is_some() && !drawing.on_stack(a))
        {
            Area::Static
        } else {
            Area::Stack
        };
        let title = declare(&variable.type_name, &variable.name);
        drawing.add(title, &variable, place, 0, &variable.name);
    }
    // Every named variable has its box by now, so an arrow to one of them finds it.
    while let Some(open) = drawing.open.pop_front() {
        drawing.follow(open);
    }
    drawing.shapes();
    if drawing.cut {
        drawing
            .notes
            .push("There is more than fits here, so some pointers were not followed.".into());
    }
    MemPicture {
        nodes: drawing.boxes.into_iter().map(|b| b.node).collect(),
        notes: drawing.notes,
    }
}

impl Drawing<'_> {
    fn on_stack(&self, address: u64) -> bool {
        self.stack
            .is_some_and(|(start, end)| (start..end).contains(&address))
    }

    /// Draws one box and queues its arrows. `name` is how notes call it.
    fn add(
        &mut self,
        title: String,
        whole: &Variable,
        place: Area,
        depth: u32,
        name: &str,
    ) -> usize {
        let id = self.boxes.len();
        let mut parts = Vec::new();
        self.flatten(whole, "", 0, &mut parts);
        let mut size = parts.len() as u64;
        if whole.address.is_some()
            && let Ok(found) = self
                .memory
                .evaluate(&format!("sizeof({})", whole.expression))
        {
            size = found.value.parse().unwrap_or(size);
        }
        let mut fields = Vec::new();
        for (i, (label, part)) in parts.iter().enumerate() {
            fields.push(self.field(label.clone(), part));
            let path = match label.as_str() {
                "" => name.to_string(),
                l if l.starts_with('[') => format!("{name}{l}"),
                l => name
                    .strip_prefix('*')
                    .map_or(format!("{name}.{l}"), |p| format!("{p}->{l}")),
            };
            if fields[i].pointer == Pointer::Good {
                self.open.push_back(Open {
                    node: id,
                    field: i,
                    target: part.clone(),
                    depth,
                    name: path,
                    spare: false,
                });
            }
        }
        let places = parts.iter().map(|(_, p)| p.address).collect();
        let node = Node {
            id,
            title,
            fields,
            place,
            address: whole.address,
        };
        self.boxes.push(Drawn {
            node,
            size,
            places,
            type_name: whole.type_name.clone(),
        });
        id
    }

    fn field(&self, name: String, part: &Variable) -> Field {
        let (value, pointer) = if is_pointer(&part.type_name) {
            match part.points_to {
                Some(0) => ("NULL".to_string(), Pointer::Null),
                Some(address) => (format!("{address:#x}"), Pointer::Good),
                None => (part.value.clone(), Pointer::No),
            }
        } else {
            (part.value.clone(), Pointer::No)
        };
        Field {
            name,
            value,
            points_to: None,
            points_to_field: None,
            pointer,
            changed: part.changed,
            spare: false,
        }
    }

    /// One entry for each value inside: `x`, `pos.y`, `[2]`, `row[1]`. Text stays in one piece.
    fn flatten(&self, part: &Variable, label: &str, level: u32, out: &mut Vec<(String, Variable)>) {
        let compound = part.reference != 0 && !is_pointer(&part.type_name) && !is_text(part);
        if !compound || level > 3 || is_library(&part.type_name) {
            out.push((label.to_string(), part.clone()));
            return;
        }
        let parts = self.memory.parts(part.reference);
        let count = parts.len();
        for inner in parts.into_iter().take(ELEMENTS) {
            if out.len() >= ELEMENTS * 2 {
                return;
            }
            let label = if label.is_empty() || inner.name.starts_with('[') {
                format!("{label}{}", inner.name)
            } else {
                format!("{label}.{}", inner.name)
            };
            self.flatten(&inner, &label, level + 1, out);
        }
        if count > ELEMENTS {
            let more = Variable {
                value: format!("{} more", count - ELEMENTS),
                ..Variable::default()
            };
            out.push((format!("{label}[…]"), more));
        }
    }

    fn follow(&mut self, open: Open) {
        let Some(address) = open.target.points_to else {
            return;
        };
        // Code has no box to draw.
        if open.target.type_name.contains("(*)(") {
            return;
        }
        if let Some((node, field)) = self.box_at(address) {
            return self.join(&open, node, field);
        }
        if self
            .stack
            .is_some_and(|(start, _)| address < start && start - address < 1024 * 1024)
        {
            return self.dangling(
                &open,
                "points to a local variable of a function that has returned",
            );
        }
        let Some(first) = self
            .memory
            .read(address, 1)
            .and_then(|b| b.first().copied())
        else {
            return self.dangling(
                &open,
                "holds an address this program cannot read. It may not have been set yet",
            );
        };
        let place = if self.on_stack(address) {
            Area::Stack
        } else if self.memory.is_static(address) {
            Area::Static
        } else {
            Area::Heap
        };
        if place == Area::Heap && self.memory.is_freed(address) {
            return self.dangling(&open, "points to a block that was freed");
        }
        let pointee = pointee(&open.target.type_name);
        if matches!(bare(&pointee).as_str(), "void" | "") {
            return;
        }
        if open.depth >= DEPTH || self.boxes.len() >= BOXES {
            self.cut = true;
            return;
        }
        let depth = open.depth + 1;
        let expression = open.target.expression.clone();
        if bare(&pointee) == "char" {
            let value = self.text(address, first);
            let node = self.boxes.len();
            let field = Field {
                name: String::new(),
                value,
                points_to: None,
                points_to_field: None,
                pointer: Pointer::No,
                changed: false,
                spare: false,
            };
            let size = field.value.len() as u64;
            let node_ = Node {
                id: node,
                title: "text".into(),
                fields: vec![field],
                place,
                address: Some(address),
            };
            self.boxes.push(Drawn {
                node: node_,
                size,
                places: vec![Some(address)],
                type_name: "char".into(),
            });
            return self.join(&open, node, None);
        }
        let Ok(mut whole) = self.memory.evaluate(&format!("*({expression})")) else {
            return self.dangling(&open, "holds an address that does not work for its type");
        };
        whole.address = Some(address);
        if is_library(&whole.type_name) {
            // The inside of a FILE is the library's business.
            (whole.reference, whole.value) = (0, "from the C library".into());
        }
        let name = format!("*{}", open.name);
        let node = self.add(bare_keep(&pointee), &whole, place, depth, &name);
        self.join(&open, node, None);
        if place == Area::Heap {
            self.more_elements(node, &expression, depth, &open.name);
        }
    }

    /// glibc keeps the room of a block right before it. That tells how many elements a dynamic array may have.
    fn more_elements(&mut self, node: usize, expression: &str, depth: u32, name: &str) {
        let Some(drawn) = self.boxes.get(node) else {
            return;
        };
        let (Some(address), size) = (drawn.node.address, drawn.size) else {
            return;
        };
        // A node that links to its own kind stands alone. Its spare room is not a second node.
        let links = drawn.node.fields.iter().any(|f| f.pointer != Pointer::No);
        if size == 0
            || address < 8
            || (links && drawn.node.fields.len() > 1)
            || is_library(&drawn.type_name)
        {
            return;
        }
        let Some(bytes) = self
            .memory
            .read(address - 8, 8)
            .and_then(|b| <[u8; 8]>::try_from(b).ok())
        else {
            return;
        };
        let chunk = u64::from_le_bytes(bytes) & !7;
        if chunk % 16 != 0 || !(32..1 << 30).contains(&chunk) {
            return;
        }
        let room = chunk - 8;
        let count = (room / size).min(HEAP_ELEMENTS);
        if count < 2 {
            return;
        }
        // malloc adds at most 15 bytes, and gives 24 for anything smaller.
        let asked = if room > 24 { room - 15 } else { 1 };
        // One small struct in a block of 24 bytes is the usual case. A made-up second one would only confuse.
        if drawn.node.fields.len() > 1 && asked < 2 * size {
            return;
        }
        let mut fields = Vec::new();
        let mut places = Vec::new();
        for i in 0..count {
            let Ok(element) = self.memory.evaluate(&format!("({expression})[{i}]")) else {
                break;
            };
            let mut parts = Vec::new();
            self.flatten(&element, &format!("[{i}]"), 0, &mut parts);
            for (label, part) in parts {
                let spare = i > 0 && (i + 1) * size > asked;
                let field = Field {
                    spare,
                    ..self.field(label.clone(), &part)
                };
                if field.pointer == Pointer::Good {
                    self.open.push_back(Open {
                        node,
                        field: fields.len(),
                        target: part.clone(),
                        depth,
                        name: format!("{name}{label}"),
                        spare,
                    });
                }
                fields.push(field);
                places.push(part.address);
            }
        }
        if fields.is_empty() {
            return;
        }
        // The arrows of the single element that was drawn first are in the queue again, with the new places.
        let before = self.boxes[node].node.fields.len();
        let mut skip = before;
        self.open.retain(|o| {
            let old = o.node == node && skip > 0 && o.name.starts_with('*');
            skip -= usize::from(old);
            !old
        });
        if room / size > HEAP_ELEMENTS {
            self.notes.push(format!("The block behind `{name}` has room for about {} elements. The first {HEAP_ELEMENTS} are drawn.", room / size));
        }
        let drawn = &mut self.boxes[node];
        drawn.node.fields = fields;
        drawn.places = places;
        drawn.size = room;
    }

    fn text(&self, address: u64, first: u8) -> String {
        let mut bytes = vec![first];
        // One short read can cross into memory that is not there, so it goes in small steps.
        while bytes.len() < 64 && !bytes.contains(&0) {
            let Some(next) = self
                .memory
                .read(address + bytes.len() as u64, 8)
                .or_else(|| self.memory.read(address + bytes.len() as u64, 1))
            else {
                break;
            };
            bytes.extend(next);
        }
        let end = bytes.iter().position(|&b| b == 0);
        let shown = String::from_utf8_lossy(&bytes[..end.unwrap_or(bytes.len())])
            .escape_debug()
            .to_string();
        if end.is_some() {
            format!("\"{shown}\"")
        } else {
            format!("\"{shown}…")
        }
    }

    /// The box this address falls in, and the field when it is not the start of the box.
    fn box_at(&self, address: u64) -> Option<(usize, Option<usize>)> {
        let found = self.boxes.iter().position(|b| {
            b.node
                .address
                .is_some_and(|a| address >= a && address < a + b.size.max(1))
        })?;
        let drawn = &self.boxes[found];
        // The last field that starts at or before the address.
        let field = drawn
            .places
            .iter()
            .enumerate()
            .filter(|(_, p)| p.is_some_and(|p| p <= address))
            .map(|(i, _)| i)
            .next_back();
        let start = drawn.node.address == Some(address);
        Some((found, if start { None } else { field }))
    }

    fn join(&mut self, open: &Open, node: usize, field: Option<usize>) {
        if let Some(from) = self
            .boxes
            .get_mut(open.node)
            .and_then(|b| b.node.fields.get_mut(open.field))
        {
            (from.points_to, from.points_to_field) = (Some(node), field);
        }
    }

    fn dangling(&mut self, open: &Open, why: &str) {
        if let Some(from) = self
            .boxes
            .get_mut(open.node)
            .and_then(|b| b.node.fields.get_mut(open.field))
        {
            from.pointer = if open.spare {
                Pointer::No
            } else {
                Pointer::Dangling
            };
        }
        if open.spare {
            return;
        }
        self.notes.push(format!("`{}` {why}.", open.name));
    }

    /// Finds lists and trees, starting from pointers that are not part of one.
    fn shapes(&mut self) {
        let mut told = HashSet::new();
        for start in 0..self.boxes.len() {
            for f in 0..self.boxes[start].node.fields.len() {
                let field = &self.boxes[start].node.fields[f];
                let Some(first) = field.points_to else {
                    continue;
                };
                let links = self.links(first);
                if links.is_empty() || self.links(start).contains(&f) || !told.insert(first) {
                    continue;
                }
                let name = match (self.name_of(start), field.name.as_str()) {
                    (n, "") => n,
                    (n, l) if l.starts_with('[') => format!("{n}{l}"),
                    (n, l) => format!("{n}.{l}"),
                };
                let names: Vec<String> = links
                    .iter()
                    .map(|l| self.boxes[first].node.fields[*l].name.clone())
                    .collect();
                let nodes = self.reach(first, &links);
                told.extend(&nodes);
                let count = if nodes.len() == 1 {
                    "1 node".to_string()
                } else {
                    format!("{} nodes", nodes.len())
                };
                let target =
                    |n: usize, l: usize| self.boxes[n].node.fields.get(l).and_then(|f| f.points_to);
                self.notes.push(match links.as_slice() {
                    [next] => {
                        let circle = nodes.iter().all(|n| target(*n, *next).is_some());
                        let end = if circle {
                            " It leads back into itself."
                        } else {
                            ""
                        };
                        format!(
                            "`{name}` starts a linked list of {count}, joined by `{}`.{end}",
                            names[0]
                        )
                    }
                    // In a list with links both ways, going forward and back ends where it began.
                    [a, b]
                        if nodes.len() > 1
                            && nodes.iter().all(|n| {
                                target(*n, *a).is_none_or(|m| target(m, *b) == Some(*n))
                                    && target(*n, *b).is_none_or(|m| target(m, *a) == Some(*n))
                            }) =>
                    {
                        format!(
                            "`{name}` is in a list of {count} with links both ways, `{}` and `{}`.",
                            names[0], names[1]
                        )
                    }
                    _ => format!(
                        "`{name}` starts a tree of {count}, joined by `{}`.",
                        names.join("` and `")
                    ),
                });
            }
        }
    }

    fn name_of(&self, node: usize) -> String {
        let title = &self.boxes[node].node.title;
        let end = title.find('[').unwrap_or(title.len());
        title[..end]
            .rsplit([' ', '*'])
            .next()
            .unwrap_or(title)
            .to_string()
    }

    /// The fields of this box that can point to another box of its own kind.
    fn links(&self, node: usize) -> Vec<usize> {
        let drawn = &self.boxes[node];
        let labels = |b: &Drawn| {
            b.node
                .fields
                .iter()
                .map(|f| f.name.clone())
                .collect::<Vec<_>>()
        };
        let own = labels(drawn);
        let fields = drawn.node.fields.iter().enumerate();
        let same_kind = |f: &Field| {
            f.points_to
                .is_some_and(|t| own.len() > 1 && labels(&self.boxes[t]) == own)
        };
        // A last node has only NULL links, so it is judged by the others of its type.
        let found: Vec<usize> = fields
            .filter(|(_, f)| same_kind(f))
            .map(|(i, _)| i)
            .collect();
        let all = self
            .boxes
            .iter()
            .filter(|b| own.len() > 1 && labels(b) == own);
        let from_others = all.flat_map(|b| {
            b.node
                .fields
                .iter()
                .enumerate()
                .filter(|(_, f)| f.points_to.is_some_and(|t| labels(&self.boxes[t]) == own))
                .map(|(i, _)| i)
        });
        let mut out: Vec<usize> = found.into_iter().chain(from_others).collect();
        out.sort_unstable();
        out.dedup();
        // A link that is NULL everywhere is still one when it is called like one.
        for (i, field) in drawn.node.fields.iter().enumerate() {
            let known = matches!(field.name.as_str(), "next" | "prev" | "left" | "right");
            if known && field.pointer == Pointer::Null && !out.contains(&i) {
                out.push(i);
            }
        }
        out.sort_unstable();
        out
    }

    fn reach(&self, first: usize, links: &[usize]) -> Vec<usize> {
        let mut seen = vec![first];
        let mut at = 0;
        while at < seen.len() {
            for link in links {
                let next = self.boxes[seen[at]]
                    .node
                    .fields
                    .get(*link)
                    .and_then(|f| f.points_to);
                if let Some(next) = next.filter(|n| !seen.contains(n)) {
                    seen.push(next);
                }
            }
            at += 1;
        }
        seen
    }
}

/// `int [4]` and `nums` make `int nums[4]`, as a person writes it.
fn declare(type_name: &str, name: &str) -> String {
    let type_name = type_name.trim();
    if let Some((before, after)) = type_name.split_once("(*") {
        return format!("{before}(*{name}{after}");
    }
    let (base, sizes) = type_name
        .find('[')
        .map_or((type_name, ""), |i| type_name.split_at(i));
    let base = base.trim_end();
    let gap = if base.ends_with('*') { "" } else { " " };
    format!("{base}{gap}{name}{sizes}")
}

/// The type behind a pointer type.
fn pointee(type_name: &str) -> String {
    let plain = type_name.trim().trim_end_matches("const").trim_end();
    if let Some((before, after)) = plain.split_once("(*)") {
        return format!("{before}{after}").trim().to_string();
    }
    plain
        .strip_suffix('*')
        .unwrap_or(plain)
        .trim_end()
        .to_string()
}

fn bare(type_name: &str) -> String {
    let words = type_name
        .split_whitespace()
        .filter(|w| !matches!(*w, "const" | "volatile" | "struct" | "unsigned" | "signed"));
    words.collect::<Vec<_>>().join(" ")
}

fn bare_keep(type_name: &str) -> String {
    type_name
        .split_whitespace()
        .filter(|w| !matches!(*w, "const" | "volatile"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A char array, which both debuggers show as text.
fn is_text(part: &Variable) -> bool {
    part.type_name.contains("char") && part.type_name.ends_with(']') && !part.value.is_empty()
}

fn is_library(type_name: &str) -> bool {
    matches!(
        bare(type_name).as_str(),
        "FILE" | "_IO_FILE" | "__sFILE" | "DIR" | "__dirstream" | "_iobuf"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A small made-up memory, so the drawing is checked without a debugger.
    #[derive(Default)]
    struct Fake {
        variables: Vec<Variable>,
        parts: HashMap<i64, Vec<Variable>>,
        values: HashMap<String, Variable>,
        freed: Vec<u64>,
    }

    impl Memory for Fake {
        fn variables(&self) -> Vec<(Variable, bool)> {
            self.variables.iter().map(|v| (v.clone(), false)).collect()
        }
        fn parts(&self, reference: i64) -> Vec<Variable> {
            self.parts.get(&reference).cloned().unwrap_or_default()
        }
        fn evaluate(&self, expression: &str) -> Result<Variable, String> {
            if expression.starts_with("sizeof") {
                return Ok(Variable {
                    value: "16".into(),
                    ..Variable::default()
                });
            }
            self.values
                .get(expression)
                .cloned()
                .ok_or_else(|| "no".into())
        }
        fn read(&self, address: u64, len: usize) -> Option<Vec<u8>> {
            (address > 0x1000).then(|| vec![0; len])
        }
        fn stack(&self) -> Option<(u64, u64)> {
            Some((0x7000_0000, 0x7080_0000))
        }
        fn is_static(&self, _: u64) -> bool {
            false
        }
        fn is_freed(&self, address: u64) -> bool {
            self.freed.contains(&address)
        }
    }

    fn pointer(name: &str, expression: &str, at: u64, to: u64) -> Variable {
        Variable {
            name: name.into(),
            type_name: "struct node *".into(),
            address: Some(at),
            points_to: Some(to),
            expression: expression.into(),
            ..Variable::default()
        }
    }

    fn node(fake: &mut Fake, expression: &str, reference: i64, at: u64, links: &[(&str, u64)]) {
        let whole = Variable {
            type_name: "struct node".into(),
            reference,
            address: Some(at),
            expression: expression.into(),
            ..Variable::default()
        };
        fake.values.insert(expression.into(), whole);
        let mut parts = vec![Variable {
            name: "value".into(),
            value: "1".into(),
            type_name: "int".into(),
            address: Some(at),
            ..Variable::default()
        }];
        for (i, (name, to)) in links.iter().enumerate() {
            parts.push(pointer(
                name,
                &format!("({expression}).{name}"),
                at + 8 + i as u64 * 8,
                *to,
            ));
        }
        fake.parts.insert(reference, parts);
    }

    #[test]
    fn a_list_that_bites_its_tail_ends() {
        let mut fake = Fake {
            variables: vec![pointer("head", "head", 0x7000_0010, 0x2000)],
            ..Fake::default()
        };
        node(&mut fake, "*(head)", 1, 0x2000, &[("next", 0x3000)]);
        node(
            &mut fake,
            "*((*(head)).next)",
            2,
            0x3000,
            &[("next", 0x2000)],
        );
        let picture = draw_from(&fake);
        assert_eq!(picture.nodes.len(), 3, "{picture:#?}");
        assert_eq!(picture.nodes[2].fields[1].points_to, Some(1));
        assert_eq!(
            picture.notes,
            [
                "`head` starts a linked list of 2 nodes, joined by `next`. It leads back into itself."
            ]
        );
    }

    #[test]
    fn trees_and_lists_with_two_links_are_told_apart() {
        let mut fake = Fake {
            variables: vec![pointer("root", "root", 0x7000_0010, 0x2000)],
            ..Fake::default()
        };
        node(
            &mut fake,
            "*(root)",
            1,
            0x2000,
            &[("left", 0x3000), ("right", 0x4000)],
        );
        node(
            &mut fake,
            "*((*(root)).left)",
            2,
            0x3000,
            &[("left", 0), ("right", 0)],
        );
        node(
            &mut fake,
            "*((*(root)).right)",
            3,
            0x4000,
            &[("left", 0), ("right", 0)],
        );
        assert_eq!(
            draw_from(&fake).notes,
            ["`root` starts a tree of 3 nodes, joined by `left` and `right`."]
        );

        let mut fake = Fake {
            variables: vec![pointer("head", "head", 0x7000_0010, 0x2000)],
            ..Fake::default()
        };
        node(
            &mut fake,
            "*(head)",
            1,
            0x2000,
            &[("next", 0x3000), ("prev", 0)],
        );
        node(
            &mut fake,
            "*((*(head)).next)",
            2,
            0x3000,
            &[("next", 0), ("prev", 0x2000)],
        );
        assert_eq!(
            draw_from(&fake).notes,
            ["`head` is in a list of 2 nodes with links both ways, `next` and `prev`."]
        );
    }

    #[test]
    fn bad_pointers_are_marked_with_the_reason() {
        let fake = Fake {
            variables: vec![
                pointer("none", "none", 0x7000_0010, 0),
                pointer("wild", "wild", 0x7000_0018, 0x10),
                pointer("gone", "gone", 0x7000_0020, 0x5000),
                pointer("late", "late", 0x7000_0028, 0x6fff_fff0),
            ],
            freed: vec![0x5000],
            ..Fake::default()
        };
        let picture = draw_from(&fake);
        let marks: Vec<Pointer> = picture.nodes.iter().map(|n| n.fields[0].pointer).collect();
        assert_eq!(
            marks,
            [
                Pointer::Null,
                Pointer::Dangling,
                Pointer::Dangling,
                Pointer::Dangling
            ]
        );
        assert_eq!(picture.nodes[0].fields[0].value, "NULL");
        assert_eq!(picture.notes.len(), 3);
        assert!(
            picture.notes[0].contains("`wild`")
                && picture.notes[1].contains("was freed")
                && picture.notes[2].contains("has returned"),
            "{:?}",
            picture.notes
        );
    }

    #[test]
    fn a_very_long_list_is_cut() {
        let mut fake = Fake {
            variables: vec![pointer("head", "head", 0x7000_0010, 0x2000)],
            ..Fake::default()
        };
        let mut expression = "*(head)".to_string();
        for i in 0..100 {
            let at = 0x2000 + i * 0x100;
            node(
                &mut fake,
                &expression,
                i as i64 + 1,
                at,
                &[("next", at + 0x100)],
            );
            expression = format!("*(({expression}).next)");
        }
        let picture = draw_from(&fake);
        assert_eq!(picture.nodes.len(), 1 + DEPTH as usize);
        assert!(picture.notes.last().unwrap().contains("more than fits"));
    }

    #[test]
    fn declarations_read_like_c() {
        assert_eq!(declare("int [4]", "nums"), "int nums[4]");
        assert_eq!(declare("Node *", "head"), "Node *head");
        assert_eq!(declare("struct point", "p"), "struct point p");
        assert_eq!(declare("int (*)(int)", "f"), "int (*f)(int)");
        assert_eq!(declare("char *[3]", "words"), "char *words[3]");
        assert_eq!(
            (pointee("Node *"), pointee("int (*)[4]"), pointee("char **")),
            ("Node".into(), "int [4]".into(), "char *".into())
        );
    }
}
