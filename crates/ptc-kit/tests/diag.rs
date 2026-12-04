//! Behavioral contract for diagnostic slicing and multi-toolchain location extraction.

use ptc_kit::diag::{analyze, CheckLocation, DiagRequest, DiagResponse};

fn request(text: &str, tool: Option<&str>, command: &str) -> DiagRequest {
    DiagRequest {
        text: text.to_string(),
        command: command.to_string(),
        tool: tool.map(str::to_string),
        max_chars: 2400,
        skip_diagnostics: false,
    }
}

fn parse(text: &str, tool: &str) -> Vec<CheckLocation> {
    analyze(&request(text, Some(tool), "")).locations
}

fn parse_command(text: &str, command: &str) -> Vec<CheckLocation> {
    analyze(&request(text, None, command)).locations
}

fn loc(path: &str, line: usize, col: Option<usize>) -> CheckLocation {
    CheckLocation {
        path: path.to_string(),
        line,
        col,
    }
}

fn diagnostics_of(text: &str, max_chars: usize, skip_diagnostics: bool) -> String {
    analyze(&DiagRequest {
        text: text.to_string(),
        command: String::new(),
        tool: None,
        max_chars,
        skip_diagnostics,
    })
    .diagnostics
}

#[test]
fn cargo_parses_arrows_and_panics_with_required_column() {
    let text = "\
error[E0308]: mismatched types
  --> src/main.rs:12:5
   |
12 |     let flag: u8 = \"s\";
   |                    ^^^ expected `u8`, found `&str`

thread 'main' panicked at src/lib.rs:7:3:
index out of bounds";
    assert_eq!(
        parse(text, "cargo"),
        vec![
            loc("src/main.rs", 12, Some(5)),
            loc("src/lib.rs", 7, Some(3))
        ]
    );
    // Cargo diagnostics always carry a column and are never bare `path:line:col`.
    assert_eq!(
        parse("  --> src/main.rs:12\nsrc/main.rs:3:4: error", "cargo"),
        Vec::new()
    );
}

#[test]
fn tsc_parses_both_error_forms() {
    let text = "\
src/app.ts(10,4): error TS2322: Type 'string' is not assignable to type 'number'.
src/util.ts:7:9 - error TS2554: Expected 1 arguments, but got 2.";
    assert_eq!(
        parse(text, "tsc"),
        vec![
            loc("src/app.ts", 10, Some(4)),
            loc("src/util.ts", 7, Some(9)),
        ]
    );
    // Only `error TS####` suffixes are TypeScript diagnostics.
    assert!(parse("src/app.ts(10,4): note", "tsc").is_empty());
    assert!(parse("src/app.ts:10:4 - note TS2322", "tsc").is_empty());
}

#[test]
fn python_parses_tracebacks_and_short_forms() {
    let text = "\
Traceback (most recent call last):
  File \"/app/main.py\", line 12, in <module>
    run()
  File \"/app/pkg/lib.pyi\", line 30
/app/pkg/mod.py:8:4: error: undefined name
/app/pkg/mod.pyi:2:3: error";
    assert_eq!(
        parse(text, "python"),
        vec![
            loc("/app/main.py", 12, None),
            loc("/app/pkg/lib.pyi", 30, None),
            loc("/app/pkg/mod.py", 8, Some(4)),
            loc("/app/pkg/mod.pyi", 2, Some(3)),
        ]
    );
    // The short form needs a trailing colon after the line number.
    assert!(parse("app/main.py:12", "python").is_empty());
    // A column without its own trailing colon is dropped instead of invented.
    assert_eq!(
        parse("app/main.py:12:3", "python"),
        vec![loc("app/main.py", 12, None)]
    );
}

#[test]
fn go_parses_compiler_locations() {
    let text = "\
/app/main.go:21:6: undefined: run
/app/main.go:30: too many arguments";
    assert_eq!(
        parse(text, "go"),
        vec![
            loc("/app/main.go", 21, Some(6)),
            loc("/app/main.go", 30, None),
        ]
    );
}

#[test]
fn node_requires_stack_frame_framing_and_strips_file_scheme() {
    let text = "\
    at render (file:///app/src/main.js:10:5)
    at /app/src/util.js:22:9
    at Object.<anonymous> (/app/node_modules/pkg/index.js:1:1)
❯ src/cli.ts:4:11";
    assert_eq!(
        parse(text, "node"),
        vec![
            loc("/app/src/main.js", 10, Some(5)),
            loc("/app/src/util.js", 22, Some(9)),
            loc("src/cli.ts", 4, Some(11)),
        ]
    );
    // Without `file://`, `at`, or `❯` there is no stack frame to anchor on.
    assert!(parse("src/main.js:3:4", "node").is_empty());
}

#[test]
fn lean_zero_column_becomes_no_column() {
    assert_eq!(
        parse("/app/Foo.lean:12:0: error: unknown identifier", "lean"),
        vec![loc("/app/Foo.lean", 12, None)]
    );
    assert_eq!(
        parse("/app/Foo.lean:12:5: error: unknown identifier", "lean"),
        vec![loc("/app/Foo.lean", 12, Some(5))]
    );
    // The Lean parser needs the `: error` suffix and an explicit column.
    assert!(parse("/app/Foo.lean:12: error: nope", "lean").is_empty());
}

#[test]
fn lean_parses_lake_prefix_and_named_error_codes() {
    let text = "\
warning: Spike/MisrAndSsc.lean:10:2: unused variable
info: Spike/MisrAndSsc.lean:66:51: Try this:
error: Spike/MisrAndSsc.lean:11:4: failed to compile definition
error: Spike/MisrAndSsc.lean:12:0: zero column error
error(lean.unknownIdentifier): Spike/MisrAndSsc.lean:20:8: unknown identifier
/app/Foo.lean:3:18: error(lean.unknownIdentifier): Unknown identifier `x`";
    assert_eq!(
        parse(text, "lean"),
        vec![
            loc("Spike/MisrAndSsc.lean", 11, Some(4)),
            loc("Spike/MisrAndSsc.lean", 12, None),
            loc("Spike/MisrAndSsc.lean", 20, Some(8)),
            loc("/app/Foo.lean", 3, Some(18)),
        ]
    );
    assert!(parse("error: failed to import Foo.lean:1:2:", "lean").is_empty());
}

#[test]
fn cc_parses_optional_column_after_path() {
    assert_eq!(
        parse("src/main.c:9:3: error: expected ';'", "cc"),
        vec![loc("src/main.c", 9, Some(3))]
    );
    assert_eq!(
        parse("src/main.zig:12: error: unused local", "cc"),
        vec![loc("src/main.zig", 12, None)]
    );
    assert_eq!(
        parse("src/main.c:9:3: fatal error: x.h: No such file", "cc"),
        vec![loc("src/main.c", 9, Some(3))]
    );
    assert!(parse("src/main.c:9:3: warning: unused variable", "cc").is_empty());
}

#[test]
fn typst_and_latex_parse_their_markers() {
    assert_eq!(
        parse("error: unknown variable\n  ┌─ main.typ:3:11", "typst"),
        vec![loc("main.typ", 3, Some(11))]
    );
    assert_eq!(
        parse("  --> main.typ:7", "typst"),
        vec![loc("main.typ", 7, None)]
    );
    assert_eq!(
        parse(
            "./main.tex:7: LaTeX Error: Missing \\begin{document}",
            "latex"
        ),
        vec![loc("./main.tex", 7, None)]
    );
    assert!(parse("./main.tex:7 note", "latex").is_empty());
}

#[test]
fn dotnet_requires_an_error_code_suffix() {
    assert_eq!(
        parse(
            "Program.cs(12,5): error CS0103: The name 'x' does not exist",
            "dotnet"
        ),
        vec![loc("Program.cs", 12, Some(5))]
    );
    assert_eq!(
        parse(
            "Script.fs(3,1): warning FS0025: Incomplete pattern matches",
            "dotnet"
        ),
        vec![loc("Script.fs", 3, Some(1))]
    );
    assert_eq!(
        parse(
            "Module.vb(9,2): error BC30451: 'x' is not declared",
            "dotnet"
        ),
        vec![loc("Module.vb", 9, Some(2))]
    );
    assert!(parse("Program.cs(12,5): note CS0103: x", "dotnet").is_empty());
}

#[test]
fn jvm_strips_file_scheme_and_accepts_optional_column() {
    let text = "\
file:///app/src/Main.java:10:5: error: cannot find symbol
/app/src/Api.kt:3: error: unresolved reference
C:/src/Main.scala:7:2: error: type mismatch";
    assert_eq!(
        parse(text, "jvm"),
        vec![
            loc("/app/src/Main.java", 10, Some(5)),
            loc("/app/src/Api.kt", 3, None),
            loc("C:/src/Main.scala", 7, Some(2)),
        ]
    );
    // `.kt` must not shadow the longer `.kts` extension.
    assert_eq!(parse("a.kts:1:2:3", "jvm"), vec![loc("a.kts", 1, Some(2))]);
}

#[test]
fn cmake_and_terraform_parse_their_messages() {
    let cmake = "\
CMake Error at CMakeLists.txt:12 (find_package):
CMake Warning at cmake/deps.cmake:9 (message):";
    assert_eq!(
        parse(cmake, "cmake"),
        vec![
            loc("CMakeLists.txt", 12, None),
            loc("cmake/deps.cmake", 9, None),
        ]
    );
    let terraform = "\
on main.tf line 23, in resource \"aws_instance\" \"web\":
on module/vpc.tfvars line 4:";
    assert_eq!(
        parse(terraform, "terraform"),
        vec![loc("main.tf", 23, None), loc("module/vpc.tfvars", 4, None),]
    );
    assert!(parse("on notes.txt line 23", "terraform").is_empty());
}

#[test]
fn ocaml_parses_quoted_file_lines() {
    assert_eq!(
        parse("File \"src/main.ml\", line 42, characters 5-9:", "ocaml"),
        vec![loc("src/main.ml", 42, None)]
    );
}

#[test]
fn generic_parser_covers_unlabelled_diagnostics() {
    let text = "\
 --> src/x.rs:3:4
┌─ docs/doc.typ:5:2
──▶ src/y.rs:9
==> src/z.rs:1:1
CMake Error at build/CMakeLists.txt:12
File \"/app/tool.py\", line 8, in <module>
in /app/page.php on line 14
on main.tf line 5
script.sh: line 12: foo: command not found
src/main.rs(30,2): error
    at /app/stack.js:44:7
file:///app/bundled.js:6:7";
    assert_eq!(
        parse(text, "generic"),
        vec![
            loc("src/x.rs", 3, Some(4)),
            loc("docs/doc.typ", 5, Some(2)),
            loc("src/y.rs", 9, None),
            loc("src/z.rs", 1, Some(1)),
            loc("build/CMakeLists.txt", 12, None),
            loc("/app/tool.py", 8, None),
            loc("/app/page.php", 14, None),
            loc("main.tf", 5, None),
            loc("script.sh", 12, None),
            loc("src/main.rs", 30, Some(2)),
            loc("/app/stack.js", 44, Some(7)),
            loc("/app/bundled.js", 6, Some(7)),
        ]
    );
}

#[test]
fn generic_parser_rejects_timestamps_urls_and_non_source_paths() {
    let text = "\
12:34:56 INFO starting worker
2026-11-29 12:34:56 ready
see https://example.com:8080/api for details
node:internal/modules/cjs/loader:1234
    at Object.<anonymous> (/app/node_modules/pkg/index.js:10:5)
at <anonymous>:1:1
Compiling error-chain v0.1.0
notasource:12: error
src/extensionless:12: error";
    assert_eq!(parse(text, "generic"), Vec::new());
}

#[test]
fn generic_accepts_well_known_filenames_without_extension() {
    let text = "\
justfile:12: error
Makefile:4: error
Dockerfile.prod:8: error
CMakeLists.txt:3: error
Rakefile:5: error
Gemfile:6: error
.bashrc:7: error
.gitconfig:9: error";
    assert_eq!(
        parse(text, "generic"),
        vec![
            loc("justfile", 12, None),
            loc("Makefile", 4, None),
            loc("Dockerfile.prod", 8, None),
            loc("CMakeLists.txt", 3, None),
            loc("Rakefile", 5, None),
            loc("Gemfile", 6, None),
            loc(".bashrc", 7, None),
            loc(".gitconfig", 9, None),
        ]
    );
    assert_eq!(
        parse("main.rs:3:4: error", "generic"),
        vec![loc("main.rs", 3, Some(4))]
    );
}

#[test]
fn generic_accepts_dotnet_extensions() {
    assert_eq!(
        parse("src/Program.fs:3:4: error FS0039", "generic"),
        vec![loc("src/Program.fs", 3, Some(4))]
    );
    assert_eq!(
        parse("src/Module.vb:9: error", "generic"),
        vec![loc("src/Module.vb", 9, None)]
    );
}

#[test]
fn locations_are_deduplicated_by_path_and_line_and_capped() {
    let repeated = "\
src/main.rs:10:2: error
src/main.rs:10:9: error
src/other.rs:11:1: error";
    assert_eq!(
        parse(repeated, "generic"),
        vec![
            loc("src/main.rs", 10, Some(2)),
            loc("src/other.rs", 11, Some(1)),
        ]
    );

    let mut text = String::new();
    for line in 1..=15 {
        text.push_str(&format!("src/file{line}.rs:{line}:1: error\n"));
    }
    let locations = parse(&text, "generic");
    assert_eq!(locations.len(), 12);
    assert_eq!(locations[0], loc("src/file1.rs", 1, Some(1)));
    assert_eq!(locations[11], loc("src/file12.rs", 12, Some(1)));
}

#[test]
fn locations_require_positive_line_and_column() {
    assert_eq!(
        parse("src/x.rs:3:0: error", "generic"),
        vec![loc("src/x.rs", 3, None)]
    );
    assert!(parse("src/x.rs:0:4: error", "generic").is_empty());
}

#[test]
fn ansi_escapes_are_stripped_before_matching() {
    let text = "\u{1b}[1m\u{1b}[31merror[E0308]\u{1b}[0m: mismatched types\n\u{1b}[1m --> \u{1b}[0msrc/main.rs:3:9: error";
    assert_eq!(parse(text, "cargo"), vec![loc("src/main.rs", 3, Some(9))]);
}

#[test]
fn tool_inference_matches_the_command_rules() {
    // Each case parses only when the inferred parser is the expected one.
    let cases: &[(&str, &str, Vec<CheckLocation>)] = &[
        ("cargo test --lib", "src/main.rs:3:4: error", Vec::new()),
        (
            "rustc --edition 2024 src/main.rs",
            "src/main.rs:3:4: error",
            Vec::new(),
        ),
        ("tsc --noEmit", "src/app.ts(10,4): note", Vec::new()),
        (
            "python3 -m pytest -q",
            "app/main.py:12:3",
            vec![loc("app/main.py", 12, None)],
        ),
        (
            "mypy app",
            "app/main.py:12:3",
            vec![loc("app/main.py", 12, None)],
        ),
        (
            "go test ./...",
            "main.go:21:6: undefined: run",
            vec![loc("main.go", 21, Some(6))],
        ),
        ("node server.js", "src/main.js:1:2", Vec::new()),
        ("pnpm test", "src/main.js:1:2", Vec::new()),
        ("npm run vitest", "src/main.js:1:2", Vec::new()),
        ("bun test", "src/main.js:1:2", Vec::new()),
        ("lake build", "Foo.lean:12:0", Vec::new()),
        ("lean --make Foo.lean", "Foo.lean:12:0", Vec::new()),
        (
            "gcc -c src/main.c",
            "src/main.c:9:3: warning: unused",
            Vec::new(),
        ),
        ("clang -c x.c", "x.c:9:3: warning: unused", Vec::new()),
        ("typst compile main.typ", "──▶ main.typ:3:11", Vec::new()),
        ("pdflatex main.tex", "main.tex:7 note", Vec::new()),
        ("lualatex main.tex", "main.tex:7 note", Vec::new()),
        ("dotnet build", "Program.cs(12,5): note", Vec::new()),
        (
            "javac -d out C:/src/Main.java",
            "C:/src/Main.java:3:4: error: x",
            vec![loc("C:/src/Main.java", 3, Some(4))],
        ),
        (
            "mvn -q test",
            "C:/src/Main.java:3:4: error: x",
            vec![loc("C:/src/Main.java", 3, Some(4))],
        ),
        ("cmake --build build", "CMakeLists.txt:9: error", Vec::new()),
        (
            "ctest --output-on-failure",
            "CMakeLists.txt:9: error",
            Vec::new(),
        ),
        ("terraform plan", "on notes.txt line 23", Vec::new()),
        ("tofu plan", "on notes.txt line 23", Vec::new()),
        ("dune build", "src/x.ml:3:4:", Vec::new()),
        ("ocamlopt -c src/x.ml", "src/x.ml:3:4:", Vec::new()),
        (
            "echo done",
            "src/x.rs:3:4: error",
            vec![loc("src/x.rs", 3, Some(4))],
        ),
        (
            "coqc theories/Foo.v",
            "File \"theories/Foo.v\", line 7, characters 2-9:",
            vec![loc("theories/Foo.v", 7, Some(3))],
        ),
        (
            "rocq compile theories/Foo.v",
            "File \"theories/Foo.v\", line 7, characters 2-9:",
            vec![loc("theories/Foo.v", 7, Some(3))],
        ),
        (
            "isabelle build -b Foo",
            "*** Error (line 5 of \"Foo.thy\")",
            vec![loc("Foo.thy", 5, None)],
        ),
        (
            "java -cp tla2tools.jar tlc2.TLC -config Foo.cfg Foo.tla",
            "Parsing file /tmp/Foo.tla\nline 4, col 9 to line 4, col 9 of module Foo",
            vec![loc("/tmp/Foo.tla", 4, Some(9))],
        ),
        (
            "z3 bad.smt2",
            "(error \"line 3 column 11: unknown constant y\")",
            Vec::new(),
        ),
        (
            "cvc5 bad.smt2",
            "(error \"Parse Error: bad.smt2:7.29: Symbol 'x' not declared\")",
            vec![loc("bad.smt2", 7, Some(29))],
        ),
    ];
    for (command, text, expected) in cases {
        assert_eq!(
            &parse_command(text, command),
            expected,
            "command: {command}"
        );
    }
}

#[test]
fn explicit_tool_overrides_command_and_unknown_names_fall_back() {
    let explicit = analyze(&request("app/main.py:12:3", Some("python"), "cargo test"));
    assert_eq!(explicit.locations, vec![loc("app/main.py", 12, None)]);

    let unknown = analyze(&request("main.tex:7 note", Some("not-a-tool"), ""));
    assert_eq!(unknown.locations, vec![loc("main.tex", 7, None)]);

    let named_generic = analyze(&request("src/x.rs:3:4: error", Some("generic"), ""));
    assert_eq!(named_generic.locations, vec![loc("src/x.rs", 3, Some(4))]);

    let inferred_generic = analyze(&request("src/x.rs:3:4: error", None, ""));
    assert_eq!(
        inferred_generic.locations,
        vec![loc("src/x.rs", 3, Some(4))]
    );
}

#[test]
fn request_defaults_and_response_json_contract() {
    let req: DiagRequest =
        serde_json::from_str(r#"{"text":"src/x.rs:3:4: error"}"#).expect("deserialize");
    assert_eq!(req.command, "");
    assert_eq!(req.tool, None);
    assert_eq!(req.max_chars, 2400);
    assert!(!req.skip_diagnostics);

    let response = analyze(&req);
    assert_eq!(response.locations, vec![loc("src/x.rs", 3, Some(4))]);
    let json = serde_json::to_string(&response).expect("serialize");
    assert!(
        json.contains(r#""locations":[{"path":"src/x.rs","line":3,"col":4}]"#),
        "json: {json}"
    );
    let back: DiagResponse = serde_json::from_str(&json).expect("roundtrip");
    assert_eq!(back, response);

    let without_col = serde_json::to_string(&loc("src/x.rs", 9, None)).expect("serialize");
    assert_eq!(without_col, r#"{"path":"src/x.rs","line":9}"#);
}

#[test]
fn skip_diagnostics_leaves_locations_intact() {
    let req = request("error: boom\n  --> src/main.rs:3:4", Some("cargo"), "");
    let mut skipped = req.clone();
    skipped.skip_diagnostics = true;

    let with = analyze(&req);
    let without = analyze(&skipped);
    assert_eq!(with.locations, vec![loc("src/main.rs", 3, Some(4))]);
    assert_eq!(without.locations, with.locations);
    assert!(!with.diagnostics.is_empty());
    assert!(without.diagnostics.is_empty());
}

#[test]
fn diagnostics_window_anchors_two_lines_before_the_first_error() {
    let mut lines: Vec<String> = (0..40).map(|index| format!("l{index}")).collect();
    lines[10] = "error: boom".to_string();
    let diagnostics = diagnostics_of(&lines.join("\n"), 2400, false);
    assert_eq!(diagnostics, lines[8..28].join("\n"));
}

#[test]
fn diagnostics_fall_back_to_the_last_twenty_lines() {
    let lines: Vec<String> = (0..30).map(|index| format!("l{index}")).collect();
    let diagnostics = diagnostics_of(&lines.join("\n"), 2400, false);
    assert_eq!(diagnostics, lines[10..30].join("\n"));
}

#[test]
fn diagnostics_ignore_non_error_noise() {
    let noise = [
        "Compiling error-chain v0.1.0",
        "Found 0 errors",
        "ℹ fail 0",
        "test handles_error_case ... ok",
        "warning: unused variable",
        "0 FAILED",
    ];
    let mut lines: Vec<String> = noise.iter().map(|line| line.to_string()).collect();
    lines.extend((0..30).map(|index| format!("tail {index}")));
    let diagnostics = diagnostics_of(&lines.join("\n"), 2400, false);
    let expected: Vec<String> = (10..30).map(|index| format!("tail {index}")).collect();
    assert_eq!(diagnostics, expected.join("\n"));
}

#[test]
fn diagnostics_anchor_on_every_supported_error_shape() {
    let anchors = [
        "error: boom",
        "TypeError: boom",
        "error TS2322: wrong type",
        "error[E0308]: mismatched types",
        "error [E0308]: mismatched types",
        "error(lean.unknownIdentifier): unknown",
        "CMake Error at CMakeLists.txt:3",
        "FAILED tests::it_works",
        "thread 'main' panicked at src/lib.rs:1:1",
        "Traceback (most recent call last):",
        "AssertionError: nope",
        "✖ failing test",
        "  not ok 1 - failing test",
    ];
    for anchor in anchors {
        let mut lines: Vec<String> = vec![anchor.to_string()];
        lines.extend((0..29).map(|index| format!("l{index}")));
        let diagnostics = diagnostics_of(&lines.join("\n"), 2400, false);
        assert!(
            diagnostics.starts_with(anchor),
            "anchor not detected: {anchor:?} -> {diagnostics:?}"
        );
    }
}

#[test]
fn diagnostics_truncate_to_max_chars() {
    let text = format!("error: boom\n{}", "detail ".repeat(100));
    let diagnostics = diagnostics_of(&text, 20, false);
    assert_eq!(diagnostics.chars().count(), 20);
    assert!(
        diagnostics.starts_with("error: boom"),
        "got {diagnostics:?}"
    );
}

#[test]
fn diagnostics_window_clamps_at_end_of_output() {
    let mut lines: Vec<String> = (0..40).map(|index| format!("l{index}")).collect();
    lines[39] = "error: boom".to_string();
    assert_eq!(
        diagnostics_of(&lines.join("\n"), 2400, false),
        lines[37..40].join("\n")
    );
}

#[test]
fn diagnostics_handle_trailing_empty_lines_and_empty_text() {
    let mut lines: Vec<String> = (0..30).map(|index| format!("l{index}")).collect();
    lines[5] = "error: boom".to_string();
    assert_eq!(
        diagnostics_of(&format!("{}\n", lines.join("\n")), 2400, false),
        lines[3..23].join("\n")
    );
    // Only one trailing empty line is dropped, and the extra one falls outside the window.
    assert_eq!(
        diagnostics_of(&format!("{}\n\n", lines.join("\n")), 2400, false),
        lines[3..23].join("\n")
    );
    assert_eq!(diagnostics_of("", 2400, false), "");
    assert_eq!(diagnostics_of("\n\n\n", 2400, false), "\n\n");
}

#[test]
fn diagnostics_normalize_crlf_line_endings() {
    let mut lines: Vec<String> = (0..30).map(|index| format!("l{index}")).collect();
    lines[5] = "error: boom".to_string();
    let diagnostics = diagnostics_of(&lines.join("\r\n"), 2400, false);
    assert_eq!(diagnostics, lines[3..23].join("\n"));
    assert!(!diagnostics.contains('\r'));
}
#[test]
fn coq_parses_file_headers_and_rejects_pathless_input() {
    // Header from `coqpp/coqpp_parser.ml`; recorded sample from
    // JasonGross/coq-tools `examples/run-example-012.sh`.
    let text = "\
File \"theories/Foo.v\", line 7, characters 2-9:
Error: The reference x was not found.
Toplevel input, characters 0-5:
Error: Only the first error is shown.";
    assert_eq!(parse(text, "coq"), vec![loc("theories/Foo.v", 7, Some(3))]);
    assert_eq!(
        parse("File \"Foo.v\", line 12, characters 0-0:\nError: x", "coq"),
        vec![loc("Foo.v", 12, Some(1))]
    );
    assert!(parse("Toplevel input, characters 0-5:\nError: x", "coq").is_empty());
    assert!(parse("File \"plugin.ml\", line 3, characters 0-1:", "coq").is_empty());
}

#[test]
fn isabelle_parses_line_of_file_locations() {
    // Recorded in the Isabelle/HOL support wiki: `*** Inner syntax error
    // (line 5 of "Scratch.thy") at ...`.
    let text = "*** Inner syntax error (line 5 of \"Scratch.thy\") at \"if x = 0\"\n\
*** Failed to parse proposition";
    assert_eq!(parse(text, "isabelle"), vec![loc("Scratch.thy", 5, None)]);
    assert_eq!(
        parse(
            "*** Error (line 12 of \"~~/src/HOL/Fun.thy\"): bad",
            "isabelle"
        ),
        vec![loc("~~/src/HOL/Fun.thy", 12, None)]
    );
    assert!(parse("*** Error (line 5 of \"<stdin>\")", "isabelle").is_empty());
}

#[test]
fn tla_resolves_module_locations_through_parsed_file_records() {
    // SANY `Parsing file` + `Location.toString`; TLC `CallStack` output.
    let text = "\
Parsing file /tmp/spec/Foo.tla
line 4, col 9 to line 4, col 9 of module Foo
0. Line 7, column 3 to line 9, column 15 in Foo";
    assert_eq!(
        parse(text, "tla"),
        vec![
            loc("/tmp/spec/Foo.tla", 4, Some(9)),
            loc("/tmp/spec/Foo.tla", 7, Some(3)),
        ]
    );

    assert!(parse("line 4, col 9 to line 4, col 9 of module ParseError", "tla").is_empty());
    assert!(parse(
        "Parsing file /tmp/spec/Other.tla\nline 4, col 9 to line 4, col 9 of module Foo",
        "tla"
    )
    .is_empty());
    assert_eq!(
        parse(
            "Parsing module Bar in file /tmp/spec/Bar.tla\n\
line 2, col 1 to line 2, col 4 of module Bar",
            "tla"
        ),
        vec![loc("/tmp/spec/Bar.tla", 2, Some(1))]
    );
}

#[test]
fn smtlib2_parses_cvc5_paths_and_rejects_pathless_solver_errors() {
    // cvc5 `test/regress/cli/regress1/errorcrash.smt2`; z3 5.4.1 local output.
    assert_eq!(
        parse(
            "(error \"Parse Error: errorcrash.smt2:7.29: Symbol 'Array' not declared as a type\")",
            "smtlib2"
        ),
        vec![loc("errorcrash.smt2", 7, Some(29))]
    );
    assert_eq!(
        parse(
            "(error \"Parse Error: /tmp/smt/bad.smt2:4.31: no such symbol\")",
            "smtlib2"
        ),
        vec![loc("/tmp/smt/bad.smt2", 4, Some(31))]
    );
    assert!(parse(
        "(error \"line 3 column 11: unknown constant y\")\nsat",
        "smtlib2"
    )
    .is_empty());
    assert!(parse(
        "(error \"Parse Error: <stdin>:1.10: unknown constant y\")",
        "smtlib2"
    )
    .is_empty());
}

#[test]
fn pathless_formal_diagnostics_keep_bounded_raw_output() {
    let z3 = "(error \"line 3 column 11: unknown constant y\")\nsat";
    assert!(diagnostics_of(z3, 2400, false).contains("line 3 column 11"));
    let tla = "line 4, col 9 to line 4, col 9 of module ParseError\n*** Errors: 4";
    assert!(diagnostics_of(tla, 2400, false).contains("of module ParseError"));
    let coq = "Toplevel input, characters 0-5:\nError: x";
    assert!(diagnostics_of(coq, 2400, false).contains("Toplevel input"));
}

#[test]
fn explicit_formal_tools_override_commands() {
    assert_eq!(
        analyze(&request(
            "File \"theories/Foo.v\", line 7, characters 2-9:",
            Some("coq"),
            "cargo test"
        ))
        .locations,
        vec![loc("theories/Foo.v", 7, Some(3))]
    );
    assert_eq!(
        analyze(&request(
            "*** Error (line 5 of \"Scratch.thy\")",
            Some("isabelle"),
            ""
        ))
        .locations,
        vec![loc("Scratch.thy", 5, None)]
    );
    assert_eq!(
        analyze(&request(
            "Parsing file /tmp/Foo.tla\nline 4, col 9 to line 4, col 9 of module Foo",
            Some("tla"),
            ""
        ))
        .locations,
        vec![loc("/tmp/Foo.tla", 4, Some(9))]
    );
    assert_eq!(
        analyze(&request(
            "(error \"Parse Error: bad.smt2:7.29: x\")",
            Some("smtlib2"),
            ""
        ))
        .locations,
        vec![loc("bad.smt2", 7, Some(29))]
    );
}

#[test]
fn generic_parser_does_not_absorb_formal_locations() {
    assert!(parse("line 4, col 9 to line 4, col 9 of module Foo", "generic").is_empty());
    assert!(parse("(error \"Parse Error: bad.smt2:7.29: x\")", "generic").is_empty());
    assert!(parse(
        "*** Inner syntax error (line 5 of \"Scratch.thy\")",
        "generic"
    )
    .is_empty());
}

#[test]
fn lean_diagnostics_strip_lake_noise_and_extract_locations() {
    let text = concat!(
        "⚠ [9056/9059] Built Spike.WedinFree (6.5s)\n",
        "warning: Spike/WedinFree.lean: imports `Mathlib` from package `mathlib`, which is designed for use with the module system; consider adding `module` to the start of this file\n",
        "✖ [9057/9059] Building Spike.MisrAndSsc (6.9s)\n",
        "warning: Spike/MisrAndSsc.lean: imports `Mathlib` from package `mathlib`, which is designed for use with the module system; consider adding `module` to the start of this file\n",
        "trace: .> LEAN_PATH=/Users/dzz/projects/spike/.lake/packages/Cli/.lake/build/lib/lean:/Users/dzz/projects/lean/mathlib4/.lake/build/lib/lean /Users/dzz/.elan/toolchains/leanprover--lean4---v4.35.0/bin/lean /Users/dzz/projects/spike/Spike/MisrAndSsc.lean --json\n",
        "error: Spike/MisrAndSsc.lean:11:4: failed to compile definition, consider marking it as 'noncomputable'\n",
        "info: Spike/MisrAndSsc.lean:66:51: Try this:\n",
        "  [apply] ring_nf\n",
        "  \n",
        "  The `ring` tactic failed to close the goal.\n",
        "error: Spike/MisrAndSsc.lean:66:48: unsolved goals\n",
        "u : ℝ\n",
        "trace : ℝ\n",
        "⊢ u ^ 2 = 0\n",
        "error: Spike/MisrAndSsc.lean:89:67: failed to prove positivity\n",
        "error: Lean exited with code 1\n",
        "Some required targets logged failures:\n",
        "- Spike.MisrAndSsc\n",
        "error: build failed\n"
    );
    let resp = analyze(&request(text, None, "lake build"));
    assert_eq!(
        resp.diagnostics,
        concat!(
            "error: Spike/MisrAndSsc.lean:11:4: failed to compile definition, consider marking it as 'noncomputable'\n",
            "error: Spike/MisrAndSsc.lean:66:48: unsolved goals\n",
            "u : ℝ\n",
            "trace : ℝ\n",
            "⊢ u ^ 2 = 0\n",
            "error: Spike/MisrAndSsc.lean:89:67: failed to prove positivity"
        )
    );
    assert_eq!(
        resp.locations,
        vec![
            loc("Spike/MisrAndSsc.lean", 11, Some(4)),
            loc("Spike/MisrAndSsc.lean", 66, Some(48)),
            loc("Spike/MisrAndSsc.lean", 89, Some(67)),
        ]
    );
    assert!(!resp.truncated);
}

#[test]
fn lean_diagnostics_handle_wfail_direct_lean_and_crashes() {
    // 1. `--wfail`: warning-only build failure preserves warnings and build failed.
    let wfail = concat!(
        "⚠ [2/3] Replaying Probe.Ok\n",
        "trace: .> LEAN_PATH=/tmp/x /bin/lean Probe/Ok.lean --json\n",
        "warning: Probe/Ok.lean:1:4: declaration uses `sorry`\n",
        "Some required targets logged failures:\n",
        "- Probe.Ok\n",
        "error: build failed\n"
    );
    let wfail_resp = analyze(&request(wfail, None, "lake build --wfail"));
    assert_eq!(
        wfail_resp.diagnostics,
        "warning: Probe/Ok.lean:1:4: declaration uses `sorry`\nerror: build failed"
    );
    assert!(wfail_resp.locations.is_empty());

    // 2. Direct `lean`: drops warnings, keeps named & plain error bodies (including blank lines).
    let direct = concat!(
        "/tmp/Bad.lean:1:12: warning: unused variable\n\nHint: rename to `_`\n",
        "/tmp/Bad.lean:3:18: error(lean.unknownIdentifier): Unknown identifier `x`\n",
        "/tmp/Bad.lean:4:18: error: Type mismatch\n  \"hi\"\nhas type\n  String\n"
    );
    let direct_resp = analyze(&request(direct, None, "lean /tmp/Bad.lean"));
    assert_eq!(
        direct_resp.diagnostics,
        concat!(
            "/tmp/Bad.lean:3:18: error(lean.unknownIdentifier): Unknown identifier `x`\n",
            "/tmp/Bad.lean:4:18: error: Type mismatch\n  \"hi\"\nhas type\n  String"
        )
    );
    assert_eq!(
        direct_resp.locations,
        vec![
            loc("/tmp/Bad.lean", 3, Some(18)),
            loc("/tmp/Bad.lean", 4, Some(18))
        ]
    );

    // 3. Process crash / OOM without Lean error messages keeps failing target & exit code, drops trace and prior warnings.
    let crash = concat!(
        "⚠ [1/4] Built Probe.Ok (1.0s)\n",
        "warning: Probe/Ok.lean:1:4: declaration uses `sorry`\n",
        "✖ [2/4] Building Probe.Bad (12.3s)\n",
        "trace: .> LEAN_PATH=/tmp/x /bin/lean Probe/Bad.lean --json\n",
        "error: Lean exited with code 137\n",
        "Some required targets logged failures:\n",
        "- Probe.Bad\n",
        "error: build failed\n"
    );
    let crash_resp = analyze(&request(crash, None, "lake build"));
    assert!(crash_resp
        .diagnostics
        .contains("✖ [2/4] Building Probe.Bad"));
    assert!(crash_resp
        .diagnostics
        .contains("error: Lean exited with code 137"));
    assert!(!crash_resp.diagnostics.contains("LEAN_PATH="));
    assert!(!crash_resp.diagnostics.contains("Probe/Ok.lean"));

    // 4. Truncation reports `truncated: true` when exceeding `max_chars`.
    let mut capped = request(direct, Some("lean"), "");
    capped.max_chars = 40;
    let capped_resp = analyze(&capped);
    assert_eq!(capped_resp.diagnostics.chars().count(), 40);
    assert!(capped_resp.truncated);

    // 5. ANSI-colored Lake output strips escape codes before filtering and location extraction.
    let ansi = concat!(
        "\u{1b}[33m⚠ [1/2] Built A\u{1b}[0m\n",
        "\u{1b}[33mwarning:\u{1b}[0m A.lean: imports `Mathlib`\n",
        "\u{1b}[31merror:\u{1b}[0m B.lean:7:2: unknown tactic\n"
    );
    let ansi_resp = analyze(&request(ansi, None, "lake build"));
    assert_eq!(ansi_resp.diagnostics, "error: B.lean:7:2: unknown tactic");
    assert_eq!(ansi_resp.locations, vec![loc("B.lean", 7, Some(2))]);

    // 6. `lake test` runtime failure drops prior build warnings and keeps test failure output.
    let test_fail = concat!(
        "⚠ [1/2] Built MyLib (2.0s)\n",
        "warning: MyLib.lean: imports `Mathlib`\n",
        "✔ [2/2] Built MyTest (1.0s)\n",
        "Running test suite...\n",
        "FAIL: test_add expected 4 got 5\n"
    );
    let test_resp = analyze(&request(test_fail, None, "lake test"));
    assert_eq!(
        test_resp.diagnostics,
        "Running test suite...\nFAIL: test_add expected 4 got 5"
    );

    // 7. Pathless error under a failing target keeps the target header.
    let pathless = concat!(
        "✖ [2/4] Building Probe.Bad (1.2s)\n",
        "trace: .> LEAN_PATH=/tmp/x /bin/lean Probe/Bad.lean --json\n",
        "error: maximum recursion depth has been reached\n",
        "error: build failed\n"
    );
    let pathless_resp = analyze(&request(pathless, None, "lake build"));
    assert_eq!(
        pathless_resp.diagnostics,
        "✖ [2/4] Building Probe.Bad (1.2s)\nerror: maximum recursion depth has been reached"
    );
}
