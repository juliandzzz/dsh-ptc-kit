use std::fs;
use std::path::PathBuf;

use ptc_kit::hash::line_hash;
use ptc_kit::patch::{stage_patch, EditOpSpec, FileStageSpec, StageRequest};
use ptc_kit::search::{glob_files, grep_lines, GlobRequest, GrepRequest};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ptc-kit-search-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn glob_matches_relative_to_path_and_respects_gitignore() {
    let dir = temp_dir("glob");
    fs::create_dir_all(dir.join(".git")).unwrap();
    fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(dir.join(".gitignore"), "target/\n*.ignored\n").unwrap();
    fs::create_dir_all(dir.join("notes/parts/01/core")).unwrap();
    fs::create_dir_all(dir.join("notes/parts/01/extended")).unwrap();
    fs::create_dir_all(dir.join("target")).unwrap();
    fs::write(dir.join("notes/parts/01/core/ch01.typ"), "= Ch1\n").unwrap();
    fs::write(dir.join("notes/parts/01/extended/ch02.typ"), "= Ch2\n").unwrap();
    fs::write(dir.join("target/build.typ"), "ignored\n").unwrap();
    fs::write(dir.join("notes/parts/01/core/skip.ignored"), "ignored\n").unwrap();

    // Relative pattern with `/` alongside `path` MUST match inside `path`!
    let rel = glob_files(&GlobRequest {
        pattern: "core/*.typ".to_string(),
        path: Some(dir.join("notes/parts/01").to_string_lossy().into_owned()),
        ignored: false,
        follow_links: false,
        max_results: 2000,
    });
    assert!(rel.ok, "{:?}", rel.error);
    assert_eq!(rel.total, 1);
    assert!(rel.paths[0].ends_with("notes/parts/01/core/ch01.typ"));

    // Default ignores `target/` and `.git/`, `ignored: true` includes `target/` but STILL excludes `.git/`
    let def = glob_files(&GlobRequest {
        pattern: "*.typ".to_string(),
        path: Some(dir.to_string_lossy().into_owned()),
        ignored: false,
        follow_links: false,
        max_results: 2000,
    });
    assert!(def.ok);
    assert_eq!(def.total, 2);

    let with_ign = glob_files(&GlobRequest {
        pattern: "*".to_string(),
        path: Some(dir.to_string_lossy().into_owned()),
        ignored: true,
        follow_links: false,
        max_results: 2000,
    });
    assert!(with_ign.ok);
    assert!(with_ign.paths.iter().any(|p| p.ends_with("target/build.typ")));
    assert!(!with_ign.paths.iter().any(|p| p.contains("/.git/")));

    // Truncation cap reports exact total
    let capped = glob_files(&GlobRequest {
        pattern: "*.typ".to_string(),
        path: Some(dir.to_string_lossy().into_owned()),
        ignored: false,
        follow_links: false,
        max_results: 1,
    });
    assert!(capped.ok);
    assert_eq!(capped.total, 2);
    assert!(capped.truncated);
    assert_eq!(capped.paths.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn grep_hashes_in_one_pass_supports_literal_ignore_case_and_relative_include() {
    let dir = temp_dir("grep");
    fs::create_dir_all(dir.join(".git")).unwrap();
    fs::write(dir.join(".gitignore"), "dist/\n").unwrap();
    fs::create_dir_all(dir.join("src/sub")).unwrap();
    fs::create_dir_all(dir.join("dist")).unwrap();
    fs::write(dir.join("src/sub/a.ts"), "export const x = @[book_ref(1)];\nexport const Y = 2;\n").unwrap();
    fs::write(dir.join("src/b.ts"), "export const z = @[book_ref(2)];\n").unwrap();
    fs::write(dir.join("dist/gen.ts"), "export const g = @[book_ref(3)];\n").unwrap();
    fs::write(dir.join("src/bin.dat"), [0u8, b'@', b'[', b'b']).unwrap();

    // Literal search with regex metacharacters + relative include with `/`
    let lit = grep_lines(&GrepRequest {
        pattern: "@[book_ref(".to_string(),
        path: Some(dir.join("src").to_string_lossy().into_owned()),
        include: Some("sub/*.ts".to_string()),
        literal: true,
        ignore_case: false,
        ignored: false,
        follow_links: false,
        max_matches: 500,
        max_file_bytes: 8 * 1024 * 1024,
    });
    assert!(lit.ok, "{:?}", lit.error);
    assert_eq!(lit.matches.len(), 1);
    assert!(!lit.truncated);
    assert_eq!(lit.matches[0].line_number, 1);
    assert_eq!(
        lit.matches[0].line_ref,
        format!("1#{}", line_hash("export const x = @[book_ref(1)];"))
    );

    // Case-insensitive search respects .gitignore (skips dist/gen.ts)
    let ci = grep_lines(&GrepRequest {
        pattern: "const y".to_string(),
        path: Some(dir.to_string_lossy().into_owned()),
        include: None,
        literal: false,
        ignore_case: true,
        ignored: false,
        follow_links: false,
        max_matches: 500,
        max_file_bytes: 8 * 1024 * 1024,
    });
    assert!(ci.ok);
    assert_eq!(ci.matches.len(), 1);
    assert_eq!(ci.matches[0].line_number, 2);

    // maxMatches cap truncates cleanly
    let capped = grep_lines(&GrepRequest {
        pattern: "book_ref".to_string(),
        path: Some(dir.to_string_lossy().into_owned()),
        include: None,
        literal: true,
        ignore_case: false,
        ignored: false,
        follow_links: false,
        max_matches: 1,
        max_file_bytes: 8 * 1024 * 1024,
    });
    assert!(capped.ok);
    assert_eq!(capped.matches.len(), 1);
    assert!(capped.truncated);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn stage_patch_emit_after_preserves_crlf_and_trailing_newline() {
    let req = StageRequest {
        files: vec![FileStageSpec {
            path: "win.txt".to_string(),
            disk_path: None,
            text: Some("one\r\ntwo\r\n".to_string()),
            ops: vec![EditOpSpec::Find {
                find: "two".to_string(),
                replace: "TWO".to_string(),
                all: false,
                in_symbol: None,
            }],
        }],
    };
    let resp = stage_patch(&req);
    assert!(resp.ok, "{:?}", resp.error);
    assert_eq!(resp.files[0].after_content.as_deref(), Some("one\r\nTWO\r\n"));
}

#[cfg(unix)]
#[test]
fn glob_and_grep_follow_links_opt_in() {
    use std::os::unix::fs::symlink;
    let dir = temp_dir("symlink-root");
    let external = temp_dir("symlink-ext");
    fs::write(external.join("SKILL.md"), "needle_symlink_match\n").unwrap();
    symlink(&external, dir.join("linked-skill")).unwrap();

    let skipped = glob_files(&GlobRequest {
        pattern: "**/SKILL.md".to_string(),
        path: Some(dir.to_string_lossy().into_owned()),
        ignored: false,
        follow_links: false,
        max_results: 100,
    });
    assert!(skipped.ok);
    assert!(skipped.paths.is_empty());

    let followed = glob_files(&GlobRequest {
        pattern: "**/SKILL.md".to_string(),
        path: Some(dir.to_string_lossy().into_owned()),
        ignored: false,
        follow_links: true,
        max_results: 100,
    });
    assert!(followed.ok);
    assert_eq!(followed.paths.len(), 1);

    let grepped = grep_lines(&GrepRequest {
        pattern: "needle_symlink_match".to_string(),
        path: Some(dir.to_string_lossy().into_owned()),
        include: None,
        literal: true,
        ignore_case: false,
        ignored: false,
        follow_links: true,
        max_matches: 100,
        max_file_bytes: 1024 * 1024,
    });
    assert!(grepped.ok);
    assert_eq!(grepped.matches.len(), 1);

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&external);
}

#[test]
fn grep_preserves_crlf_line_hash_and_skips_oversized_files() {
    let dir = temp_dir("crlf-size");
    fs::write(dir.join("win.txt"), "alpha\r\nbeta_target\r\n").unwrap();
    fs::write(dir.join("big.txt"), format!("{}\nbeta_target\n", "x".repeat(2048))).unwrap();

    let resp = grep_lines(&GrepRequest {
        pattern: "^beta_target$".to_string(),
        path: Some(dir.to_string_lossy().into_owned()),
        include: None,
        literal: false,
        ignore_case: false,
        ignored: false,
        follow_links: false,
        max_matches: 100,
        max_file_bytes: 512,
    });
    assert!(resp.ok, "{:?}", resp.error);
    assert_eq!(resp.matches.len(), 1);
    assert!(resp.matches[0].path.ends_with("win.txt"));
    assert_eq!(resp.matches[0].line_number, 2);
    assert_eq!(resp.matches[0].line, "beta_target");
    assert_eq!(resp.matches[0].line_ref, format!("2#{}", line_hash("beta_target")));

    let _ = fs::remove_dir_all(&dir);
}