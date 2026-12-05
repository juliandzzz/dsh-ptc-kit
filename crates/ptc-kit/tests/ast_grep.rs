//! Behavioral contract for structural AST pattern search and `patch` AST rewrites.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use ptc_kit::ast_grep::{ast_grep_at, collect_file_rewrites, AstGrepRequest};
use ptc_kit::cancel;
use ptc_kit::hash::line_hash;
use ptc_kit::patch::{stage_patch, EditOpSpec, FileStageSpec, StageRequest};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ptc-kit-ast-grep-{tag}-{}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn base_request(pattern: &str, path: &str) -> AstGrepRequest {
    AstGrepRequest {
        pattern: pattern.to_string(),
        path: path.to_string(),
        lang: None,
        include: None,
        selector: None,
        strictness: None,
        ignored: false,
        follow_links: false,
        max_matches: 200,
        max_file_bytes: 8 * 1024 * 1024,
    }
}

#[test]
fn expando_char_works_across_major_compiled_grammars() {
    // Verify `pattern` with `$A` / `$$$ARGS` parses and matches cleanly on each grammar.
    let cases: &[(&str, &str, &str, &str)] = &[
        ("a.ts", "const x = foo(1, 2);", "foo($A, $B)", "bar($B, $A)"),
        (
            "a.tsx",
            "const el = <Btn label={x} />;",
            "<Btn label={$V} />",
            "<Button title={$V} />",
        ),
        (
            "a.js",
            "foo(1, 2, 3);",
            "foo($A, $$$REST)",
            "bar($$$REST, $A)",
        ),
        (
            "a.rs",
            "fn demo() { foo(1, 2); }",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.py",
            "def demo():\n    return foo(1, 2)\n",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.go",
            "package p\nfunc f() { foo(1, 2) }\n",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.c",
            "void f(void) { foo(1, 2); }",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.cpp",
            "void f() { foo(1, 2); }",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.cs",
            "class C { void M() { Foo(1, 2); } }",
            "Foo($A, $B)",
            "Bar($B, $A)",
        ),
        (
            "a.java",
            "class C { void m() { foo(1, 2); } }",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.swift",
            "func f() { foo(1, 2) }",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.kt",
            "fun f() { foo(1, 2) }",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.rb",
            "def f\n  foo(1, 2)\nend\n",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.lua",
            "local x = foo(1, 2)\n",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.zig",
            "pub fn f() void { foo(1, 2); }\n",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.dart",
            "class Box { int x = 1; }\n",
            "class $NAME { $$$BODY }",
            "class $NAME { final int y = 2; }",
        ),
        (
            "a.ex",
            "defmodule M do\n  def f, do: foo(1, 2)\nend\n",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.jl",
            "function f()\n  foo(1, 2)\nend\n",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        (
            "a.r",
            "x <- foo(1, 2)\n",
            "x <- foo($A, $B)",
            "x <- bar($B, $A)",
        ),
        (
            "a.scala",
            "object M { def f() = foo(1, 2) }\n",
            "foo($A, $B)",
            "bar($B, $A)",
        ),
        ("a.hs", "f x = foo x 1\n", "foo $A $B", "bar $B $A"),
        ("a.ml", "let f x = foo x 1\n", "foo $A $B", "bar $B $A"),
        ("a.sh", "echo hello\n", "echo $A", "printf $A"),
    ];
    let mut failures = Vec::new();
    for &(file, src, pat, rep) in cases {
        match collect_file_rewrites(file, src, pat, rep, None, None, None) {
            Ok(hits) if hits.len() == 1 => {}
            Ok(hits) => failures.push(format!("{file} ({pat}): expected 1 hit, got {hits:?}")),
            Err(e) => failures.push(format!("{file} ({pat}): err: {e}")),
        }
    }
    assert!(failures.is_empty(), "failures:\n{}", failures.join("\n"));
}

#[test]
fn ast_grep_matches_multiline_ignores_comments_and_extracts_captures_refs_and_enclosing() {
    let dir = temp_dir("multiline");
    let ts = [
        "// createClient(commented, out)",
        "export class Service {",
        "  connect() {",
        "    const s = \"createClient(inString, ignored)\";",
        "    return createClient(",
        "      host,",
        "      8080,",
        "      { tls: true },",
        "    );",
        "  }",
        "}",
    ]
    .join("\n");
    fs::write(dir.join("service.ts"), &ts).unwrap();
    fs::write(dir.join("notes.md"), "createClient(a, b)").unwrap();

    let req = base_request("createClient($HOST, $$$REST)", ".");
    let resp = ast_grep_at(&req, Some(&dir));
    assert!(resp.ok, "err: {:?}", resp.error);
    assert!(!resp.truncated);
    assert_eq!(resp.matches.len(), 1);
    let m = &resp.matches[0];
    assert_eq!(m.path, "service.ts");
    assert_eq!(m.language, "ts");
    assert_eq!(m.start_line, 5);
    assert_eq!(m.end_line, 9);
    assert_eq!(
        m.start_ref,
        format!("5#{}", line_hash("    return createClient("))
    );
    assert_eq!(m.end_ref, format!("9#{}", line_hash("    );")));
    assert_eq!(m.captures.get("HOST").map(String::as_str), Some("host"));
    assert_eq!(
        m.captures.get("REST").map(String::as_str),
        Some("8080,\n      { tls: true },")
    );
    assert_eq!(m.enclosing.as_deref(), Some("Service.connect"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ast_grep_respects_lang_include_selector_strictness_limits_and_cancellation() {
    let dir = temp_dir("options");
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(
        dir.join("a.rs"),
        "struct S { port: u16, host: String }\nfn run() { foo(1); foo(2); foo(3); }\n",
    )
    .unwrap();
    fs::write(dir.join("sub/b.ts"), "foo(1); foo(2);\n").unwrap();
    fs::write(dir.join("proof.lean"), "theorem t : True := trivial\n").unwrap();

    // Explicit lang filters out `.ts` files.
    let mut req = base_request("foo($X)", ".");
    req.lang = Some("rust".to_string());
    let resp = ast_grep_at(&req, Some(&dir));
    assert!(resp.ok);
    assert_eq!(resp.matches.len(), 3);
    assert!(resp.matches.iter().all(|m| m.path == "a.rs"));

    // `max_matches` caps and sets `truncated`.
    req.max_matches = 2;
    let capped = ast_grep_at(&req, Some(&dir));
    assert!(capped.ok);
    assert_eq!(capped.matches.len(), 2);
    assert!(capped.truncated);

    // `selector` matches non-statement fragment (`field_declaration` in Rust).
    let mut sel_req = base_request("struct _S { $NAME: $TY }", "a.rs");
    sel_req.selector = Some("field_declaration".to_string());
    let sel_resp = ast_grep_at(&sel_req, Some(&dir));
    assert!(sel_resp.ok, "err: {:?}", sel_resp.error);
    assert_eq!(sel_resp.matches.len(), 2);
    assert_eq!(
        sel_resp.matches[0].captures.get("NAME").map(String::as_str),
        Some("port")
    );
    assert_eq!(
        sel_resp.matches[0].captures.get("TY").map(String::as_str),
        Some("u16")
    );

    // Unsupported single file reports explicit error.
    let lean_resp = ast_grep_at(&base_request("theorem $T", "proof.lean"), Some(&dir));
    assert!(!lean_resp.ok);
    assert!(lean_resp
        .error
        .as_deref()
        .unwrap_or("")
        .contains("unsupported"));

    // Cancellation stops before emitting matches.
    let flag = Arc::new(AtomicBool::new(true));
    let cancelled = cancel::scope(flag, || {
        ast_grep_at(&base_request("foo($X)", "."), Some(&dir))
    });
    assert!(cancelled.ok);
    assert!(cancelled.matches.is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn patch_ast_rewrite_supports_scoped_codemods_uniqueness_mixing_and_syntax_warning() {
    let ts = [
        "import { oldApi } from \"./legacy\";",
        "export function alpha() {",
        "  // oldApi(comment, ignored)",
        "  const x = oldApi(1, 2);",
        "  const y = oldApi(",
        "    3,",
        "    4,",
        "  );",
        "  return [x, y];",
        "}",
        "export function beta() {",
        "  return oldApi(5, 6);",
        "}",
    ]
    .join("\n")
        + "\n";

    // 1. Default `all: false` rejects ambiguous multiple matches with previews.
    let ambiguous = stage_patch(&StageRequest {
        files: vec![FileStageSpec {
            path: "src/app.ts".to_string(),
            disk_path: None,
            text: Some(ts.clone()),
            ops: vec![EditOpSpec::Ast {
                ast: "oldApi($A, $B)".to_string(),
                rewrite: "newApi({ b: $B, a: $A })".to_string(),
                all: false,
                in_symbol: None,
                selector: None,
                strictness: None,
            }],
        }],
    });
    assert!(!ambiguous.ok);
    let err_msg = ambiguous.error.as_deref().unwrap_or("");
    assert!(err_msg.contains("matched 3 times"), "actual err: {err_msg}");

    // 2. Scoped `in: "beta"` matches uniquely even with `all: false`, mixed with an import line edit.
    let import_ref = format!("1#{}", line_hash("import { oldApi } from \"./legacy\";"));
    let scoped = stage_patch(&StageRequest {
        files: vec![FileStageSpec {
            path: "src/app.ts".to_string(),
            disk_path: None,
            text: Some(ts.clone()),
            ops: vec![
                EditOpSpec::Insert {
                    side: "after".to_string(),
                    anchor: import_ref,
                    lines: vec!["import { newApi } from \"./modern\";".to_string()],
                },
                EditOpSpec::Ast {
                    ast: "oldApi($A, $B)".to_string(),
                    rewrite: "newApi({ b: $B, a: $A })".to_string(),
                    all: false,
                    in_symbol: Some("beta".to_string()),
                    selector: None,
                    strictness: None,
                },
            ],
        }],
    });
    assert!(scoped.ok, "err: {:?}", scoped.error);
    let after = scoped.files[0].after_content.as_deref().unwrap();
    assert!(after.contains("import { newApi } from \"./modern\";"));
    assert!(after.contains("return newApi({ b: 6, a: 5 });"));
    assert!(after.contains("const x = oldApi(1, 2);"));
    assert!(scoped.files[0].syntax_warning.is_none());

    // 3. `all: true` rewrites both single-line and multi-line calls while leaving comments untouched.
    let all_res = stage_patch(&StageRequest {
        files: vec![FileStageSpec {
            path: "src/app.ts".to_string(),
            disk_path: None,
            text: Some(ts),
            ops: vec![EditOpSpec::Ast {
                ast: "oldApi($A, $B)".to_string(),
                rewrite: "newApi($B, $A)".to_string(),
                all: true,
                in_symbol: None,
                selector: None,
                strictness: None,
            }],
        }],
    });
    assert!(all_res.ok, "err: {:?}", all_res.error);
    let after_all = all_res.files[0].after_content.as_deref().unwrap();
    assert!(after_all.contains("// oldApi(comment, ignored)"));
    assert!(after_all.contains("const x = newApi(2, 1);"));
    assert!(after_all.contains("const y = newApi(4, 3);"));
    assert!(after_all.contains("return newApi(6, 5);"));
    assert!(all_res.files[0].syntax_warning.is_none());

    // 4. Nested calls (`foo(foo(1))`) rewrite outer node cleanly without overlap errors.
    let nested = stage_patch(&StageRequest {
        files: vec![FileStageSpec {
            path: "src/nested.ts".to_string(),
            disk_path: None,
            text: Some("const z = foo(foo(1));\n".to_string()),
            ops: vec![EditOpSpec::Ast {
                ast: "foo($X)".to_string(),
                rewrite: "bar($X)".to_string(),
                all: true,
                in_symbol: None,
                selector: None,
                strictness: None,
            }],
        }],
    });
    assert!(nested.ok, "err: {:?}", nested.error);
    assert_eq!(
        nested.files[0].after_content.as_deref(),
        Some("const z = bar(foo(1));\n")
    );

    // 5. Malformed rewrite triggers `syntaxWarning`.
    let broken = stage_patch(&StageRequest {
        files: vec![FileStageSpec {
            path: "src/bad.ts".to_string(),
            disk_path: None,
            text: Some("const z = foo(1);\n".to_string()),
            ops: vec![EditOpSpec::Ast {
                ast: "foo($X)".to_string(),
                rewrite: "bar(($X".to_string(),
                all: false,
                in_symbol: None,
                selector: None,
                strictness: None,
            }],
        }],
    });
    assert!(broken.ok);
    let warn = broken.files[0]
        .syntax_warning
        .as_ref()
        .expect("expected syntaxWarning");
    assert_eq!(warn.before, 0);
    assert!(warn.after > 0);
}
