use std::path::{Path, PathBuf};

use ptc_kit::hash::line_hash;
use ptc_kit::patch::{
    EditOpSpec, EditSummary, FileStageSpec, FileStageSummary, StageRequest, StageResponse,
    SyntaxWarning, stage_patch,
};

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn spec(path: &str, content: &[&str], ops: Vec<EditOpSpec>) -> FileStageSpec {
    let text = if content.is_empty() {
        String::new()
    } else {
        format!("{}\n", content.join("\n"))
    };
    FileStageSpec {
        path: path.to_string(),
        disk_path: None,
        text: Some(text),
        ops,
    }
}

fn stage(files: Vec<FileStageSpec>) -> StageResponse {
    stage_patch(&StageRequest { files })
}

fn one(file: FileStageSpec) -> StageResponse {
    stage(vec![file])
}

fn reference(content: &[&str], line: usize) -> String {
    format!("{line}#{}", line_hash(content[line - 1]))
}

fn range(from: String, to: Option<String>, new_lines: &[&str]) -> EditOpSpec {
    EditOpSpec::Range {
        from,
        to,
        lines: strings(new_lines),
    }
}

fn insert(side: &str, anchor: String, new_lines: &[&str]) -> EditOpSpec {
    EditOpSpec::Insert {
        side: side.to_string(),
        anchor,
        lines: strings(new_lines),
    }
}

fn find_op(find: &str, replace: &str, all: bool) -> EditOpSpec {
    EditOpSpec::Find {
        find: find.to_string(),
        replace: replace.to_string(),
        all,
        in_symbol: None,
    }
}

fn find_in_op(find: &str, replace: &str, all: bool, in_symbol: &str) -> EditOpSpec {
    EditOpSpec::Find {
        find: find.to_string(),
        replace: replace.to_string(),
        all,
        in_symbol: Some(in_symbol.to_string()),
    }
}

fn symbol(symbol: &str, new_lines: &[&str]) -> EditOpSpec {
    EditOpSpec::Symbol {
        symbol: symbol.to_string(),
        lines: strings(new_lines),
    }
}

fn symbol_insert(side: &str, symbol: &str, new_lines: &[&str]) -> EditOpSpec {
    EditOpSpec::SymbolInsert {
        side: side.to_string(),
        symbol: symbol.to_string(),
        lines: strings(new_lines),
    }
}

fn summary(
    old_range: &str,
    new_range: &str,
    removed: usize,
    added: usize,
    delta: isize,
    skipped: Option<bool>,
) -> EditSummary {
    EditSummary {
        old_range: old_range.to_string(),
        new_range: new_range.to_string(),
        removed,
        added,
        delta,
        skipped,
    }
}

fn preview(number: usize, text: &str) -> String {
    format!("{number}#{}| {}", line_hash(text), text)
}

fn temp_file(name: &str, contents: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("ptc-kit-patch-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("file.txt");
    std::fs::write(&path, contents).unwrap();
    path
}

fn cleanup(path: &Path) {
    if let Some(directory) = path.parent() {
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn empty_ops_short_circuits_without_reading_disk() {
    let file = FileStageSpec {
        path: "f.txt".to_string(),
        disk_path: Some("/nonexistent/ptc-kit/never-read.txt".to_string()),
        text: None,
        ops: Vec::new(),
    };
    let response = one(file);
    assert!(response.ok);
    assert!(response.skipped);
    assert_eq!(response.error, None);
    assert_eq!(
        response.files,
        vec![FileStageSummary {
            path: "f.txt".to_string(),
            applied: 0,
            skipped: 0,
            total_lines: None,
            net_delta: 0,
            syntax_warning: None,
            after_content: None,
            edits: Vec::new(),
        }]
    );
}

#[test]
fn single_range_replace_stages_exact_after_content() {
    let content = ["alpha", "beta", "gamma", "delta", "epsilon"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![range(reference(&content, 3), None, &["GAMMA"])],
    ));
    assert!(response.ok);
    assert!(!response.skipped);
    assert_eq!(response.error, None);
    assert_eq!(
        response.files,
        vec![FileStageSummary {
            path: "f.txt".to_string(),
            applied: 1,
            skipped: 0,
            total_lines: Some(5),
            net_delta: 0,
            syntax_warning: None,
            after_content: Some("alpha\nbeta\nGAMMA\ndelta\nepsilon\n".to_string()),
            edits: vec![summary("3", "3", 1, 1, 0, None)],
        }]
    );
}

#[test]
fn insert_before_first_line_and_after_last_line() {
    let content = ["a", "b", "c"];
    let before = one(spec(
        "f.txt",
        &content,
        vec![insert("before", reference(&content, 1), &["zero"])],
    ));
    assert_eq!(
        before.files[0],
        FileStageSummary {
            path: "f.txt".to_string(),
            applied: 1,
            skipped: 0,
            total_lines: Some(4),
            net_delta: 1,
            syntax_warning: None,
            after_content: Some("zero\na\nb\nc\n".to_string()),
            edits: vec![summary("before:1", "1", 0, 1, 1, None)],
        }
    );

    let after = one(spec(
        "f.txt",
        &["a", "b"],
        vec![insert("after", reference(&["a", "b"], 2), &["c"])],
    ));
    assert_eq!(after.files[0].after_content.as_deref(), Some("a\nb\nc\n"));
    assert_eq!(after.files[0].total_lines, Some(3));
    assert_eq!(after.files[0].net_delta, 1);
    assert_eq!(
        after.files[0].edits[0],
        summary("after:2", "3", 0, 1, 1, None)
    );
}

#[test]
fn find_unique_substring_replaces_one_line() {
    let content = ["let x = 1;", "let y = 2;"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![find_op("y = 2", "y = 3", false)],
    ));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("let x = 1;\nlet y = 3;\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("2", "2", 1, 1, 0, None)]
    );
    assert_eq!(response.files[0].applied, 1);
}

#[test]
fn find_all_replaces_each_occurrence_in_one_cluster() {
    let content = ["foo", "bar", "foo"];
    let response = one(spec("f.txt", &content, vec![find_op("foo", "baz", true)]));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("baz\nbar\nbaz\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![
            summary("1", "1", 1, 1, 0, None),
            summary("3", "3", 1, 1, 0, None)
        ]
    );
}

#[test]
fn find_rejects_ambiguous_match_with_bounded_preview() {
    let content = ["foo", "bar", "foo"];
    let response = one(spec("f.txt", &content, vec![find_op("foo", "baz", false)]));
    assert!(!response.ok);
    assert_eq!(response.files, Vec::new());
    let expected = format!(
        "edit: find matched 2 times in f.txt (expected unique match; narrow 'find', pass all: true, or use from/to):\n{}\n{}",
        preview(1, "foo"),
        preview(3, "foo")
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn find_caps_previews_and_reports_total_matches() {
    let content = ["x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8", "x9"];
    let response = one(spec("f.txt", &content, vec![find_op("x", "y", false)]));
    let mut previews: Vec<String> = content
        .iter()
        .take(8)
        .enumerate()
        .map(|(index, line)| preview(index + 1, line))
        .collect();
    previews.push("... (9 total matches)".to_string());
    let expected = format!(
        "edit: find matched 9 times in f.txt (expected unique match; narrow 'find', pass all: true, or use from/to):\n{}",
        previews.join("\n")
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn find_reports_missing_text_with_json_snippet() {
    let response = one(spec("f.txt", &["a"], vec![find_op("nope", "x", false)]));
    assert_eq!(
        response.error,
        Some("edit: find text not found in f.txt: \"nope\"".to_string())
    );

    let long = "x".repeat(130);
    let response = one(spec("f.txt", &["a"], vec![find_op(&long, "y", false)]));
    let expected = format!(
        "edit: find text not found in f.txt: \"{}...\"",
        "x".repeat(120)
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn find_match_ending_in_newline_includes_next_line() {
    let content = ["a", "b", "c"];
    let response = one(spec("f.txt", &content, vec![find_op("a\n", "A\n", false)]));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("A\nb\nc\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("1", "1", 1, 1, 0, None)]
    );
}

#[test]
fn find_normalizes_crlf_in_find_and_replace() {
    let content = ["a", "b"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![find_op("a\r\nb", "c\r\nd", false)],
    ));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("c\nd\n")
    );
}

#[test]
fn replacement_lines_normalize_embedded_newlines() {
    let content = ["a", "b"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![range(reference(&content, 1), None, &["X\r\nY"])],
    ));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("X\nY\nb\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("1", "1-2", 1, 2, 1, None)]
    );
    assert_eq!(response.files[0].total_lines, Some(3));
}

#[test]
fn noop_edit_is_skipped_without_patch() {
    let content = ["a", "b"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![range(reference(&content, 1), None, &["a"])],
    ));
    assert!(response.ok);
    assert!(response.skipped);
    assert_eq!(
        response.files[0],
        FileStageSummary {
            path: "f.txt".to_string(),
            applied: 0,
            skipped: 1,
            total_lines: Some(2),
            net_delta: 0,
            syntax_warning: None,
            after_content: None,
            edits: vec![summary("1", "1", 0, 0, 0, Some(true))],
        }
    );
}

#[test]
fn mixed_noop_and_active_edits_only_patch_active_lines() {
    let content = ["a", "b", "c", "d"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![
            range(reference(&content, 1), None, &["a"]),
            range(reference(&content, 3), None, &["C"]),
        ],
    ));
    assert!(!response.skipped);
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("a\nb\nC\nd\n")
    );
    assert_eq!(response.files[0].applied, 1);
    assert_eq!(response.files[0].skipped, 1);
    assert_eq!(
        response.files[0].edits,
        vec![
            summary("1", "1", 0, 0, 0, Some(true)),
            summary("3", "3", 1, 1, 0, None)
        ]
    );
}

#[test]
fn deleted_lines_use_deleted_new_range() {
    let content = ["a", "b", "c", "d", "e"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![range(
            reference(&content, 2),
            Some(reference(&content, 3)),
            &[],
        )],
    ));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("a\nd\ne\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("2-3", "deleted@2", 2, 0, -2, None)]
    );
    assert_eq!(response.files[0].net_delta, -2);
    assert_eq!(response.files[0].total_lines, Some(3));
}

#[test]
fn cumulative_new_range_accounts_for_prior_delta() {
    let content = ["a", "b", "c", "d"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![
            range(reference(&content, 2), None, &[]),
            range(reference(&content, 4), None, &["D1", "D2"]),
        ],
    ));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("a\nc\nD1\nD2\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![
            summary("2", "deleted@2", 1, 0, -1, None),
            summary("4", "3-4", 1, 2, 1, None)
        ]
    );
    assert_eq!(response.files[0].net_delta, 0);
}

#[test]
fn single_line_hash_mismatch_reports_offset_hint() {
    let content = ["zero", "one", "two", "three", "four"];
    let claimed = format!("2#{}", line_hash("two"));
    let response = one(spec(
        "f.txt",
        &content,
        vec![range(claimed, None, &["TWO"])],
    ));
    let expected = format!(
        "edit: hash mismatch at f.txt:2 (from expected 2#{two}, actual 2#{one})\nHint: hash {two} found at [3#{two}] (offset +1)\nNearby lines:\n{}\n{}\n{}\n{}\n{}",
        preview(1, "zero"),
        preview(2, "one"),
        preview(3, "two"),
        preview(4, "three"),
        preview(5, "four"),
        two = line_hash("two"),
        one = line_hash("one"),
    );
    assert!(!response.ok);
    assert_eq!(response.error, Some(expected));
}

#[test]
fn range_hash_mismatch_reports_matching_range_hint() {
    let content = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"];
    let claimed = format!("1#{}", line_hash("gamma"));
    let claimed_to = format!("2#{}", line_hash("delta"));
    let response = one(spec(
        "f.txt",
        &content,
        vec![range(claimed, Some(claimed_to), &["X"])],
    ));
    let expected = format!(
        "edit: hash mismatch at f.txt:1-2 (from expected 1#{gamma}, actual 1#{alpha}; to expected 2#{delta}, actual 2#{beta})\nHint: matching range found at [3#{gamma}..4#{delta} (offset +2)]\nNearby lines:\n{}\n{}\n{}\n{}\n{}",
        preview(1, "alpha"),
        preview(2, "beta"),
        preview(3, "gamma"),
        preview(4, "delta"),
        preview(5, "epsilon"),
        gamma = line_hash("gamma"),
        alpha = line_hash("alpha"),
        delta = line_hash("delta"),
        beta = line_hash("beta"),
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn range_hash_mismatch_reports_to_only_hint() {
    let content = ["a", "b", "c", "d", "e", "f"];
    let claimed_from = format!("1#{}", line_hash("a"));
    let claimed_to = format!("2#{}", line_hash("e"));
    let response = one(spec(
        "f.txt",
        &content,
        vec![range(claimed_from, Some(claimed_to), &["X"])],
    ));
    let expected = format!(
        "edit: hash mismatch at f.txt:1-2 (to expected 2#{e}, actual 2#{b})\nHint (to): hash {e} found at [5#{e}] (offset +3)\nNearby lines:\n{}\n{}\n{}\n{}\n{}",
        preview(1, "a"),
        preview(2, "b"),
        preview(3, "c"),
        preview(4, "d"),
        preview(5, "e"),
        e = line_hash("e"),
        b = line_hash("b"),
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn hash_hints_are_suppressed_when_too_many_lines_match() {
    let content = ["same", "same", "same", "same", "same", "same", "other"];
    let claimed = format!("7#{}", line_hash("same"));
    let response = one(spec("f.txt", &content, vec![range(claimed, None, &["X"])]));
    let expected = format!(
        "edit: hash mismatch at f.txt:7 (from expected 7#{same}, actual 7#{other})\nNearby lines:\n{}\n{}\n{}\n{}",
        preview(4, "same"),
        preview(5, "same"),
        preview(6, "same"),
        preview(7, "other"),
        same = line_hash("same"),
        other = line_hash("other"),
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn nearby_preview_omits_middle_lines_and_slices_long_text() {
    let mut content: Vec<String> = (1..=20).map(|number| format!("line{number}")).collect();
    let long_line = "z".repeat(150);
    content[0] = long_line.clone();
    let refs: Vec<&str> = content.iter().map(String::as_str).collect();
    let claimed = format!("1#{}", line_hash(refs[1]));
    let claimed_to = format!("15#{}", line_hash(refs[14]));
    let response = one(spec(
        "f.txt",
        &refs,
        vec![range(claimed, Some(claimed_to), &["X"])],
    ));
    let first: String = long_line.chars().take(120).collect();
    let mut nearby = Vec::new();
    nearby.push(format!("1#{}| {first}", line_hash(&long_line)));
    for number in 2..=7 {
        nearby.push(preview(number, refs[number - 1]));
    }
    nearby.push("... (4 lines omitted) ...".to_string());
    for number in 12..=18 {
        nearby.push(preview(number, refs[number - 1]));
    }
    let expected = format!(
        "edit: hash mismatch at f.txt:1-15 (from expected 1#{claimed}, actual 1#{actual})\nHint (from): hash {claimed} found at [2#{claimed}] (offset +1)\nNearby lines:\n{}",
        nearby.join("\n"),
        claimed = line_hash(refs[1]),
        actual = line_hash(refs[0]),
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn long_nearby_line_is_sliced_to_120_chars() {
    let long_line = "z".repeat(150);
    let content = [long_line.as_str(), "alpha"];
    let claimed = format!("2#{}", line_hash(&long_line));
    let response = one(spec("f.txt", &content, vec![range(claimed, None, &["X"])]));
    let first: String = long_line.chars().take(120).collect();
    let expected = format!(
        "edit: hash mismatch at f.txt:2 (from expected 2#{long}, actual 2#{alpha})\nHint: hash {long} found at [1#{long}] (offset -1)\nNearby lines:\n1#{long}| {first}\n2#{alpha}| alpha",
        long = line_hash(&long_line),
        alpha = line_hash("alpha"),
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn overlapping_edits_are_rejected() {
    let content = ["l1", "l2", "l3", "l4", "l5"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![
            range(reference(&content, 1), Some(reference(&content, 2)), &["A"]),
            range(reference(&content, 2), Some(reference(&content, 3)), &["B"]),
        ],
    ));
    assert_eq!(
        response.error,
        Some("Overlapping edits in f.txt: (1-2) overlaps (2-3)".to_string())
    );
}

#[test]
fn conflicting_inserts_are_rejected() {
    let content = ["a", "b"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![
            insert("after", reference(&content, 1), &["x"]),
            insert("before", reference(&content, 2), &["y"]),
        ],
    ));
    assert_eq!(
        response.error,
        Some(
            "Conflicting inserts at the same position in f.txt: (after:1) and (before:2); combine them into one edit"
                .to_string()
        )
    );
}

#[test]
fn multiple_overlap_errors_are_aggregated() {
    let content = ["l1", "l2", "l3", "l4", "l5"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![
            range(reference(&content, 1), Some(reference(&content, 3)), &["A"]),
            range(reference(&content, 2), Some(reference(&content, 4)), &["B"]),
            range(reference(&content, 3), Some(reference(&content, 5)), &["C"]),
        ],
    ));
    let expected = concat!(
        "2 overlapping edit errors in f.txt:\n",
        "[1] Overlapping edits in f.txt: (1-3) overlaps (2-4)\n",
        "[2] Overlapping edits in f.txt: (2-4) overlaps (3-5)"
    );
    assert_eq!(response.error.as_deref(), Some(expected));
}

#[test]
fn multiple_validation_errors_are_aggregated() {
    let content = ["a", "b", "c"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![
            range("99#abc".to_string(), None, &["x"]),
            insert("before", "50#abc".to_string(), &["y"]),
        ],
    ));
    let expected = concat!(
        "2 edit validation errors in f.txt:\n\n",
        "[1] edits[0]: line 99 unavailable in f.txt (3 lines)\n\n",
        "[2] edits[1]: line 50 unavailable in f.txt (3 lines)"
    );
    assert_eq!(response.error.as_deref(), Some(expected));
}

#[test]
fn invalid_ref_and_inconsistent_range_are_rejected() {
    let content = ["a", "b", "c"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![range("nope".to_string(), None, &["x"])],
    ));
    assert_eq!(
        response.error,
        Some("edit.from must match \"line#hash\" (e.g. \"42#a7f\"); got \"nope\"".to_string())
    );

    let response = one(spec(
        "f.txt",
        &content,
        vec![range(
            reference(&content, 3),
            Some(reference(&content, 1)),
            &["x"],
        )],
    ));
    assert_eq!(
        response.error,
        Some("edit: 'to' line (1) must be >= 'from' line (3)".to_string())
    );

    let actual = line_hash("a");
    let other = if line_hash("b") == actual {
        line_hash("c")
    } else {
        line_hash("b")
    };
    let response = one(spec(
        "f.txt",
        &content,
        vec![range(
            format!("1#{actual}"),
            Some(format!("1#{other}")),
            &["x"],
        )],
    ));
    let expected = format!(
        "edit: 'from' (1#{actual}) and 'to' (1#{other}) refer to line 1 with different hashes"
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn empty_file_is_rejected() {
    let response = one(spec(
        "f.txt",
        &[],
        vec![range("1#abc".to_string(), None, &["x"])],
    ));
    assert_eq!(
        response.error,
        Some("File f.txt is empty (0 lines); use tools.write to populate it".to_string())
    );
}

#[test]
fn disk_file_is_read_and_split() {
    let path = temp_file("disk-read", "one\ntwo\nthree\n");
    let path_string = path.to_string_lossy().into_owned();
    let response = one(FileStageSpec {
        path: path_string.clone(),
        disk_path: None,
        text: None,
        ops: vec![range(format!("2#{}", line_hash("two")), None, &["TWO"])],
    });
    assert_eq!(response.files[0].after_content.as_deref(), Some("one\nTWO\nthree\n"));
    assert_eq!(response.files[0].total_lines, Some(3));
    cleanup(&path);
}

#[test]
fn disk_path_overrides_display_path() {
    let path = temp_file("disk-override", "a\nb\n");
    let disk_string = path.to_string_lossy().into_owned();
    let response = one(FileStageSpec {
        path: "display.txt".to_string(),
        disk_path: Some(disk_string),
        text: None,
        ops: vec![range(format!("1#{}", line_hash("a")), None, &["A"])],
    });
    assert_eq!(response.files[0].after_content.as_deref(), Some("A\nb\n"));
    assert_eq!(response.files[0].path, "display.txt");
    cleanup(&path);
}

#[test]
fn provided_text_takes_precedence_over_disk_path() {
    let response = one(FileStageSpec {
        path: "f.txt".to_string(),
        disk_path: Some("/nonexistent/ptc-kit/never-read.txt".to_string()),
        text: Some("a\n".to_string()),
        ops: vec![range("1#abc".to_string(), None, &["A"])],
    });
    assert!(!response.ok);
    assert!(
        response
            .error
            .unwrap()
            .starts_with("edit: hash mismatch at f.txt:1")
    );
}

#[test]
fn missing_disk_file_reports_read_error() {
    let response = one(FileStageSpec {
        path: "/nonexistent/ptc-kit/missing.txt".to_string(),
        disk_path: None,
        text: None,
        ops: vec![range("1#abc".to_string(), None, &["A"])],
    });
    assert!(!response.ok);
    let err = response.error.unwrap();
    assert!(err.contains("cannot read"), "err: {err}");
    assert!(err.contains("/nonexistent/ptc-kit/missing.txt"), "err: {err}");
}

#[test]
fn multiple_files_are_assembled_into_one_patch() {
    let first = ["x"];
    let second = ["y"];
    let response = stage(vec![
        spec(
            "a.txt",
            &first,
            vec![range(reference(&first, 1), None, &["X"])],
        ),
        spec("b.txt", &second, vec![find_op("y", "Y", false)]),
    ]);
    assert_eq!(response.files[0].after_content.as_deref(), Some("X\n"));
    assert_eq!(response.files[1].after_content.as_deref(), Some("Y\n"));
    assert_eq!(response.files.len(), 2);
    assert_eq!(response.files[0].path, "a.txt");
    assert_eq!(response.files[1].path, "b.txt");
}

#[test]
fn multiple_file_failures_are_reported_together() {
    let response = stage(vec![
        spec(
            "a.txt",
            &["x"],
            vec![range(reference(&["x"], 1), None, &["X"])],
        ),
        spec(
            "b.txt",
            &["y"],
            vec![range("99#abc".to_string(), None, &["Y"])],
        ),
        spec("c.txt", &[], vec![range("1#abc".to_string(), None, &["Z"])]),
    ]);
    assert!(!response.ok);
    assert!(!response.skipped);
    assert_eq!(response.files, Vec::new());
    let expected = concat!(
        "patch staging failed on 2 files (zero files modified):\n\n",
        "=== Failure 1 ===\n",
        "edit: line 99 unavailable in b.txt (1 lines)\n\n",
        "=== Failure 2 ===\n",
        "File c.txt is empty (0 lines); use tools.write to populate it"
    );
    assert_eq!(response.error.as_deref(), Some(expected));
}

#[test]
fn single_file_failure_is_returned_directly() {
    let response = stage(vec![
        spec(
            "a.txt",
            &["x"],
            vec![range(reference(&["x"], 1), None, &["X"])],
        ),
        spec(
            "b.txt",
            &["y"],
            vec![range("99#abc".to_string(), None, &["Y"])],
        ),
    ]);
    assert_eq!(
        response.error,
        Some("edit: line 99 unavailable in b.txt (1 lines)".to_string())
    );
    assert_eq!(response.files, Vec::new());
}

#[test]
fn all_files_staged_without_active_hunks_is_skipped() {
    let content = ["a"];
    let response = stage(vec![
        spec(
            "a.txt",
            &content,
            vec![range(reference(&content, 1), None, &["a"])],
        ),
        FileStageSpec {
            path: "b.txt".to_string(),
            disk_path: None,
            text: Some("b\n".to_string()),
            ops: Vec::new(),
        },
    ]);
    assert!(response.ok);
    assert!(response.skipped);
    assert_eq!(response.files.len(), 2);
    assert_eq!(response.files[0].skipped, 1);
    assert_eq!(response.files[1].total_lines, None);
}

#[test]
fn serde_field_names_and_optional_fields() {
    let content = ["alpha", "beta", "gamma", "delta", "epsilon"];
    let response = one(spec(
        "f.txt",
        &content,
        vec![range(reference(&content, 3), None, &["GAMMA"])],
    ));
    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(value["ok"], serde_json::json!(true));
    assert_eq!(value["skipped"], serde_json::json!(false));
    assert_eq!(value["files"][0]["totalLines"], serde_json::json!(5));
    assert_eq!(value["files"][0]["netDelta"], serde_json::json!(0));
    assert_eq!(
        value["files"][0]["edits"][0]["oldRange"],
        serde_json::json!("3")
    );
    assert_eq!(
        value["files"][0]["edits"][0]["newRange"],
        serde_json::json!("3")
    );
    assert_eq!(
        value["files"][0]["edits"][0]["removed"],
        serde_json::json!(1)
    );
    assert_eq!(value["files"][0]["edits"][0]["added"], serde_json::json!(1));
    assert_eq!(value["files"][0]["edits"][0]["delta"], serde_json::json!(0));
    assert!(value["files"][0]["edits"][0].get("skipped").is_none());

    let skipped = one(spec("f.txt", &["a"], vec![]));
    let skipped_value = serde_json::to_value(&skipped).unwrap();
    assert!(skipped_value["files"][0].get("afterContent").is_none());
    assert!(skipped_value["files"][0].get("totalLines").is_none());
}

#[test]
fn request_json_uses_mode_and_ref_field_names() {
    let request: StageRequest = serde_json::from_value(serde_json::json!({
        "files": [{
            "path": "f.txt",
            "text": "a\n",
            "ops": [
                { "mode": "range", "from": "1#abc", "lines": ["A"] },
                { "mode": "insert", "side": "after", "ref": "1#abc", "lines": ["b"] },
                { "mode": "find", "find": "a", "replace": "A", "all": true }
            ]
        }]
    }))
    .unwrap();
    assert_eq!(request.files.len(), 1);
    assert_eq!(request.files[0].ops.len(), 3);
    assert_eq!(request.files[0].text.as_deref(), Some("a\n"));
    assert_eq!(request.files[0].disk_path, None);
    assert!(matches!(
        &request.files[0].ops[0],
        EditOpSpec::Range { from, to: None, lines } if from == "1#abc" && lines == &strings(&["A"])
    ));
    assert!(matches!(
        &request.files[0].ops[1],
        EditOpSpec::Insert { side, anchor, .. } if side == "after" && anchor == "1#abc"
    ));
    assert!(matches!(
        &request.files[0].ops[2],
        EditOpSpec::Find {
            find,
            replace,
            all,
            in_symbol: None,
        } if find == "a" && replace == "A" && *all
    ));
}

#[test]
fn insert_hash_mismatch_reports_drift_hint() {
    let content = ["zero", "one", "two"];
    let claimed = format!("2#{}", line_hash("two"));
    let response = one(spec(
        "f.txt",
        &content,
        vec![insert("before", claimed, &["x"])],
    ));
    let expected = format!(
        "edit: hash mismatch at f.txt:before:2 (before expected 2#{two}, actual 2#{one})\nHint: hash {two} found at [3#{two}] (offset +1)\nNearby lines:\n{}\n{}\n{}",
        preview(1, "zero"),
        preview(2, "one"),
        preview(3, "two"),
        two = line_hash("two"),
        one = line_hash("one"),
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn range_pair_hints_are_suppressed_past_hash_hint_limit() {
    let mut content: Vec<String> = Vec::new();
    for _ in 0..6 {
        content.push("A".to_string());
        content.push("B".to_string());
    }
    content.push("X".to_string());
    content.push("Y".to_string());
    let refs: Vec<&str> = content.iter().map(String::as_str).collect();
    let claimed = format!("13#{}", line_hash("A"));
    let claimed_to = format!("14#{}", line_hash("B"));
    let response = one(spec(
        "f.txt",
        &refs,
        vec![range(claimed, Some(claimed_to), &["Z"])],
    ));
    let nearby: Vec<String> = (10..=14)
        .map(|number| preview(number, refs[number - 1]))
        .collect();
    let expected = format!(
        "edit: hash mismatch at f.txt:13-14 (from expected 13#{a}, actual 13#{x}; to expected 14#{b}, actual 14#{y})\nNearby lines:\n{}",
        nearby.join("\n"),
        a = line_hash("A"),
        b = line_hash("B"),
        x = line_hash("X"),
        y = line_hash("Y"),
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn empty_file_list_is_skipped() {
    let response = stage(Vec::new());
    assert!(response.ok);
    assert!(response.skipped);
    assert_eq!(response.files, Vec::new());
    assert_eq!(response.error, None);
}

#[test]
fn symbol_replace_covers_rust_doc_comments_and_attributes() {
    let content = [
        "/// Adds two numbers.",
        "#[inline]",
        "pub fn add(a: u32, b: u32) -> u32 {",
        "    a + b",
        "}",
        "",
        "pub fn untouched() {}",
    ];
    let response = one(spec(
        "lib.rs",
        &content,
        vec![symbol(
            "add",
            &[
                "pub fn add(a: u32, b: u32) -> u32 {",
                "    b + a",
                "}",
            ],
        )],
    ));
    assert!(response.ok);
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("pub fn add(a: u32, b: u32) -> u32 {\n    b + a\n}\n\npub fn untouched() {}\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("1-5", "1-3", 5, 3, -2, None)]
    );
    assert_eq!(response.files[0].applied, 1);
    assert_eq!(response.files[0].total_lines, Some(5));
    assert_eq!(response.files[0].syntax_warning, None);
}

#[test]
fn symbol_delete_removes_whole_rust_symbol() {
    let content = [
        "/// Old helper.",
        "#[allow(dead_code)]",
        "fn legacy() {",
        "    println!(\"gone\");",
        "}",
        "",
        "fn keep() {}",
    ];
    let response = one(spec("lib.rs", &content, vec![symbol("legacy", &[])]));
    assert!(response.ok);
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("\nfn keep() {}\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("1-5", "deleted@1", 5, 0, -5, None)]
    );
    assert_eq!(response.files[0].total_lines, Some(2));
    assert_eq!(response.files[0].syntax_warning, None);
}

#[test]
fn symbol_replace_covers_typescript_jsdoc() {
    let content = [
        "/** Doubles a value. */",
        "export function double(value: number): number {",
        "    return value * 2;",
        "}",
        "",
        "export const untouched = 1;",
    ];
    let response = one(spec(
        "lib.ts",
        &content,
        vec![symbol(
            "double",
            &[
                "export function double(value: number): number {",
                "    return value * 4;",
                "}",
            ],
        )],
    ));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("export function double(value: number): number {\n    return value * 4;\n}\n\nexport const untouched = 1;\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("1-4", "1-3", 4, 3, -1, None)]
    );
    assert_eq!(response.files[0].total_lines, Some(5));
}

#[test]
fn symbol_insert_before_stages_a_sibling_without_touching_the_closing_brace() {
    let content = [
        "fn alpha() {",
        "    let a = 1;",
        "}",
        "",
        "fn beta() {",
        "    let b = 2;",
        "}",
    ];
    let response = one(spec(
        "lib.rs",
        &content,
        vec![symbol_insert("before", "beta", &["fn gamma() {", "    let c = 3;", "}"])],
    ));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("fn alpha() {\n    let a = 1;\n}\n\nfn gamma() {\n    let c = 3;\n}\nfn beta() {\n    let b = 2;\n}\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("before:beta@5", "5-7", 0, 3, 3, None)]
    );
    assert_eq!(response.files[0].total_lines, Some(10));
    assert_eq!(response.files[0].syntax_warning, None);
}

#[test]
fn symbol_insert_after_stages_a_sibling_without_touching_the_closing_brace() {
    let content = [
        "fn alpha() {",
        "    let a = 1;",
        "}",
        "",
        "fn beta() {",
        "    let b = 2;",
        "}",
    ];
    let response = one(spec(
        "lib.rs",
        &content,
        vec![symbol_insert("after", "alpha", &["fn gamma() {", "    let c = 3;", "}"])],
    ));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("fn alpha() {\n    let a = 1;\n}\nfn gamma() {\n    let c = 3;\n}\n\nfn beta() {\n    let b = 2;\n}\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("after:alpha@3", "4-6", 0, 3, 3, None)]
    );
    assert_eq!(response.files[0].total_lines, Some(10));
}

#[test]
fn find_in_symbol_resolves_literal_repeated_across_functions() {
    let content = [
        "export function alpha(): boolean {",
        "    if (x) {",
        "        return false;",
        "    }",
        "    return true;",
        "}",
        "",
        "export function beta(): boolean {",
        "    return false;",
        "}",
    ];
    let response = one(spec(
        "lib.ts",
        &content,
        vec![find_in_op("return false;", "return 0;", false, "alpha")],
    ));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("export function alpha(): boolean {\n    if (x) {\n        return 0;\n    }\n    return true;\n}\n\nexport function beta(): boolean {\n    return false;\n}\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("3", "3", 1, 1, 0, None)]
    );
    assert_eq!(response.files[0].total_lines, Some(10));

    let ambiguous = one(spec(
        "lib.ts",
        &content,
        vec![find_op("return false;", "return 0;", false)],
    ));
    assert!(!ambiguous.ok);
    assert!(ambiguous.error.unwrap().contains("find matched 2 times in lib.ts"));
}

#[test]
fn find_in_symbol_all_replaces_every_occurrence_inside_symbol() {
    let content = [
        "fn alpha() {",
        "    check(false);",
        "    check(false);",
        "}",
        "",
        "fn beta() {",
        "    check(false);",
        "}",
    ];
    let response = one(spec(
        "lib.rs",
        &content,
        vec![find_in_op("check(false);", "check(true);", true, "alpha")],
    ));
    assert_eq!(
        response.files[0].after_content.as_deref(),
        Some("fn alpha() {\n    check(true);\n    check(true);\n}\n\nfn beta() {\n    check(false);\n}\n")
    );
    assert_eq!(
        response.files[0].edits,
        vec![summary("2", "2", 1, 1, 0, None), summary("3", "3", 1, 1, 0, None)]
    );
    assert_eq!(response.files[0].total_lines, Some(8));
}

#[test]
fn find_in_symbol_scopes_markdown_sections() {
    let content = [
        "# Guide",
        "",
        "Install with npm.",
        "",
        "## Setup",
        "",
        "Run npm install here.",
        "",
        "## Usage",
        "",
        "Run npm start here.",
    ];
    let response = one(spec(
        "guide.md",
        &content,
        vec![find_in_op("npm", "pnpm", true, "Setup")],
    ));
    let after = response.files[0].after_content.as_deref().unwrap();
    assert!(after.contains("Run pnpm install here."));
    assert!(after.contains("Run npm start here."));
    assert!(!after.contains("pnpm start"));
    assert_eq!(
        response.files[0].edits,
        vec![summary("7", "7", 1, 1, 0, None)]
    );
    assert_eq!(response.files[0].total_lines, Some(11));
}

#[test]
fn find_in_symbol_reports_ambiguity_inside_scope() {
    let content = [
        "export function alpha(): boolean {",
        "    if (x) {",
        "        return false;",
        "    }",
        "    return true;",
        "}",
        "",
        "export function beta(): boolean {",
        "    return false;",
        "}",
    ];
    let response = one(spec(
        "lib.ts",
        &content,
        vec![find_in_op("return", "RETURN", false, "alpha")],
    ));
    let expected = format!(
        "edit: find matched 2 times in lib.ts (expected unique match; narrow 'find', pass all: true, or use from/to):\n{}\n{}",
        preview(3, "        return false;"),
        preview(5, "    return true;")
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn symbol_ambiguity_lists_qualified_candidates() {
    let content = [
        "struct Engine;",
        "struct Other;",
        "",
        "impl Engine {",
        "    fn reset(&mut self) {}",
        "}",
        "",
        "impl Other {",
        "    fn reset(&mut self) {}",
        "}",
    ];
    let response = one(spec("lib.rs", &content, vec![symbol("reset", &["x"])]));
    let expected = format!(
        "edit: symbol \"reset\" is ambiguous in lib.rs (2 matches — use a qualified name or from/to refs):\n  - Engine::reset (method) @ {}-{}\n  - Other::reset (method) @ {}-{}",
        reference(&content, 5),
        reference(&content, 5),
        reference(&content, 9),
        reference(&content, 9),
    );
    assert_eq!(response.error, Some(expected));

    let qualified = one(spec(
        "lib.rs",
        &content,
        vec![symbol("Engine::reset", &["    fn reset(&mut self) { }"])],
    ));
    assert!(qualified.ok);
    assert_eq!(
        qualified.files[0].edits,
        vec![summary("5", "5", 1, 1, 0, None)]
    );
}

#[test]
fn unknown_symbol_lists_available_symbols() {
    let content = [
        "struct Engine;",
        "struct Other;",
        "",
        "impl Engine {",
        "    fn reset(&mut self) {}",
        "}",
        "",
        "impl Other {",
        "    fn reset(&mut self) {}",
        "}",
    ];
    let response = one(spec("lib.rs", &content, vec![symbol("missing", &["x"])]));
    let expected = format!(
        "edit: symbol \"missing\" not found in lib.rs\nAvailable symbols:\n  - Engine @ {}-{}\n  - Other @ {}-{}\n  - Engine @ {}-{}\n  - Engine::reset @ {}-{}\n  - Other @ {}-{}\n  - Other::reset @ {}-{}",
        reference(&content, 1),
        reference(&content, 1),
        reference(&content, 2),
        reference(&content, 2),
        reference(&content, 4),
        reference(&content, 6),
        reference(&content, 5),
        reference(&content, 5),
        reference(&content, 8),
        reference(&content, 10),
        reference(&content, 9),
        reference(&content, 9),
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn find_not_found_includes_closest_hashed_preview() {
    let content = ["fn alpha() -> bool {", "    let ready = true;", "}"];
    let response = one(spec(
        "lib.rs",
        &content,
        vec![find_op("let ready = false;", "let ready = true;", false)],
    ));
    let expected = format!(
        "edit: find text not found in lib.rs: \"let ready = false;\"\nClosest lines:\n{}\n{}\n{}",
        preview(1, content[0]),
        preview(2, content[1]),
        preview(3, content[2]),
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn find_in_symbol_not_found_previews_only_inside_scope() {
    let content = [
        "fn alpha() -> bool {",
        "    let ready = true;",
        "}",
        "",
        "fn beta() -> bool {",
        "    let ready = false;",
        "}",
    ];
    let response = one(spec(
        "lib.rs",
        &content,
        vec![find_in_op("let ready = false;", "let ready = true;", false, "alpha")],
    ));
    let expected = format!(
        "edit: find text not found inside symbol \"alpha\" (lib.rs:1-3): \"let ready = false;\"\nClosest lines:\n{}\n{}\n{}",
        preview(1, content[0]),
        preview(2, content[1]),
        preview(3, content[2]),
    );
    assert_eq!(response.error, Some(expected));
}

#[test]
fn symbol_targeting_rejects_unsupported_file_types() {
    let unsupported = "edit: symbol targeting is not supported for notes.txt (unsupported file type)";
    let response = one(spec(
        "notes.txt",
        &["alpha", "beta"],
        vec![symbol("alpha", &["ALPHA"])],
    ));
    assert_eq!(response.error, Some(unsupported.to_string()));

    let scoped = one(spec(
        "notes.txt",
        &["alpha", "beta"],
        vec![find_in_op("alpha", "ALPHA", false, "alpha")],
    ));
    assert_eq!(scoped.error, Some(unsupported.to_string()));
}

#[test]
fn symbol_queries_reject_invalid_side_and_empty_names() {
    let bad_side = one(spec(
        "lib.rs",
        &["fn a() {}"],
        vec![symbol_insert("middle", "a", &["x"])],
    ));
    assert_eq!(
        bad_side.error,
        Some("edit.side must be \"before\" or \"after\"; got \"middle\"".to_string())
    );

    let empty_symbol = one(spec("lib.rs", &["fn a() {}"], vec![symbol("  ", &["x"])]));
    assert_eq!(
        empty_symbol.error,
        Some("edit.symbol must be a non-empty symbol name".to_string())
    );

    let empty_in = one(spec(
        "lib.rs",
        &["fn a() {}"],
        vec![find_in_op("a", "b", false, " ")],
    ));
    assert_eq!(
        empty_in.error,
        Some("edit.in must be a non-empty symbol name".to_string())
    );
}

#[test]
fn syntax_warning_reports_new_rust_parse_error() {
    let content = ["fn main() {", "    println!(\"hi\");", "}"];
    let response = one(spec(
        "lib.rs",
        &content,
        vec![range(reference(&content, 3), None, &[])],
    ));
    assert!(response.ok);
    assert_eq!(
        response.files[0].syntax_warning,
        Some(SyntaxWarning {
            before: 0,
            after: 1,
            lines: vec![1],
        })
    );
    let value = serde_json::to_value(&response).unwrap();
    assert_eq!(
        value["files"][0]["syntaxWarning"]["before"],
        serde_json::json!(0)
    );
    assert_eq!(
        value["files"][0]["syntaxWarning"]["after"],
        serde_json::json!(1)
    );
    assert_eq!(
        value["files"][0]["syntaxWarning"]["lines"],
        serde_json::json!([1])
    );
}

#[test]
fn syntax_warning_reports_new_typescript_parse_error() {
    let content = [
        "export function greet(name: string): string {",
        "    return `hi ${name}`;",
        "}",
    ];
    let response = one(spec(
        "lib.ts",
        &content,
        vec![range(reference(&content, 3), None, &[])],
    ));
    assert!(response.ok);
    assert_eq!(
        response.files[0].syntax_warning,
        Some(SyntaxWarning {
            before: 0,
            after: 1,
            lines: vec![2],
        })
    );
}

#[test]
fn syntax_warning_is_omitted_for_valid_edits() {
    let content = ["fn alpha() -> bool {", "    let ready = true;", "}"];
    let response = one(spec(
        "lib.rs",
        &content,
        vec![find_op("let ready = true;", "let ready = false;", false)],
    ));
    assert!(response.ok);
    assert_eq!(response.files[0].syntax_warning, None);
    let value = serde_json::to_value(&response).unwrap();
    assert!(value["files"][0].get("syntaxWarning").is_none());
}

#[test]
fn syntax_warning_is_omitted_when_parse_errors_do_not_increase() {
    let broken = ["fn main() {", "    println!(\"hi\");"];
    let response = one(spec(
        "lib.rs",
        &broken,
        vec![range(
            reference(&broken, 2),
            None,
            &["    println!(\"bye\");"],
        )],
    ));
    assert!(response.ok);
    assert_eq!(response.files[0].syntax_warning, None);

    let repaired = one(spec(
        "lib.rs",
        &broken,
        vec![insert("after", reference(&broken, 2), &["}"])],
    ));
    assert!(repaired.ok);
    assert_eq!(repaired.files[0].syntax_warning, None);
}

#[test]
fn request_json_accepts_symbol_modes_and_in_field() {
    let request: StageRequest = serde_json::from_value(serde_json::json!({
        "files": [{
            "path": "lib.rs",
            "text": "fn a() {}\n",
            "ops": [
                { "mode": "symbol", "symbol": "a", "lines": ["fn a() { }"] },
                { "mode": "symbol_insert", "side": "before", "symbol": "a", "lines": ["// note"] },
                { "mode": "find", "find": "a", "replace": "b", "in": "a" }
            ]
        }]
    }))
    .unwrap();
    assert!(matches!(
        &request.files[0].ops[0],
        EditOpSpec::Symbol { symbol, lines } if symbol == "a" && lines == &strings(&["fn a() { }"])
    ));
    assert!(matches!(
        &request.files[0].ops[1],
        EditOpSpec::SymbolInsert { side, symbol, lines }
            if side == "before" && symbol == "a" && lines == &strings(&["// note"])
    ));
    assert!(matches!(
        &request.files[0].ops[2],
        EditOpSpec::Find { in_symbol: Some(symbol), .. } if symbol == "a"
    ));
}
