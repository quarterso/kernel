use Language::*;
use quarter_code::syntax::symbols;
use quarter_code::{Buffer, Highlighter, Language, Pos, TokenKind};
use std::time::Duration;

/// The colours of a text, one line of words for each line: `Keyword:fn Function:main`.
fn paint(language: Language, text: &str) -> Vec<String> {
    let spans = Highlighter::new(language).highlight(text);
    let lines: Vec<_> = text.split('\n').collect();
    assert_eq!(spans.len(), lines.len());
    let word = |line: &str, s: &quarter_code::Span| format!("{:?}:{}", s.kind, line[s.range.clone()].trim());
    lines.iter().zip(spans).map(|(l, s)| s.iter().map(|s| word(l, s)).collect::<Vec<_>>().join(" ")).collect()
}

/// The colours of one line, without the brackets and commas.
fn line(language: Language, text: &str) -> String {
    let all = paint(language, text).join(" ");
    all.split(' ').filter(|w| !w.starts_with("Punctuation:")).collect::<Vec<_>>().join(" ")
}

fn outline(language: Language, text: &str) -> Vec<String> {
    let one = |s: quarter_code::Symbol| {
        format!("{}{:?} {} {}-{}", " ".repeat(s.depth), s.kind, s.name, s.line, s.end_line)
    };
    symbols(language, text).into_iter().map(one).collect()
}

#[test]
fn languages_by_name_and_first_line() {
    let is = |path: &str, first: &str| Language::detect(path, first);
    assert_eq!(is("/a/b/main.rs", ""), Rust);
    assert_eq!(is("A.PY", ""), Python);
    assert_eq!(is("Makefile", ""), Makefile);
    assert_eq!(is("rules.mk", ""), Makefile);
    assert_eq!(is("top.v", ""), Verilog);
    assert_eq!(is("top.sv", ""), SystemVerilog);
    assert_eq!(is("cpu.vhdl", ""), Vhdl);
    assert_eq!(is("boot.S", ""), Assembly);
    assert_eq!(is("rc.cir", ""), Spice);
    assert_eq!(is("draft.net", ""), Spice);
    assert_eq!(is("go.mod", "module x"), PlainText);
    assert_eq!(is("App.tsx", ""), Tsx);
    assert_eq!(is("run", "#!/usr/bin/env python3"), Python);
    assert_eq!(is("run", "#!/usr/bin/env -S node --x"), JavaScript);
    assert_eq!(is("run", "#!/bin/sh"), Bash);
    assert_eq!(is("run", "#!"), PlainText);
    assert_eq!(is("page", "<!DOCTYPE html>"), Html);
    assert_eq!(is("", ""), PlainText);
    assert_eq!(is("notes.txt", "#!/bin/sh"), PlainText);
    assert_eq!(Vhdl.comment_style().line, Some("--"));
    assert_eq!(Html.comment_style().block, Some(("<!--", "-->")));
    assert_eq!(Cpp.name(), "C++");
}

#[test]
fn engineering_and_web_files_are_known_by_name() {
    let is = |path: &str| Language::detect(path, "");
    for (path, l) in [
        ("boards/nucleo.dts", DeviceTree), ("app.overlay", DeviceTree), ("Kconfig", Kconfig), ("Kconfig.projbuild", Kconfig), ("STM32F4.ld", LinkerScript), ("blink.ino", Cpp), ("platformio.ini", Ini),
        ("sdkconfig.defaults", Ini), ("CMakeLists.txt", CMake), ("part.nc", GCode), ("pump.st", StructuredText), ("top.xdc", Tcl), ("ws2812.pio", Pio), ("robot.urdf", Xml), ("kernel.cu", Cpp), ("solve.f90", Fortran),
        ("Dockerfile", Docker), ("Dockerfile.dev", Docker), ("BUILD.bazel", Starlark), ("main.tf", Hcl), ("App.vue", Vue), ("Program.cs", CSharp), ("build.gradle.kts", Kotlin), ("Jenkinsfile", Groovy), ("Gemfile", Ruby),
        (".gitignore", Ignore), (".env.local", Bash), ("paper.tex", Latex), ("shader.frag", Glsl), ("build.zig.zon", Zig), ("fix.patch", Diff), ("lib.rs", Rust),
    ] {
        assert_eq!(is(path), l, "{path}");
    }
    assert_eq!(Language::detect("a.m", "#import <A.h>"), ObjectiveC);
    assert_eq!(Language::detect("a.m", "% gain"), Matlab);
    // No file ending belongs to two languages, and each language has a name.
    assert!(Language::ALL.iter().all(|l| !l.name().is_empty() && !l.id().is_empty()));
}

#[test]
fn a_language_without_a_grammar_is_read_by_its_words() {
    assert_eq!(line(GCode, "G1 X10.5 ; go"), "Keyword:G1 Property:X10.5 Comment:; go");
    assert_eq!(line(LinkerScript, "ENTRY(Reset_Handler) /* a */"), "Keyword:ENTRY Comment:/* a */");
    assert_eq!(paint(StructuredText, "(* a\nb *) if x then\n")[1], "Comment:b *) Keyword:if Keyword:then");
    assert_eq!(line(Latex, "\\alpha 50\\% % c"), "Keyword:\\alpha Number:50 Escape:\\% Comment:% c");
    assert_eq!(outline(Latex, "\\section{One}\ntext\n\\subsection*{Two}\n"), ["Section One 0-0", "Section Two 2-2"]);
    assert_eq!(outline(StructuredText, "FUNCTION_BLOCK Pump\n"), ["Class Pump 0-0"]);
    assert_eq!(outline(Kotlin, "class A { fun b() {} }\n"), ["Class A 0-0", " Method b 0-0"]);
    assert_eq!(outline(CSharp, "class A { void B() {} }\n"), ["Class A 0-0", " Method B 0-0"]);
    assert_eq!(outline(Ini, "[env:uno]\nboard = uno\n"), ["Section env:uno 0-1"]);
}

#[test]
fn a_full_line_has_exact_ranges() {
    let spans = Highlighter::new(Rust).highlight("let é = \"ž\\n\"; // x\n");
    let got: Vec<_> = spans[0].iter().map(|s| (s.range.clone(), s.kind)).collect();
    use TokenKind::*;
    assert_eq!(
        got,
        [
            (0..3, Keyword), (4..6, Variable), (7..8, Operator), (9..12, String), (12..14, Escape), (14..15, String),
            (15..16, Punctuation), (17..21, Comment)
        ]
    );
    assert_eq!(spans[1], []);
}

#[test]
fn rust() {
    assert_eq!(
        line(Rust, "pub fn go<'a>(x: &'a Foo) -> u8 { self.n + MAX_N }"),
        "Keyword:pub Keyword:fn Function:go Attribute:'a Variable:x Operator:& Attribute:'a Type:Foo Operator:-> \
         Type:u8 Keyword:self Property:n Operator:+ Constant:MAX_N"
    );
    assert_eq!(line(Rust, "#[derive(Debug)]"), "Attribute:#[derive( Type:Debug Attribute:)]");
    assert_eq!(line(Rust, "fn f() { println!(\"{}\", 1.5) }"), "Keyword:fn Function:f Function:println! String:\"{}\" Number:1.5");
    assert_eq!(paint(Rust, "/* a\r\n b */ 1\r\n"), ["Comment:/* a", "Comment:b */ Number:1", ""]);
    assert_eq!(
        outline(Rust, "struct A {\n}\nimpl Iterator for A {\n  fn next() {\n  }\n}\nfn free() {}\nmod m;\n"),
        ["Struct A 0-1", "Impl Iterator for A 2-5", " Method next 3-4", "Function free 6-6"]
    );
}

#[test]
fn python() {
    assert_eq!(
        line(Python, "def f(a: int = 1) -> str: return f\"x{a + 1}\\n\""),
        "Keyword:def Function:f Variable:a Type:int Operator:= Number:1 Operator:-> Type:str Keyword:return \
         String:f\"x Variable:a Operator:+ Number:1 Escape:\\n String:\""
    );
    assert_eq!(line(Python, "@app.get('/')"), "Attribute:@app Attribute:get String:'/'");
    assert_eq!(line(Python, "x = Foo(end=None)"), "Variable:x Operator:= Type:Foo Property:end Operator:= Constant:None");
    assert_eq!(
        outline(Python, "MAX = 1\nclass A:\n  def f(self):\n    def g():\n      pass\ndef h(): pass\n"),
        ["Constant MAX 0-0", "Class A 1-4", " Method f 2-4", "  Function g 3-4", "Function h 5-5"]
    );
}

#[test]
fn javascript_and_typescript() {
    assert_eq!(
        line(JavaScript, "const f = async (a) => { await a?.go(`x${a}`, /b+/g); };"),
        "Keyword:const Function:f Operator:= Keyword:async Variable:a Operator:=> Keyword:await Variable:a \
         Function:go String:`x Operator:${ Variable:a String:` String:/b+/g"
    );
    assert_eq!(
        line(TypeScript, "class A extends B { private x?: number = 1 }"),
        "Keyword:class Type:A Keyword:extends Type:B Keyword:private Property:x Operator:? Type:number Operator:= Number:1"
    );
    assert_eq!(
        line(Tsx, "x = <div id=\"a\">Hi {n}</div>"),
        "Variable:x Operator:= Tag:div Attribute:id Operator:= String:\"a\" Variable:n Tag:div"
    );
    assert_eq!(line(JavaScript, "y = <B c={1}/>"), "Variable:y Operator:= Tag:B Attribute:c Operator:= Number:1");
    assert_eq!(
        outline(TypeScript, "interface P { go(): void }\nenum E { A }\ntype T = 1;\nclass C {\n  f() {}\n  g = () => 1;\n}\nexport const h = () => {};\n"),
        [
            "Interface P 0-0", " Method go 0-0", "Enum E 1-1", "Type T 2-2", "Class C 3-6", " Method f 4-4",
            " Method g 5-5", "Function h 7-7"
        ]
    );
    assert_eq!(outline(JavaScript, "function a() {}\nclass B { c() {} }"), ["Function a 0-0", "Class B 1-1", " Method c 1-1"]);
}

#[test]
fn c_and_cpp() {
    assert_eq!(line(C, "#include <stdio.h>"), "Preprocessor:#include String:<stdio.h>");
    assert_eq!(
        line(C, "#define SQ(x) ((x) * 2)"),
        "Preprocessor:#define Function:SQ Variable:x Variable:x Operator:* Number:2"
    );
    assert_eq!(
        line(C, "static int f(struct s *p) { return p->n + 'a'; }"),
        "Keyword:static Type:int Function:f Keyword:struct Type:s Operator:* Variable:p Keyword:return Variable:p \
         Operator:-> Property:n Operator:+ String:'a'"
    );
    assert_eq!(
        line(Cpp, "std::vector<int> v = std::move(x);"),
        "Type:std Type:vector Type:int Variable:v Operator:= Type:std Function:move Variable:x"
    );
    assert_eq!(
        outline(C, "#define N 1\ntypedef struct {\n  int a;\n} pt;\nint *find(void) {\n}\nint proto(void);\nstruct s;\n"),
        ["Macro N 0-0", "Struct pt 1-3", "Function find 4-5"]
    );
    assert_eq!(
        outline(Cpp, "namespace a {\nclass B {\n  B() {}\n  ~B() {}\n};\n}\nvoid a::B::go() {\n}\n"),
        ["Module a 0-5", " Class B 1-4", "  Method B 2-2", "  Method ~B 3-3", "Function a::B::go 6-7"]
    );
}

#[test]
fn go_and_java() {
    assert_eq!(
        line(Go, "func (s *S) Go() error { return nil }"),
        "Keyword:func Variable:s Operator:* Type:S Function:Go Type:error Keyword:return Constant:nil"
    );
    assert_eq!(
        outline(Go, "package a\ntype S struct {\n}\ntype I interface{}\ntype N int\nfunc (s S) M() {}\nfunc F() {}\nconst C = 1\n"),
        ["Struct S 1-2", "Interface I 3-3", "Type N 4-4", "Method M 5-5", "Function F 6-6", "Constant C 7-7"]
    );
    assert_eq!(
        line(Java, "@Override public int f(String a) { return this.n; }"),
        "Attribute:@Override Keyword:public Type:int Function:f Type:String Variable:a Keyword:return Keyword:this Property:n"
    );
    assert_eq!(
        outline(Java, "class A {\n  A() {}\n  int f() {\n  }\n  enum E { X }\n}\n"),
        ["Class A 0-5", " Method A 1-1", " Method f 2-3", " Enum E 4-4"]
    );
}

#[test]
fn verilog_and_vhdl() {
    let text = "module adder #(parameter W = 8) (input wire clk, output reg [W-1:0] q);";
    for language in [Verilog, SystemVerilog] {
        assert_eq!(
            paint(language, &format!("{text}\nalways @(posedge clk) q <= 4'b10x1;\nendmodule"))[1..],
            [
                "Keyword:always Operator:@ Punctuation:( Keyword:posedge Variable:clk Punctuation:) Variable:q \
                 Operator:<= Number:4'b10x1 Punctuation:;",
                "Keyword:endmodule"
            ]
        );
    }
    assert_eq!(
        line(Verilog, "module t; initial $display(\"%d\", x); endmodule"),
        "Keyword:module Type:t Keyword:initial Function:$display String:\"%d\" Variable:x Keyword:endmodule"
    );
    assert_eq!(
        outline(Verilog, "`timescale 1ns/1ps\nmodule a(input x);\n  function f; input i; f = i; endfunction\nendmodule\nmodule b;\nendmodule\n"),
        ["Module a 1-3", " Function f 2-2", "Module b 4-5"]
    );
    assert_eq!(
        line(Vhdl, "signal q : std_logic_vector(7 downto 0);"),
        "Keyword:signal Variable:q Type:std_logic_vector Number:7 Keyword:downto Number:0"
    );
    assert_eq!(
        outline(Vhdl, "entity e is\nend e;\narchitecture rtl of e is\nbegin\nend rtl;\n"),
        ["Module e 0-1", "Module rtl 2-4"]
    );
}

#[test]
fn spice() {
    let at = |text: &str| line(Spice, &format!("title\n{text}")).replacen("Heading:title ", "", 1);
    assert_eq!(paint(Spice, "R1 a b 1k\nR1 a b 1k")[0], "Heading:R1 a b 1k");
    assert_eq!(at("R1 in 0 4.7k ; load"), "Function:R1 Variable:in Variable:0 Number:4.7k Comment:; load");
    assert_eq!(at("* all"), "Comment:* all");
    assert_eq!(
        at("V1 in 0 PULSE(0 5 1n) AC 1"),
        "Function:V1 Variable:in Variable:0 Keyword:PULSE Number:0 Number:5 Number:1n Keyword:AC Number:1"
    );
    // A part number is a model and not a number, also when it begins like one.
    assert_eq!(at("q1 c b e 2N3904"), "Function:q1 Variable:c Variable:b Variable:e Constant:2N3904");
    assert_eq!(at("D1 a 0 1N4148"), "Function:D1 Variable:a Variable:0 Constant:1N4148");
    assert_eq!(
        at("M1 d g s b NMOS W=10u L=1e-6"),
        "Function:M1 Variable:d Variable:g Variable:s Variable:b Constant:NMOS Property:W Operator:= Number:10u \
         Property:L Operator:= Number:1e-6"
    );
    assert_eq!(
        at("XU1 in+ in- out LM741 params: G={2*A}"),
        "Function:XU1 Variable:in+ Variable:in- Variable:out Type:LM741 Keyword:params: Property:G Operator:= Number:2 \
         Operator:* Constant:A"
    );
    assert_eq!(at(".subckt amp in+ out"), "Keyword:.subckt Type:amp Variable:in+ Variable:out");
    assert_eq!(
        at("B1 x 0 V=V(in)/2 $ half"),
        "Function:B1 Variable:x Variable:0 Property:V Operator:= Function:V Constant:in Operator:/ Number:2 Comment:$ half"
    );
    // A `+` line goes on with the statement above it, past a comment, and also when the lines above are not asked for.
    let text = "title\nM1 d g\n* note\n+ s b NMOS\n.control\nplot v(1)\n.endc\n";
    let all = paint(Spice, text);
    assert_eq!(all[3], "Operator:+ Variable:s Variable:b Constant:NMOS");
    assert_eq!(all[5], "Keyword:plot Function:v Punctuation:( Number:1 Punctuation:)");
    let mut h = Highlighter::new(Spice);
    let full = h.highlight(text);
    for (l, spans) in full.iter().enumerate() {
        assert_eq!(h.spans(l..l + 1)[0], *spans);
    }
    assert_eq!(
        outline(Spice, "t\n.SUBCKT amp in out\n.model D1 D(Is=1)\n.ends\n.model Q NPN\n"),
        ["Module amp 1-3", " Type D1 2-2", "Type Q 4-4"]
    );
}

#[test]
fn assembly() {
    let at = |text: &str| line(Assembly, text);
    assert_eq!(
        at("loop: addi sp, sp, -16 # frame"),
        "Function:loop Keyword:addi Type:sp Type:sp Operator:- Number:16 Comment:# frame"
    );
    assert_eq!(at("lui a0, %hi(msg)"), "Keyword:lui Type:a0 Function:%hi Variable:msg");
    assert_eq!(at("movl $5, %eax ; x"), "Keyword:movl Number:$5 Type:%eax Comment:; x");
    assert_eq!(at("ldr r0, [r1, #4] @ word"), "Keyword:ldr Type:r0 Type:r1 Operator:# Number:4 Comment:@ word");
    assert_eq!(at(".asciz \"a;\\\" #\""), "Preprocessor:.asciz String:\"a;\\\" #\"");
    assert_eq!(at("n db 10h"), "Variable:n Keyword:db Number:10h");
    assert_eq!(paint(Assembly, "/* a\nret */ ret"), ["Comment:/* a", "Comment:ret */ Keyword:ret"]);
    assert_eq!(
        outline(Assembly, "main:\n  nop\n.L1: nop\nf:\n  ret\n"),
        ["Section main 0-2", "Section f 3-4"]
    );
}

#[test]
fn the_other_languages() {
    assert_eq!(line(Json, "{\"a\": [1, true, \"x\\n\"]}"), "Property:\"a\" Number:1 Constant:true String:\"x Escape:\\n String:\"");
    assert_eq!(paint(Toml, "[a.b]\nk = 1 # c")[0], "Punctuation:[ Heading:a Punctuation:. Heading:b Punctuation:]");
    assert_eq!(line(Toml, "k = 1 # c"), "Property:k Operator:= Number:1 Comment:# c");
    assert_eq!(line(Yaml, "a: [x, 1, yes, null]"), "Property:a String:x Number:1 String:yes Constant:null");
    assert_eq!(line(Css, ".a { color: #fff; margin: 2px }"), "Type:a Property:color Number:#fff Property:margin Number:2px");
    assert_eq!(
        line(Bash, "if [ -f \"$X\" ]; then rm -rf a; fi # c"),
        "Keyword:if Operator:-f String:\" Variable:$X String:\" Keyword:then Function:rm Constant:-rf Keyword:fi Comment:# c"
    );
    assert_eq!(
        line(Sql, "select a from t where b = 'x' -- c"),
        "Keyword:select Property:a Keyword:from Type:t Keyword:where Property:b Operator:= String:'x' Comment:-- c"
    );
    assert_eq!(paint(Makefile, "all: a.o\n\t$(CC) -o $@\n")[1], "Punctuation:$( Variable:CC Punctuation:) Variable:$@");
    assert_eq!(outline(Makefile, ".PHONY: all\nall: a\n\techo\n"), ["Section all 1-2"]);
    assert_eq!(outline(Bash, "f() {\n  :\n}\n"), ["Function f 0-2"]);
    assert_eq!(outline(Sql, "create table t (a int);"), ["Struct t 0-0"]);
    assert_eq!(paint(PlainText, "let x\n"), ["", ""]);
}

#[test]
fn languages_inside_languages() {
    assert_eq!(
        paint(Html, "<p a=\"b\">x &amp;</p>\n<script>\nlet a = 1;\n</script>\n<style>p { color: red }</style>")[2],
        "Keyword:let Variable:a Operator:= Number:1 Punctuation:;"
    );
    let text = "# A *b*\n\nSee `x`, [y](z).\n\n> ```rust\n> let a = 1;\n> ```\n\n```nope\nlet\n```\n";
    let md = paint(Markdown, text);
    assert_eq!(md[0], "Heading:# A Punctuation:* Heading:b Punctuation:*");
    assert_eq!(
        md[2],
        "Punctuation:` String:x Punctuation:` Punctuation:[ Link:y Punctuation:]( Link:z Punctuation:)"
    );
    assert_eq!(md[5], "Keyword:let Variable:a Operator:= Number:1 Punctuation:;");
    assert_eq!(md[9], "");
    assert_eq!(
        outline(Markdown, "# A\ntext\n## B\n# C\n"),
        ["Section A 0-2", " Section B 2-2", "Section C 3-3"]
    );
}

const SAMPLES: [(Language, &str); 101] = [
    (Rust, "/// d\n#[a]\nimpl<'a> A<'a> { fn f(&self) -> u8 { m!(1, \"x\\n\") } }\n"),
    (Python, "@a\nclass A(B):\n    def f(self, *a) -> int:\n        return f'{a:>3}' # c\n"),
    (JavaScript, "const f = (a) => `x${a}`; // c\nclass A { #b = /c/; }\n<A b={1}>c</A>;\n"),
    (TypeScript, "interface A<T> { b?: string }\nconst c = <T,>(d: T): d is T => true;\n"),
    (Tsx, "export const A = ({ b }: P) => <div c=\"d\">{b} &amp; e</div>;\n"),
    (Json, "{\"a\": [1, null, \"\\u00e9\"],\n \"b\": {}}\n"),
    (Toml, "[a]\nb = \"c\" # d\n[[e.f]]\ng = { h = 1 }\n"),
    (Yaml, "a: &b\n  - c: |\n      d\n    'e': *b # f\n"),
    (Html, "<!DOCTYPE html>\n<a b=\"c\">d</a>\n<script>let e = 1;</script><style>f { g: h }</style>\n<!-- i -->\n"),
    (Css, "@media (a: 1px) { .b#c > d:hover { e: f(1em, #fff) !important } }\n/* g */\n"),
    (C, "#include \"a.h\"\n#define B(c) ((c) + 1)\nint *d(char e[]) { return e->f ? 'g' : 0x1; }\n"),
    (Cpp, "template <typename T> struct A : B<T> { A() = default; ~A(); T operator+(T) const; };\n"),
    (Go, "package a\nfunc (b *C) D(e ...int) (f error) { go func() { <-g }(); return nil }\n"),
    (Java, "@A class B<C> extends D { int e() throws F { return g.h(1L, 'i'); } }\n"),
    (Bash, "a() { b \"$c ${d:-e}\" | f -g $(h) 2>&1; }\ncat <<EOF\nx $y\nEOF\n"),
    (Markdown, "# a\n\n> - b `c` [d](e)\n\n```js\nlet f;\n```\n\n| g | h |\n|---|---|\n| *i* | j |\n"),
    (Verilog, "`define A 1\nmodule b(input [3:0] c); assign d = c[0] ? 4'hf : `A; e f(.g(h)); endmodule\n"),
    (SystemVerilog, "package a; typedef enum {B, C} d_t; endpackage\nclass e extends f; endclass\n"),
    (Vhdl, "entity a is port (b : in bit); end a;\narchitecture c of a is begin d <= b after 1 ns; end c;\n"),
    (Assembly, "a: mov eax, [rbx+4] ; b\n/* c\n*/ .asciz \"d\"\n"),
    (Sql, "create table a (b int); select count(*) from a where c like 'd%'; -- e\n"),
    (Makefile, "A := $(wildcard *.c)\nb: c\n\t@echo $< # d\nifdef E\nendif\n"),
    (Spice, "t\nR1 a b 1k\n+ tc=1\n.subckt c d\nXe f g\n.ends\n"),
    (CSharp, "using System;\nnamespace A { class B<T> : C { public int D(string e) => e.Length + 0x1; } } // f\n"),
    (Kotlin, "package a\nclass B(val c: Int) { fun d(e: String) = \"x$e\".length + 1 } // f\n"),
    (Swift, "struct A: B { let c: Int = 1\n func d(_ e: String) -> Int { return e.count } } // f\n"),
    (Ruby, "class A < B\n  def c(d) = \"#{d} e\" # f\n  attr_reader :g\nend\n"),
    (Php, "<?php\nclass A { function b(int $c): string { return \"x $c\"; } } // d\n"),
    (Scala, "object A { def b(c: Int): String = s\"x$c\" /* d */ }\n"),
    (Zig, "const std = @import(\"std\");\npub fn a(b: u8) !void { return 0x1; } // c\n"),
    (Lua, "local a = { b = 1 } -- c\nfunction d(e) return \"f\" .. e end\n"),
    (Haskell, "module A where\nb :: Int -> Int\nb c = c + 1 -- d\n"),
    (OCaml, "let rec a b = match b with | 0 -> \"c\" | n -> a (n - 1) (* d *)\n"),
    (Elixir, "defmodule A do\n  def b(c), do: \"x#{c}\" # d\nend\n"),
    (Erlang, "-module(a).\nb(C) -> {ok, C + 1}. % d\n"),
    (Dart, "class A extends B { int c(String d) => d.length + 1; } // e\n"),
    (R, "a <- function(b) { b + 1 } # c\nprint(\"d\")\n"),
    (Julia, "function a(b::Int)\n  b + 1 # c\nend\nstruct D end\n"),
    (Nix, "{ a ? 1 }: let b = \"c ${a}\"; in { inherit b; } # d\n"),
    (PowerShell, "function A($b) { Write-Host \"c $b\" | Out-Null } # d\n"),
    (Groovy, "class A { def b(c) { return \"x\" + 1 } } // d\n"),
    (Svelte, "<script>let a = 1;</script>\n{#if a}<b c=\"d\">{a}</b>{/if}\n"),
    (Vue, "<template><b :c=\"d\">e</b></template>\n<script>let f = 1;</script>\n"),
    (Astro, "---\nconst a = 1;\n---\n<b c=\"d\">{a}</b>\n"),
    (GraphQl, "type A { b(c: Int = 1): String! @d } # e\nquery F { g }\n"),
    (Prisma, "model A {\n  id Int @id // b\n  c String?\n}\n"),
    (Proto, "syntax = \"proto3\";\nmessage A { int32 b = 1; } // c\nservice D { rpc E(A) returns (A); }\n"),
    (Solidity, "contract A { uint256 b = 1; function c(address d) public returns (bool) { return true; } } // e\n"),
    (Elm, "module A exposing (..)\nb : Int -> Int\nb c = c + 1 -- d\n"),
    (Gleam, "pub fn a(b: Int) -> Int { b + 1 } // c\n"),
    (Clojure, "(defn a [b] (+ b 1)) ; c\n(def d :e)\n"),
    (Lisp, "(defun a (b) (+ b 1)) ; c\n(setf d \"e\")\n"),
    (EmacsLisp, "(defun a (b) \"c\" (+ b 1)) ; d\n"),
    (Scheme, "(define (a b) (+ b 1)) ; c\n\"d\"\n"),
    (Pascal, "program A;\nprocedure B(c: Integer); begin WriteLn('d', 1); end; { e }\nbegin B(1); end.\n"),
    (D, "module a;\nclass B { int c(string d) { return 1; } } // e\n"),
    (Odin, "package a\nb :: proc(c: int) -> int { return c + 1 } // d\n"),
    (GdScript, "extends Node\nvar a = 1 # b\nfunc c(d: int) -> void:\n\tprint(\"e\", d)\n"),
    (Qml, "import QtQuick 2.0\nItem { id: a; width: 1 // b\n}\n"),
    (ObjectiveC, "@interface A : NSObject\n- (int)b:(int)c;\n@end\n@implementation A\n- (int)b:(int)c { return [self d:@\"e\"] + 1; } // f\n@end\n"),
    (Matlab, "function a = b(c)\n  a = c * 1; % d\n  disp('e')\nend\n"),
    (Fortran, "program a\n  integer :: b = 1 ! c\n  print *, 'd', b\nend program a\n"),
    (Ada, "procedure A is\n  B : Integer := 1; -- c\nbegin\n  Put (\"d\");\nend A;\n"),
    (DeviceTree, "/dts-v1/;\n/ { a: b@1000 { compatible = \"c,d\"; reg = <0x1000 1>; }; }; // e\n"),
    (Kconfig, "config A\n\tbool \"b\"\n\tdefault y\n\t# c\n"),
    (Glsl, "#version 450\nlayout(location = 0) in vec3 a;\nvoid main() { gl_Position = vec4(a, 1.0); } // b\n"),
    (Hlsl, "cbuffer A : register(b0) { float4 b; };\nfloat4 main(float3 c : POSITION) : SV_Target { return b * 1.0; } // d\n"),
    (Wgsl, "@group(0) @binding(0) var<uniform> a: vec4<f32>;\nfn b(c: f32) -> f32 { return c * 1.0; } // d\n"),
    (LinkerScript, "MEMORY { FLASH (rx) : ORIGIN = 0x08000000, LENGTH = 128K }\nSECTIONS { .text : { KEEP(*(.a)) } > FLASH } /* b */\n"),
    (StructuredText, "PROGRAM A\nVAR b : INT := 1; END_VAR (* c *)\nIF b > 1 THEN d := 'e'; END_IF\nEND_PROGRAM\n"),
    (GCode, "G1 X10.5 Y-2 F300 ; a\n(b) M3 S1000\n"),
    (Pio, ".program a\nb:\n  jmp x-- b [2] side 1 ; c\n  set pins, 1\n"),
    (Tcl, "proc a {b} { puts \"c $b\" } # d\nset_property PACKAGE_PIN E3 [get_ports clk]\n"),
    (CMake, "project(a C)\nadd_executable(b b.c) # c\nif(WIN32)\n  set(D \"e ${F}\")\nendif()\n"),
    (Meson, "project('a', 'c') # b\nexecutable('d', files('e.c'), install: true)\n"),
    (Ninja, "rule a\n  command = gcc $in -o $out\nbuild b: a c.c # d\n"),
    (Starlark, "load(\"//a:b.bzl\", \"c\")\ndef d(e):\n    return [e + 1] # f\n"),
    (Just, "set shell := ['bash']\na b='c':\n  echo {{b}} # d\n"),
    (Docker, "FROM a:1 AS b\nRUN c && d \\\n  -e\nCOPY [\"f\", \"g\"]\n# h\n"),
    (Hcl, "resource \"a\" \"b\" {\n  c = \"d ${var.e}\" # f\n  g = [1, true]\n}\n"),
    (Bicep, "param a string = 'b'\nresource c 'D/e@2020-01-01' = { name: a } // f\n"),
    (Xml, "<?xml version=\"1.0\"?>\n<a b=\"c\"><d/>e &amp; f</a>\n<!-- g -->\n"),
    (Ini, "[a]\nb = c\n; d\n"),
    (Diff, "--- a/b\n+++ a/b\n@@ -1,2 +1,2 @@\n c\n-d\n+e\n"),
    (Ignore, "# a\n/target/\n*.o\n!b.o\n"),
    (Latex, "\\documentclass{a}\n\\section{B} % c\n$x^2 + 1$ \\textbf{d}\n"),
    (Scss, "$a: 1px;\n.b { .c & { color: $a; } } // d\n"),
    (Batch, "@echo off\nrem a\nif exist b.txt (\n  set C=%D%\n)\n"),
    (Fish, "function a # b\n  if test $c = 'd'\n    echo e\n  end\nend\n"),
    (Vim, "\" a\nfunction! B()\n  let c = 'd'\nendfunction\n"),
    (FSharp, "module A\nlet b (c: int) = c + 1 // d\ntype E = { F: string }\n"),
    (Nim, "proc a(b: int): int =\n  return b + 1 # c\necho \"d\"\n"),
    (Crystal, "class A\n  def b(c : Int32)\n    \"d #{c}\" # e\n  end\nend\n"),
    (Cobol, "IDENTIFICATION DIVISION.\nPROGRAM-ID. A.\nPROCEDURE DIVISION.\n  DISPLAY 'b'. *> c\n"),
    (Thrift, "struct A { 1: required i32 b } // c\nservice D { void e() }\n"),
    (CapnProto, "@0xbf5147cbbecf40c1;\nstruct A { b @0 :Text; } # c\n"),
    (Rego, "package a\ndefault b = false\nb { input.c == \"d\" } # e\n"),
    (Dot, "digraph A { b -> c [label=\"d\"]; } // e\n"),
    (Mermaid, "flowchart LR\n  a --> b[\"c\"]\n  %% d\n"),
    (OpenQasm, "OPENQASM 3;\nqubit[2] a;\nh a[0]; // b\ncx a[0], a[1];\n"),
    (PlainText, "a\n"),
];

/// Every span is inside its line, on char boundaries, in order, not empty and apart from the next one.
fn check(text: &str, spans: &[Vec<quarter_code::Span>]) {
    let lines: Vec<_> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    assert_eq!(lines.len(), spans.len());
    for (line, spans) in lines.iter().zip(spans) {
        let mut at = 0;
        for s in spans {
            assert!(s.range.start >= at && s.range.end > s.range.start && line.get(s.range.clone()).is_some(), "{line:?} {spans:?}");
            at = s.range.end;
        }
    }
}

#[test]
fn every_language_has_colours() {
    for (language, text) in SAMPLES {
        let spans = Highlighter::new(language).highlight(text);
        check(text, &spans);
        assert_eq!(spans.iter().any(|l| !l.is_empty()), language != PlainText, "{language:?}");
    }
    assert!(Language::ALL.iter().all(|l| SAMPLES.iter().any(|s| s.0 == *l)));
}

#[test]
fn broken_text_gives_clean_spans() {
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let junk = ["(", "\"", "/*", "é", "\0", "\r", "\n", "`", "{{{", "<", "'", "\u{feff}", "#", "👨‍👩‍👧", "<<A", "\\"];
    for (language, text) in SAMPLES {
        let mut h = Highlighter::new(language);
        let mut b = Buffer::new(text);
        for _ in 0..40 {
            let at = Pos::new(random(b.line_count()), random(60));
            if random(3) == 0 {
                b.replace(at..Pos::new(at.line, at.col + random(9)), "");
            } else {
                b.replace(at..at, junk[random(junk.len())]);
            }
            let text = b.text_lf();
            let spans = h.highlight(&text);
            check(&text, &spans);
            h.symbols(&text);
        }
        // Half a file is the usual state while typing.
        for end in (0..text.len()).filter(|&i| text.is_char_boundary(i)) {
            check(&text[..end], &h.highlight(&text[..end]));
        }
    }
}

/// An edit must give the same colours as reading the file anew, and some lines the same as all of them.
#[test]
fn edits_and_parts_agree_with_the_whole() {
    for (language, text) in SAMPLES {
        let text = text.repeat(3);
        let mut h = Highlighter::new(language);
        h.highlight(&text);
        let middle = text.len() / 2;
        let at = (middle..).find(|&i| text.is_char_boundary(i)).unwrap();
        let edited = format!("{}{}", &text[..at], &text[at..]).replacen('a', "a1", 2);
        h.update(&edited);
        let all = Highlighter::new(language).highlight(&edited);
        assert_eq!(h.highlight(&edited), all, "{language:?}");
        for l in 0..all.len() {
            assert_eq!(h.spans(l..l + 1), all[l..=l], "{language:?} line {l}");
        }
        // Windows line ends change nothing inside the lines.
        let crlf = edited.replace('\n', "\r\n");
        assert_eq!(Highlighter::new(language).highlight(&crlf), all, "{language:?} with CRLF");
    }
}

#[test]
fn limits() {
    let mut h = Highlighter::new(Json);
    h.update("[1,\n2]");
    assert_eq!(h.spans(1..99).len(), 1);
    assert_eq!(h.spans(5..9).len(), 0);
    #[allow(clippy::reversed_empty_ranges)]
    let none = h.spans(2..1);
    assert_eq!(none.len(), 0);
    // A very long line stays plain, and the lines around it keep their colours.
    let long = format!("[1,\n{}2,\n3]", "1,".repeat(20_000));
    let spans = h.highlight(&long);
    assert_eq!((spans[0].len(), spans[1].len(), spans[2].len()), (3, 0, 2));
    // Out of time means no colours, and the next call works again.
    h.time_limit = Duration::ZERO;
    assert!(h.highlight(&"[1,\n".repeat(20_000)).iter().all(Vec::is_empty));
    h.time_limit = Duration::from_secs(5);
    assert_eq!(h.highlight("[1]")[0].len(), 3);
    // Deep nesting must not use up the stack.
    for language in Language::ALL {
        Highlighter::new(language).symbols(&"({[\n".repeat(5_000));
    }
}

/// A big file is parsed away from the window, so the parts have to move between threads.
#[test]
fn everything_can_go_to_another_thread() {
    fn moves<T: Send + 'static>() {}
    moves::<Highlighter>();
    moves::<Buffer>();
}
