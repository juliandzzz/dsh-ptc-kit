//! Diagnostic error-window slicing and multi-toolchain location extraction.
//!
//! Extracts one bounded diagnostics window anchored on the first error line,
//! plus `path:line[:col]` locations from 19 toolchain parsers using fast
//! hand-written scanners.

use std::borrow::Cow;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::lang::Language;

/// Upper bound on locations returned by one analysis.
const MAX_LOCATIONS: usize = 12;
/// Lines of context kept before the first error anchor.
const WINDOW_LEAD: usize = 2;
/// Lines of context kept after the first error anchor.
const WINDOW_SPAN: usize = 18;
/// Window used when no error anchor matches.
const WINDOW_FALLBACK: usize = 20;

/// `[^ :]` path class: arrow, panic, CMake, and Typst diagnostics.
const NO_SPACE_COLON: &[u8] = b" :";
/// `[^ ]` path class: Python, Go, Lean, and JavaScript stack frames.
const NO_SPACE: &[u8] = b" ";
/// `[^ ()]` path class: C/C++, C#, JVM, and TeX diagnostics.
const NO_SPACE_OR_PAREN: &[u8] = b" ()";
/// `[^ ():]` path class: compiler diagnostics shaped `path:line[:col]: error`.
const NO_SPACE_PAREN_COLON: &[u8] = b" ():";
/// `[^ ():<>"'`]` path class: unlabelled `path:line[:col]` diagnostics.
const BARE_PATH: &[u8] = b" ():<>\"'`";

#[derive(Debug, Clone, Deserialize)]
pub struct DiagRequest {
    pub text: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub tool: Option<String>,
    #[serde(default = "default_max_chars")]
    pub max_chars: usize,
    #[serde(default)]
    pub skip_diagnostics: bool,
}

fn default_max_chars() -> usize {
    2400
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckLocation {
    pub path: String,
    pub line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiagResponse {
    pub diagnostics: String,
    pub locations: Vec<CheckLocation>,
    #[serde(default)]
    pub truncated: bool,
}

pub fn analyze(req: &DiagRequest) -> DiagResponse {
    let tool = match req.tool.as_deref() {
        Some(name) => Tool::from_name(name).unwrap_or(Tool::Generic),
        None => Tool::infer(&req.command),
    };
    let (diagnostics, truncated) = if req.skip_diagnostics {
        (String::new(), false)
    } else {
        bounded_diagnostics(&req.text, tool, req.max_chars)
    };
    DiagResponse {
        diagnostics,
        locations: extract_locations(&req.text, tool),
        truncated,
    }
}

/// Bounded failure diagnostics, with structured filtering for noisy toolchains like Lean/Lake.
fn bounded_diagnostics(text: &str, tool: Tool, max_chars: usize) -> (String, bool) {
    if text.is_empty() {
        return (String::new(), false);
    }
    if tool == Tool::Lean {
        return lean_diagnostics(text, max_chars);
    }
    bounded_window(text, max_chars)
}

/// End-of-output window around the first error anchor, truncated to `max_chars`.
fn bounded_window(text: &str, max_chars: usize) -> (String, bool) {
    if text.is_empty() {
        return (String::new(), false);
    }
    let normalized = text.replace("\r\n", "\n");
    let mut lines: Vec<&str> = normalized.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let (start, end) = match lines.iter().position(|line| is_error_anchor(line)) {
        Some(index) => (
            index.saturating_sub(WINDOW_LEAD),
            (index + WINDOW_SPAN).min(lines.len()),
        ),
        None => (lines.len().saturating_sub(WINDOW_FALLBACK), lines.len()),
    };
    truncate_chars(&lines[start..end].join("\n"), max_chars)
}

fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    let mut chars = text.chars();
    let out: String = chars.by_ref().take(max_chars).collect();
    let truncated = chars.next().is_some();
    (out, truncated)
}

/// Whether `line` is the first error line (`DEFAULT_CHECK_ERROR_RE`).
fn is_error_anchor(line: &str) -> bool {
    line.contains("panicked at")
        || line.contains("Traceback (most recent")
        || contains_word_tail(line, "CMake Error")
        || contains_word_tail(line, "AssertionError")
        || has_failure_marker(line)
        || has_leading_marker(line)
        || has_error_colon(line)
}

/// `needle` followed by an ASCII word boundary.
fn contains_word_tail(hay: &str, needle: &str) -> bool {
    let bytes = hay.as_bytes();
    hay.match_indices(needle).any(|(at, hit)| {
        !bytes
            .get(at + hit.len())
            .is_some_and(|byte| is_word_byte(*byte))
    })
}

/// `\b(?:FAILED|FAIL)\b` unless preceded by a `0 ` tally.
fn has_failure_marker(line: &str) -> bool {
    let bytes = line.as_bytes();
    ["FAILED", "FAIL"].iter().any(|word| {
        line.match_indices(word).any(|(at, hit)| {
            let end = at + hit.len();
            boundary_at(bytes, at) && boundary_at(bytes, end) && !zero_tally_prefix(bytes, at)
        })
    })
}

/// `(?<!\b0\s)`.
fn zero_tally_prefix(bytes: &[u8], at: usize) -> bool {
    at >= 2
        && is_space_byte(bytes[at - 1])
        && bytes[at - 2] == b'0'
        && (at == 2 || !is_word_byte(bytes[at - 3]))
}

/// `^\s*(?:✖|not ok\b)`.
fn has_leading_marker(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with('✖')
        || (trimmed.starts_with("not ok") && boundary_at(trimmed.as_bytes(), "not ok".len()))
}

/// `(?:^|[\s:])(?:[A-Za-z]*Error|error)(?:\s*\[[^\]]+\]|\s+TS\d+)?\s*:`.
fn has_error_colon(line: &str) -> bool {
    let bytes = line.as_bytes();
    (0..=bytes.len())
        .filter(|start| *start == 0 || is_space_byte(bytes[start - 1]) || bytes[start - 1] == b':')
        .any(|start| {
            error_token_ends(line, start)
                .into_iter()
                .any(|end| has_colon_after(line, end))
        })
}

/// Candidate ends of `[A-Za-z]*Error|error` at `start`, longest first.
fn error_token_ends(line: &str, start: usize) -> Vec<usize> {
    let bytes = line.as_bytes();
    let mut letters = start;
    while letters < bytes.len() && bytes[letters].is_ascii_alphabetic() {
        letters += 1;
    }
    let word = "Error";
    let mut ends: Vec<usize> = line[start..letters]
        .match_indices(word)
        .map(|(at, hit)| start + at + hit.len())
        .collect();
    ends.reverse();
    if line[start..].starts_with("error") {
        ends.push(start + "error".len());
    }
    ends
}

fn has_colon_after(line: &str, end: usize) -> bool {
    let bytes = line.as_bytes();
    if colon_after_spaces(bytes, end) {
        return true;
    }
    let spaced = skip_ws0(bytes, end);
    if bytes.get(spaced) == Some(&b'[') {
        for (offset, _) in line[spaced..].match_indices(']') {
            let close = spaced + offset;
            if close > spaced + 1 && colon_after_spaces(bytes, close + 1) {
                return true;
            }
        }
    }
    if bytes.get(spaced) == Some(&b'(') {
        for (offset, _) in line[spaced..].match_indices(')') {
            let close = spaced + offset;
            if close > spaced + 1
                && !line[spaced + 1..close].bytes().any(is_space_byte)
                && colon_after_spaces(bytes, close + 1)
            {
                return true;
            }
        }
    }
    if let Some(ts) = skip_ws(bytes, end)
        && line[ts..].starts_with("TS")
        && let Some((_, digits_end)) = digits_at(bytes, ts + 2)
        && colon_after_spaces(bytes, digits_end)
    {
        return true;
    }
    false
}

fn colon_after_spaces(bytes: &[u8], start: usize) -> bool {
    bytes.get(skip_ws0(bytes, start)) == Some(&b':')
}

fn extract_locations(text: &str, tool: Tool) -> Vec<CheckLocation> {
    let stripped = strip_ansi(text);
    if tool == Tool::Tla {
        return tla_locations(&stripped);
    }
    let mut locations: Vec<CheckLocation> = Vec::new();
    for line in stripped.split('\n') {
        let Some(raw) = tool.parse(line) else {
            continue;
        };
        if push_location(&mut locations, raw, tool) {
            break;
        }
    }
    locations
}

/// Normalize, dedupe by `path`+`line`, and report whether the cap is reached.
fn push_location(locations: &mut Vec<CheckLocation>, raw: RawLoc, tool: Tool) -> bool {
    let Some(location) = normalize_location(raw, tool) else {
        return false;
    };
    if locations
        .iter()
        .any(|seen| seen.path == location.path && seen.line == location.line)
    {
        return false;
    }
    locations.push(location);
    locations.len() == MAX_LOCATIONS
}

/// Drop ANSI `ESC [ ... letter` control sequences before scanning.
fn strip_ansi(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'[') {
            let mut end = i + 2;
            while end < bytes.len() && matches!(bytes[end], b'0'..=b'9' | b';' | b'?') {
                end += 1;
            }
            if end < bytes.len() && bytes[end].is_ascii_alphabetic() {
                out.push_str(&text[copied..i]);
                i = end + 1;
                copied = i;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

/// A captured location before path and numeric normalization.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RawLoc {
    path: String,
    line_no: usize,
    col: Option<usize>,
}

/// Column capture shape of a parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColRule {
    Required,
    Optional,
    Omit,
}

/// Tail grammar shared by extension-anchored parsers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tail {
    /// `:line:` with an optional `:col:` (Python, Go).
    TrailingColon,
    /// `:line` with an optional `:col` (JVM).
    OptionalColumn,
    /// `:line:col` with a required column (Lean).
    RequiredColumn,
    /// `:line:` without a column (LaTeX).
    LineOnly,
}

/// Location parser selected by `DiagRequest::tool` or inferred from the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Cargo,
    Tsc,
    Python,
    Go,
    Node,
    Lean,
    Cc,
    Typst,
    Latex,
    Dotnet,
    Jvm,
    Cmake,
    Terraform,
    Ocaml,
    Coq,
    Isabelle,
    Tla,
    Smtlib2,
    Generic,
}

impl Tool {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "cargo" => Self::Cargo,
            "tsc" => Self::Tsc,
            "python" => Self::Python,
            "go" => Self::Go,
            "node" => Self::Node,
            "lean" => Self::Lean,
            "cc" => Self::Cc,
            "typst" => Self::Typst,
            "latex" => Self::Latex,
            "dotnet" => Self::Dotnet,
            "jvm" => Self::Jvm,
            "cmake" => Self::Cmake,
            "terraform" => Self::Terraform,
            "ocaml" => Self::Ocaml,
            "coq" => Self::Coq,
            "isabelle" => Self::Isabelle,
            "tla" => Self::Tla,
            "smtlib2" => Self::Smtlib2,
            "generic" => Self::Generic,
            _ => return None,
        })
    }

    /// `CHECK_CMD_TO_TOOL` from the reference helpers, first match wins.
    fn infer(command: &str) -> Self {
        if has_word(command, "cargo") || has_word(command, "rustc") {
            return Self::Cargo;
        }
        if has_word(command, "tsc") || has_word(command, "tsgo") {
            return Self::Tsc;
        }
        let python = [
            "pytest", "python", "python3", "mypy", "ruff", "ty", "pyright", "flake8",
        ];
        if python.iter().any(|word| has_word(command, word)) {
            return Self::Python;
        }
        if has_go_check(command) {
            return Self::Go;
        }
        if has_node_check(command) {
            return Self::Node;
        }
        if has_word(command, "lake") || has_word(command, "lean") {
            return Self::Lean;
        }
        // `\bword\b` after a `+` needs a following word byte, so `g++ -o x` infers
        // `generic` exactly like the reference helpers do.
        let compilers = [
            "gcc", "g++", "clang", "clang++", "cc", "c++", "nvcc", "swift", "swiftc", "zig", "ghc",
        ];
        if compilers.iter().any(|word| has_word(command, word)) {
            return Self::Cc;
        }
        if has_word(command, "typst") {
            return Self::Typst;
        }
        let latex = ["pdflatex", "xelatex", "lualatex", "latexmk", "tectonic"];
        if latex.iter().any(|word| has_word(command, word)) {
            return Self::Latex;
        }
        if has_word(command, "dotnet") {
            return Self::Dotnet;
        }
        let jvm = [
            "javac", "kotlinc", "scalac", "mvn", "gradle", "gradlew", "sbt",
        ];
        if jvm.iter().any(|word| has_word(command, word)) {
            return Self::Jvm;
        }
        if has_word(command, "cmake") || has_word(command, "ctest") {
            return Self::Cmake;
        }
        if has_word(command, "terraform") || has_word(command, "tofu") {
            return Self::Terraform;
        }
        if has_word(command, "dune") || has_word(command, "ocamlc") || has_word(command, "ocamlopt")
        {
            return Self::Ocaml;
        }
        if ["coqc", "coqtop", "coq_makefile", "rocq", "rocqc"]
            .iter()
            .any(|word| has_word(command, word))
        {
            return Self::Coq;
        }
        if has_word(command, "isabelle") {
            return Self::Isabelle;
        }
        if ["sany", "tlc", "tla2sany", "tla2tools", "tlc2"]
            .iter()
            .any(|word| has_word(command, word))
        {
            return Self::Tla;
        }
        if ["z3", "cvc5"].iter().any(|word| has_word(command, word)) {
            return Self::Smtlib2;
        }
        Self::Generic
    }

    fn parse(self, line: &str) -> Option<RawLoc> {
        match self {
            Self::Cargo => cargo_loc(line),
            Self::Tsc => tsc_loc(line),
            Self::Python => python_loc(line),
            Self::Go => go_loc(line),
            Self::Node => framed_loc(line),
            Self::Lean => lean_loc(line),
            Self::Cc => cc_loc(line),
            Self::Typst => typst_loc(line),
            Self::Latex => latex_loc(line),
            Self::Dotnet => dotnet_loc(line),
            Self::Jvm => jvm_loc(line),
            Self::Cmake => cmake_loc(line),
            Self::Terraform => terraform_loc(line),
            Self::Ocaml => quoted_file_line_loc(line),
            Self::Coq => coq_loc(line),
            Self::Isabelle => isabelle_loc(line),
            // SANY/TLC need the parsed-file map; see `tla_locations`.
            Self::Tla => None,
            Self::Smtlib2 => smtlib2_loc(line),
            Self::Generic => generic_loc(line),
        }
    }

    /// Relative extension each parser owns outside the outline language list.
    fn accepts_source_extension(self, path: &str) -> bool {
        let Some(extension) = extension(path) else {
            return false;
        };
        match self {
            Self::Coq => extension == "v",
            Self::Isabelle => extension == "thy",
            Self::Tla => extension == "tla",
            Self::Smtlib2 => extension == "smt2",
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Tool parsers
// ---------------------------------------------------------------------------

fn generic_loc(line: &str) -> Option<RawLoc> {
    find_arrow_loc(line, &["-->", "┌─", "──▶", "==>"], ColRule::Optional)
        .or_else(|| cmake_loc(line))
        .or_else(|| quoted_file_line_loc(line))
        .or_else(|| in_on_line_loc(line))
        .or_else(|| on_line_loc(line))
        .or_else(|| shell_line_loc(line))
        .or_else(|| paren_loc(line, &|rest| rest.starts_with(':')))
        .or_else(|| framed_loc(line))
        .or_else(|| bare_colon_loc(line))
}

/// `--> path:line:col` and `panicked at path:line:col`.
fn cargo_loc(line: &str) -> Option<RawLoc> {
    find_arrow_loc(line, &["-->"], ColRule::Required)
        .or_else(|| find_label_loc(line, &["panicked at "], ColRule::Required))
}

/// `path(line,col): error TS####` and `path:line:col - error TS####`.
fn tsc_loc(line: &str) -> Option<RawLoc> {
    let typed = |rest: &str| {
        rest.strip_prefix(": error TS")
            .is_some_and(|digits| digits.as_bytes().first().is_some_and(u8::is_ascii_digit))
    };
    paren_loc(line, &typed).or_else(|| tsc_suffix_loc(line))
}

fn tsc_suffix_loc(line: &str) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    let suffix = " - error TS";
    for (start, end) in runs(line, &|byte| !NO_SPACE.contains(&byte)) {
        let mut best = None;
        for colon in start + 1..end {
            if bytes[colon] != b':' {
                continue;
            }
            let Some((line_no, col, after)) = colon_line_col(bytes, colon) else {
                continue;
            };
            let Some(col) = col else {
                continue;
            };
            let Some(digits) = line.get(after..).and_then(|rest| rest.strip_prefix(suffix)) else {
                continue;
            };
            if !digits.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                continue;
            }
            best = Some(RawLoc {
                path: line[start..colon].to_string(),
                line_no,
                col: Some(col),
            });
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

/// `File "path", line N` plus `path.py[i]:line[:col]:`.
fn python_loc(line: &str) -> Option<RawLoc> {
    quoted_file_line_loc(line)
        .or_else(|| ext_loc(line, &[".pyi", ".py"], NO_SPACE, Tail::TrailingColon, ""))
}

/// `path.go:line[:col]:`.
fn go_loc(line: &str) -> Option<RawLoc> {
    ext_loc(line, &[".go"], NO_SPACE_OR_PAREN, Tail::TrailingColon, "")
}

/// `error[(code)]: path.lean:line:col:` (Lake) and `path.lean:line:col: error[(code)]` (direct `lean`).
fn lean_loc(line: &str) -> Option<RawLoc> {
    if let Some((LeanSeverity::Error, rest)) = strip_lean_severity_prefix(line.trim_start()) {
        let token_end = rest
            .bytes()
            .position(is_space_byte)
            .unwrap_or(rest.len());
        if let Some(raw) = ext_loc(
            &rest[..token_end],
            &[".lean"],
            NO_SPACE,
            Tail::RequiredColumn,
            ":",
        ) {
            return Some(raw);
        }
    }
    parse_direct_lean_header(line, false)
        .filter(|(_, severity)| *severity == LeanSeverity::Error)
        .map(|(raw, _)| raw)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeanSeverity {
    Error,
    Warning,
    Info,
    Trace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeanEntryKind {
    Error,
    ProcessExitError,
    BuildFailed,
    Warning,
    Info,
    Trace,
    Progress { failed: bool },
    FailureSummary,
    Other,
}

struct LeanEntry<'a> {
    kind: LeanEntryKind,
    lines: Vec<&'a str>,
    failed_header: Option<&'a str>,
}

/// Filter Lake/Lean build chatter (`trace: .>`, progress lines, warnings, `info:` hints)
/// while keeping complete multi-line error entries and goal states.
fn lean_diagnostics(text: &str, max_chars: usize) -> (String, bool) {
    let stripped = strip_ansi(text);
    let normalized = stripped.replace("\r\n", "\n");
    let mut lines: Vec<&str> = normalized.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let entries = parse_lean_entries(&lines);

    let errors: Vec<&LeanEntry<'_>> = entries
        .iter()
        .filter(|entry| entry.kind == LeanEntryKind::Error)
        .collect();
    if !errors.is_empty() {
        let mut out: Vec<&str> = Vec::new();
        let mut emitted_header: Option<&str> = None;
        for entry in errors {
            let has_path = entry.lines.first().is_some_and(|first| has_lean_error_path(first));
            if !has_path
                && let Some(header) = entry.failed_header
                && emitted_header != Some(header)
            {
                out.push(header);
                emitted_header = Some(header);
            }
            out.extend_from_slice(&entry.lines);
        }
        return truncate_chars(&out.join("\n"), max_chars);
    }

    let has_other_or_crash = entries.iter().any(|entry| {
        matches!(
            entry.kind,
            LeanEntryKind::Other | LeanEntryKind::ProcessExitError
        )
    });
    if has_other_or_crash {
        let mut kept: Vec<&str> = Vec::new();
        for entry in &entries {
            match entry.kind {
                LeanEntryKind::Trace
                | LeanEntryKind::Info
                | LeanEntryKind::Warning
                | LeanEntryKind::Progress { failed: false } => {}
                LeanEntryKind::Progress { failed: true }
                | LeanEntryKind::ProcessExitError
                | LeanEntryKind::FailureSummary
                | LeanEntryKind::BuildFailed
                | LeanEntryKind::Other
                | LeanEntryKind::Error => kept.extend_from_slice(&entry.lines),
            }
        }
        if !kept.is_empty() {
            return bounded_window(&kept.join("\n"), max_chars);
        }
    }

    let warnings: Vec<&LeanEntry<'_>> = entries
        .iter()
        .filter(|entry| entry.kind == LeanEntryKind::Warning)
        .collect();
    if !warnings.is_empty() {
        let mut out: Vec<&str> = Vec::new();
        for entry in warnings {
            out.extend_from_slice(&entry.lines);
        }
        for entry in &entries {
            if entry.kind == LeanEntryKind::BuildFailed {
                out.extend_from_slice(&entry.lines);
            }
        }
        return truncate_chars(&out.join("\n"), max_chars);
    }

    let kept: Vec<&str> = entries
        .iter()
        .filter(|entry| entry.kind != LeanEntryKind::Trace)
        .flat_map(|entry| entry.lines.iter().copied())
        .collect();
    if kept.is_empty() {
        bounded_window(&normalized, max_chars)
    } else {
        bounded_window(&kept.join("\n"), max_chars)
    }
}

fn parse_lean_entries<'a>(lines: &[&'a str]) -> Vec<LeanEntry<'a>> {
    let mut entries: Vec<LeanEntry<'a>> = Vec::new();
    let mut current_failed_header: Option<&'a str> = None;

    for &line in lines {
        if let Some(kind) = classify_lean_entry_start(line) {
            match kind {
                LeanEntryKind::Progress { failed: true } => current_failed_header = Some(line),
                LeanEntryKind::Progress { failed: false } | LeanEntryKind::FailureSummary => {
                    current_failed_header = None;
                }
                _ => {}
            }
            entries.push(LeanEntry {
                kind,
                lines: vec![line],
                failed_header: current_failed_header,
            });
            continue;
        }

        let attaches = entries.last().is_some_and(|entry| match entry.kind {
            LeanEntryKind::Error
            | LeanEntryKind::Warning
            | LeanEntryKind::Info
            | LeanEntryKind::Other => true,
            LeanEntryKind::FailureSummary => line.starts_with("- ") || line.trim().is_empty(),
            LeanEntryKind::Progress { .. }
            | LeanEntryKind::Trace
            | LeanEntryKind::ProcessExitError
            | LeanEntryKind::BuildFailed => false,
        });
        if attaches {
            if let Some(last) = entries.last_mut() {
                last.lines.push(line);
            }
        } else if !line.trim().is_empty() {
            entries.push(LeanEntry {
                kind: LeanEntryKind::Other,
                lines: vec![line],
                failed_header: current_failed_header,
            });
        }
    }

    for entry in &mut entries {
        while entry.lines.len() > 1 && entry.lines.last().is_some_and(|l| l.trim().is_empty()) {
            entry.lines.pop();
        }
    }
    entries
}

fn classify_lean_entry_start(line: &str) -> Option<LeanEntryKind> {
    if line.is_empty() || line.as_bytes()[0].is_ascii_whitespace() {
        return None;
    }
    if let Some((severity, rest)) = strip_lean_severity_prefix(line) {
        return Some(match severity {
            LeanSeverity::Error => {
                if rest == "build failed" {
                    LeanEntryKind::BuildFailed
                } else if is_lake_process_exit_error(rest) {
                    LeanEntryKind::ProcessExitError
                } else {
                    LeanEntryKind::Error
                }
            }
            LeanSeverity::Warning => LeanEntryKind::Warning,
            LeanSeverity::Info => LeanEntryKind::Info,
            LeanSeverity::Trace => LeanEntryKind::Trace,
        });
    }
    if let Some((_, severity)) = parse_direct_lean_header(line, true) {
        return Some(match severity {
            LeanSeverity::Error => LeanEntryKind::Error,
            LeanSeverity::Warning => LeanEntryKind::Warning,
            LeanSeverity::Info => LeanEntryKind::Info,
            LeanSeverity::Trace => LeanEntryKind::Trace,
        });
    }
    if let Some(failed) = is_lake_progress_line(line) {
        return Some(LeanEntryKind::Progress { failed });
    }
    if line.starts_with("Some required ")
        && (line.ends_with(" logged failures:") || line.ends_with(" logged warnings:"))
    {
        return Some(LeanEntryKind::FailureSummary);
    }
    None
}

fn is_lake_process_exit_error(rest: &str) -> bool {
    rest.starts_with("Lean exited with code ")
        || ((rest.starts_with("external command ") || rest.starts_with("command "))
            && rest.contains(" exited with code "))
}

/// Match column-0 Lake/Lean severity prefixes: `error:`, `error(code):`, `warning:`,
/// `warning(code):`, `info:`, and `trace:`.
fn strip_lean_severity_prefix(line: &str) -> Option<(LeanSeverity, &str)> {
    let (severity, rest, allow_code) = if let Some(rest) = line.strip_prefix("error") {
        (LeanSeverity::Error, rest, true)
    } else if let Some(rest) = line.strip_prefix("warning") {
        (LeanSeverity::Warning, rest, true)
    } else if let Some(rest) = line.strip_prefix("info") {
        (LeanSeverity::Info, rest, false)
    } else {
        (LeanSeverity::Trace, line.strip_prefix("trace")?, false)
    };
    let after_code = if allow_code && let Some(inner) = rest.strip_prefix('(') {
        let close = inner.find(')')?;
        if close == 0 || inner[..close].bytes().any(is_space_byte) {
            return None;
        }
        &inner[close + 1..]
    } else {
        rest
    };
    let tail = after_code.strip_prefix(':')?;
    if !tail.is_empty() && !tail.starts_with(' ') {
        return None;
    }
    Some((severity, tail.trim_start_matches(' ')))
}

/// Match direct `lean` output: `path.lean:line:col: (error|warning|info)[(code)][: ...]`,
/// plus minimal `path.lean:line:col: error` without a trailing colon.
fn parse_direct_lean_header(line: &str, start_only: bool) -> Option<(RawLoc, LeanSeverity)> {
    let bytes = line.as_bytes();
    for (start, end) in runs(line, &|byte| !NO_SPACE.contains(&byte)) {
        if start_only && start != 0 {
            break;
        }
        let mut best = None;
        for at in start + 1..end {
            let Some(rest) = line.get(at..) else {
                continue;
            };
            if !rest.starts_with(".lean") {
                continue;
            }
            let after_ext = at + ".lean".len();
            let Some((line_no, col, cursor)) =
                tail_after_extension(bytes, after_ext, Tail::RequiredColumn)
            else {
                continue;
            };
            let Some(after_colon) = line.get(cursor..).and_then(|s| s.strip_prefix(": ")) else {
                continue;
            };
            let severity = if let Some((sev, _)) = strip_lean_severity_prefix(after_colon) {
                sev
            } else if after_colon == "error" {
                LeanSeverity::Error
            } else if after_colon == "warning" {
                LeanSeverity::Warning
            } else if after_colon == "info" {
                LeanSeverity::Info
            } else {
                continue;
            };
            best = Some((
                RawLoc {
                    path: line[start..after_ext].to_string(),
                    line_no,
                    col,
                },
                severity,
            ));
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

fn has_lean_error_path(line: &str) -> bool {
    if lean_loc(line).is_some() {
        return true;
    }
    let Some((LeanSeverity::Error, rest)) = strip_lean_severity_prefix(line) else {
        return false;
    };
    let token_end = rest.bytes().position(is_space_byte).unwrap_or(rest.len());
    rest[..token_end].ends_with(".lean:")
}

/// Recognize Lake job status lines (`✔`/`⚠`/`✖`/`ℹ [n/m] ...` or `[n/m] Built ...`).
/// Returns `Some(true)` for a failing (`✖`) status line and `Some(false)` for non-failing ones.
fn is_lake_progress_line(line: &str) -> Option<bool> {
    let (failed, rest) = if let Some(rest) = line.strip_prefix("✖ ") {
        (true, rest)
    } else if let Some(rest) = line
        .strip_prefix("✔ ")
        .or_else(|| line.strip_prefix("⚠ "))
        .or_else(|| line.strip_prefix("ℹ "))
    {
        (false, rest)
    } else {
        return is_lake_job_verb(strip_lake_counter(line)?).then_some(false);
    };
    if strip_lake_counter(rest).is_some() || is_lake_job_verb(rest) {
        return Some(failed);
    }
    None
}

fn strip_lake_counter(text: &str) -> Option<&str> {
    let inner = text.strip_prefix('[')?;
    let (_, slash) = digits_at(inner.as_bytes(), 0)?;
    if inner.as_bytes().get(slash) != Some(&b'/') {
        return None;
    }
    let (_, close) = digits_at(inner.as_bytes(), slash + 1)?;
    let rest = inner.get(close..)?.strip_prefix(']')?;
    rest.strip_prefix(' ')
}

fn is_lake_job_verb(text: &str) -> bool {
    [
        "Built ",
        "Building ",
        "Replayed ",
        "Replaying ",
        "Running ",
        "Ran ",
        "Fetched ",
        "Fetching ",
        "Compiled ",
        "Compiling ",
        "Linked ",
        "Linking ",
        "Checked ",
        "Checking ",
        "Computed ",
        "Computing ",
        "Created ",
        "Creating ",
    ]
    .iter()
    .any(|verb| text.starts_with(verb))
}

/// `(┌─|-->) path:line[:col]`.
fn typst_loc(line: &str) -> Option<RawLoc> {
    find_arrow_loc(line, &["┌─", "-->"], ColRule::Optional)
}

/// `path.tex:line:`.
fn latex_loc(line: &str) -> Option<RawLoc> {
    ext_loc(
        line,
        &[".tex", ".sty", ".cls", ".ltx"],
        NO_SPACE_OR_PAREN,
        Tail::LineOnly,
        "",
    )
}
/// `File "path.v", line N, characters A-B:` emitted by `coqc` and Rocq.
fn coq_loc(line: &str) -> Option<RawLoc> {
    let marker = "File \"";
    let mut search = 0;
    while let Some(found) = line[search..].find(marker) {
        let start = search + found + marker.len();
        search = start;
        let Some(quote) = line[start..].find('"') else {
            continue;
        };
        let end = start + quote;
        if !line[start..end].ends_with(".v") {
            continue;
        }
        let Some(rest) = line
            .get(end + 1..)
            .and_then(|rest| rest.strip_prefix(", line "))
        else {
            continue;
        };
        let Some((line_no, used)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        let Some(rest) = rest
            .get(used..)
            .and_then(|rest| rest.strip_prefix(", characters "))
        else {
            continue;
        };
        let Some((column, used)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        let Some(rest) = rest.get(used..).and_then(|rest| rest.strip_prefix('-')) else {
            continue;
        };
        let Some((_, used)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        if rest.get(used..).is_none_or(|tail| !tail.starts_with(':')) {
            continue;
        }
        return Some(RawLoc {
            path: line[start..end].to_string(),
            line_no,
            col: Some(column + 1),
        });
    }
    None
}

/// `(line N of "path.thy")` emitted by Isabelle.
fn isabelle_loc(line: &str) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    let marker = "line ";
    let mut search = 0;
    while let Some(found) = line[search..].find(marker) {
        let at = search + found;
        search = at + marker.len();
        if at > 0 && is_word_byte(bytes[at - 1]) {
            continue;
        }
        let Some(rest) = line.get(at + marker.len()..) else {
            continue;
        };
        let Some((line_no, used)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        let Some(rest) = rest
            .get(used..)
            .and_then(|rest| rest.strip_prefix(" of \""))
        else {
            continue;
        };
        let Some(quote) = rest.find('"') else {
            continue;
        };
        if quote == 0 {
            continue;
        }
        return Some(RawLoc {
            path: rest[..quote].to_string(),
            line_no,
            col: None,
        });
    }
    None
}

/// Build locations for SANY/TLC output.
///
/// SANY and TLC print `line N, col C ... of module M` (SANY `Location.toString`)
/// or `Line N, column C ... in M` (TLC `CallStack`), never a path. Resolve `M`
/// only through an earlier `Parsing file P`/`Parsing module M in file P` record;
/// SANY enforces top-level module names equal file stems (`ParseUnit`).
fn tla_locations(text: &str) -> Vec<CheckLocation> {
    let mut files: Vec<(String, String)> = Vec::new();
    let mut locations: Vec<CheckLocation> = Vec::new();
    for line in text.split('\n') {
        if let Some((module, path)) = tla_parsed_file(line) {
            match files
                .iter_mut()
                .find(|(seen, _)| seen.as_str() == module.as_str())
            {
                Some(entry) => entry.1 = path,
                None => files.push((module, path)),
            }
            continue;
        }
        let Some((module, line_no, col)) = tla_line_loc(line) else {
            continue;
        };
        let Some((_, path)) = files
            .iter()
            .find(|(seen, _)| seen.as_str() == module.as_str())
        else {
            continue;
        };
        let raw = RawLoc {
            path: path.clone(),
            line_no,
            col: Some(col),
        };
        if push_location(&mut locations, raw, Tool::Tla) {
            break;
        }
    }
    locations
}

fn tla_parsed_file(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix("Parsing module ") {
        let end = scan_run(rest.as_bytes(), 0, &|byte| is_word_byte(byte));
        if end == 0 {
            return None;
        }
        let module = rest[..end].to_string();
        let path = rest.get(end..)?.strip_prefix(" in file ")?.trim();
        return Some((module, tla_path(path)?));
    }
    let rest = trimmed.strip_prefix("Parsing file ")?;
    let path = tla_path(rest)?;
    let name = path.rsplit(['/', '\\']).next()?;
    let (module, _) = name.rsplit_once('.')?;
    Some((module.to_string(), path))
}

fn tla_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if extension(trimmed).is_some_and(|extension| extension == "tla") {
        return Some(trimmed.to_string());
    }
    let at = trimmed.find(" (")?;
    let candidate = trimmed[..at].trim_end();
    if extension(candidate).is_some_and(|extension| extension == "tla") {
        Some(candidate.to_string())
    } else {
        None
    }
}

fn tla_line_loc(line: &str) -> Option<(String, usize, usize)> {
    tla_sany_loc(line).or_else(|| tla_tlc_loc(line))
}

fn tla_sany_loc(line: &str) -> Option<(String, usize, usize)> {
    tla_range(line, "line ", ", col ", " of module ")
}

fn tla_tlc_loc(line: &str) -> Option<(String, usize, usize)> {
    tla_range(line, "Line ", ", column ", " in ")
}

fn tla_range(
    line: &str,
    line_label: &str,
    col_label: &str,
    module_label: &str,
) -> Option<(String, usize, usize)> {
    let bytes = line.as_bytes();
    let mut search = 0;
    while let Some(found) = line[search..].find(line_label) {
        let at = search + found;
        search = at + line_label.len();
        if at > 0 && is_word_byte(bytes[at - 1]) {
            continue;
        }
        let Some(rest) = line.get(at + line_label.len()..) else {
            continue;
        };
        let Some((line_no, used)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        let Some(rest) = rest
            .get(used..)
            .and_then(|rest| rest.strip_prefix(col_label))
        else {
            continue;
        };
        let Some((col, used)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        let Some(rest) = rest
            .get(used..)
            .and_then(|rest| rest.strip_prefix(" to line "))
        else {
            continue;
        };
        let Some((_, used)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        let Some(rest) = rest
            .get(used..)
            .and_then(|rest| rest.strip_prefix(col_label))
        else {
            continue;
        };
        let Some((_, used)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        let Some(module) = rest
            .get(used..)
            .and_then(|rest| rest.strip_prefix(module_label))
        else {
            continue;
        };
        let end = scan_run(module.as_bytes(), 0, &|byte| is_word_byte(byte));
        if end == 0 {
            continue;
        }
        return Some((module[..end].to_string(), line_no, col));
    }
    None
}

/// `(error "Parse Error: path.smt2:line.col: ...")` emitted by cvc5.
fn smtlib2_loc(line: &str) -> Option<RawLoc> {
    let marker = "Parse Error: ";
    let at = line.find(marker)?;
    let rest = line.get(at + marker.len()..)?;
    let bytes = rest.as_bytes();
    let mut cursor = 0;
    while cursor < bytes.len() {
        if bytes[cursor] == b':'
            && let Some((line_no, after_line)) = digits_at(bytes, cursor + 1)
            && bytes.get(after_line) == Some(&b'.')
            && let Some((col, after_col)) = digits_at(bytes, after_line + 1)
            && bytes.get(after_col) == Some(&b':')
        {
            let path = rest[..cursor].trim();
            if !path.is_empty() {
                return Some(RawLoc {
                    path: path.to_string(),
                    line_no,
                    col: Some(col),
                });
            }
        }
        cursor += 1;
    }
    None
}

/// `path(line,col): error|warning XX####`.
fn dotnet_loc(line: &str) -> Option<RawLoc> {
    paren_loc(line, &|rest| {
        let Some(rest) = rest.strip_prefix(": ") else {
            return false;
        };
        let Some(rest) = rest
            .strip_prefix("error ")
            .or_else(|| rest.strip_prefix("warning "))
        else {
            return false;
        };
        let bytes = rest.as_bytes();
        let code = scan_run(bytes, 0, &|byte| byte.is_ascii_uppercase());
        code >= 2 && digits_at(bytes, code).is_some()
    })
}

/// `path.(java|kt|kts|scala|sc):line[:col]` after stripping `file://`.
fn jvm_loc(line: &str) -> Option<RawLoc> {
    let stripped = strip_file_scheme(line);
    ext_loc(
        stripped.as_ref(),
        &[".java", ".kt", ".kts", ".scala", ".sc"],
        NO_SPACE_OR_PAREN,
        Tail::OptionalColumn,
        "",
    )
}

/// `CMake (Error|Warning) at path:line`.
fn cmake_loc(line: &str) -> Option<RawLoc> {
    find_label_loc(
        line,
        &["CMake Error at ", "CMake Warning at "],
        ColRule::Omit,
    )
}

/// `on path.(tf|tfvars|hcl) line N`.
fn terraform_loc(line: &str) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    let mut search = 0;
    while let Some(found) = line[search..].find("on ") {
        let at = search + found;
        search = at + 2;
        if at > 0 && is_word_byte(bytes[at - 1]) {
            continue;
        }
        let start = at + 3;
        let end = scan_run(bytes, start, &|byte| !NO_SPACE.contains(&byte));
        if end == start {
            continue;
        }
        let path = &line[start..end];
        let known_extension = [".tfvars", ".tf", ".hcl"]
            .iter()
            .any(|extension| path.len() > extension.len() && path.ends_with(*extension));
        if !known_extension {
            continue;
        }
        let Some(after) = line.get(end..).and_then(|rest| rest.strip_prefix(" line ")) else {
            continue;
        };
        let Some((line_no, used)) = digits_at(after.as_bytes(), 0) else {
            continue;
        };
        if !boundary_at(after.as_bytes(), used) {
            continue;
        }
        return Some(RawLoc {
            path: path.to_string(),
            line_no,
            col: None,
        });
    }
    None
}

/// `File "path", line N` (Python tracebacks and OCaml).
fn quoted_file_line_loc(line: &str) -> Option<RawLoc> {
    let marker = "File \"";
    let mut search = 0;
    while let Some(found) = line[search..].find(marker) {
        let start = search + found + marker.len();
        search = start;
        let Some(quote) = line[start..].find('"') else {
            continue;
        };
        if quote == 0 {
            continue;
        }
        let end = start + quote;
        let Some(rest) = line
            .get(end..)
            .and_then(|rest| rest.strip_prefix("\", line "))
        else {
            continue;
        };
        let Some((line_no, _)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        return Some(RawLoc {
            path: line[start..end].to_string(),
            line_no,
            col: None,
        });
    }
    None
}

/// `\bin ([^ ]+) on line N\b`.
fn in_on_line_loc(line: &str) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    let mut search = 0;
    while let Some(found) = line[search..].find("in ") {
        let at = search + found;
        search = at + 2;
        if at > 0 && is_word_byte(bytes[at - 1]) {
            continue;
        }
        let start = at + 3;
        let end = scan_run(bytes, start, &|byte| !NO_SPACE.contains(&byte));
        let Some(rest) = line
            .get(end..)
            .filter(|_| end > start)
            .and_then(|rest| rest.strip_prefix(" on line "))
        else {
            continue;
        };
        let Some((line_no, used)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        if !boundary_at(rest.as_bytes(), used) {
            continue;
        }
        return Some(RawLoc {
            path: line[start..end].to_string(),
            line_no,
            col: None,
        });
    }
    None
}

/// `\bon ([^ ]+) line N\b`.
fn on_line_loc(line: &str) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    let mut search = 0;
    while let Some(found) = line[search..].find("on ") {
        let at = search + found;
        search = at + 2;
        if at > 0 && is_word_byte(bytes[at - 1]) {
            continue;
        }
        let start = at + 3;
        let end = scan_run(bytes, start, &|byte| !NO_SPACE.contains(&byte));
        let Some(rest) = line
            .get(end..)
            .filter(|_| end > start)
            .and_then(|rest| rest.strip_prefix(" line "))
        else {
            continue;
        };
        let Some((line_no, used)) = digits_at(rest.as_bytes(), 0) else {
            continue;
        };
        if !boundary_at(rest.as_bytes(), used) {
            continue;
        }
        return Some(RawLoc {
            path: line[start..end].to_string(),
            line_no,
            col: None,
        });
    }
    None
}

/// `([^ :]+): line N:` (shell and interpreter errors).
fn shell_line_loc(line: &str) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    let marker = ": line ";
    let mut search = 0;
    while let Some(found) = line[search..].find(marker) {
        let colon = search + found;
        search = colon + 1;
        let Some((line_no, after)) = digits_at(bytes, colon + marker.len()) else {
            continue;
        };
        if bytes.get(after) != Some(&b':') {
            continue;
        }
        let Some(path) = path_before(line, colon, &|byte| !NO_SPACE_COLON.contains(&byte)) else {
            continue;
        };
        return Some(RawLoc {
            path: path.to_string(),
            line_no,
            col: None,
        });
    }
    None
}

/// `([^ ()]+)(line,col):` with an arbitrary tail predicate.
fn paren_loc(line: &str, tail_ok: &dyn Fn(&str) -> bool) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    let mut search = 0;
    while let Some(found) = line[search..].find('(') {
        let open = search + found;
        search = open + 1;
        let Some((line_no, after_number)) = digits_at(bytes, open + 1) else {
            continue;
        };
        if bytes.get(after_number) != Some(&b',') {
            continue;
        }
        let Some((col, after_col)) = digits_at(bytes, after_number + 1) else {
            continue;
        };
        if bytes.get(after_col) != Some(&b')') {
            continue;
        }
        let Some(rest) = line.get(after_col + 1..) else {
            continue;
        };
        if !tail_ok(rest) {
            continue;
        }
        let Some(path) = path_before(line, open, &|byte| !NO_SPACE_OR_PAREN.contains(&byte)) else {
            continue;
        };
        return Some(RawLoc {
            path: path.to_string(),
            line_no,
            col: Some(col),
        });
    }
    None
}

/// `[^ ():]+:line[:col]: error` (`src/main.c:9:3: error`).
fn cc_loc(line: &str) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    for (start, end) in runs(line, &|byte| !NO_SPACE_PAREN_COLON.contains(&byte)) {
        if bytes.get(end) != Some(&b':') {
            continue;
        }
        let Some((line_no, col, after)) = colon_line_col(bytes, end) else {
            continue;
        };
        let rest = &line[after..];
        if rest.starts_with(": error") || rest.starts_with(": fatal error") {
            return Some(RawLoc {
                path: line[start..end].to_string(),
                line_no,
                col,
            });
        }
    }
    None
}

/// `([^ ()]+):line:col` / `([^ ()]+):line`, framed by `file://`, `at`, or `❯`.
fn framed_loc(line: &str) -> Option<RawLoc> {
    let stripped = strip_file_scheme(line);
    if stripped.as_ref() == line
        && !line.contains(" at ")
        && !line.starts_with("at ")
        && !line.contains('❯')
    {
        return None;
    }
    frame_path_col_loc(stripped.as_ref()).or_else(|| frame_path_line_loc(stripped.as_ref()))
}

fn frame_path_col_loc(line: &str) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    for (start, end) in runs(line, &|byte| !NO_SPACE_OR_PAREN.contains(&byte)) {
        let mut best = None;
        for colon in start + 1..end {
            if bytes[colon] != b':' {
                continue;
            }
            let Some((line_no, after)) = digits_at(bytes, colon + 1) else {
                continue;
            };
            if bytes.get(after) != Some(&b':') {
                continue;
            }
            let Some((col, _)) = digits_at(bytes, after + 1) else {
                continue;
            };
            best = Some(RawLoc {
                path: line[start..colon].to_string(),
                line_no,
                col: Some(col),
            });
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

fn frame_path_line_loc(line: &str) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    for (start, end) in runs(line, &|byte| !NO_SPACE_OR_PAREN.contains(&byte)) {
        let mut best = None;
        for colon in start + 1..end {
            if bytes[colon] != b':' {
                continue;
            }
            let Some((line_no, _)) = digits_at(bytes, colon + 1) else {
                continue;
            };
            best = Some(RawLoc {
                path: line[start..colon].to_string(),
                line_no,
                col: None,
            });
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

/// Unlabelled `path:line[:col]`, accepted only for known source files.
fn bare_colon_loc(line: &str) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    let mut starts: Vec<(usize, usize)> = vec![(0, 0)];
    for at in 0..bytes.len() {
        if is_space_byte(bytes[at]) {
            starts.push((at, at + 1));
        } else if bytes[at] == b'e' && bytes.get(at + 1) == Some(&b':') {
            starts.push((at, skip_ws0(bytes, at + 2)));
        }
    }
    starts.sort_unstable_by_key(|(prefix, _)| *prefix);
    starts
        .into_iter()
        .find_map(|(_, start)| bare_colon_at(line, start))
}

fn bare_colon_at(line: &str, start: usize) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    let path_end = scan_run(bytes, start, &|byte| !BARE_PATH.contains(&byte));
    if path_end == start || bytes.get(path_end) != Some(&b':') {
        return None;
    }
    let path = &line[start..path_end];
    if !is_known_source_file(path) {
        return None;
    }
    let (line_no, col, after) = colon_line_col(bytes, path_end)?;
    let tail_ok = bytes
        .get(after)
        .is_none_or(|byte| *byte == b':' || is_space_byte(*byte));
    tail_ok.then_some(RawLoc {
        path: path.to_string(),
        line_no,
        col,
    })
}

/// `-->`-style marker followed by `path:line[:col]`.
fn find_arrow_loc(line: &str, tokens: &[&str], rule: ColRule) -> Option<RawLoc> {
    token_hits(line, tokens).into_iter().find_map(|(at, len)| {
        let start = skip_ascii_spaces(line.as_bytes(), at + len)?;
        path_line_col_at(line, start, rule)
    })
}

/// Literal label (including its own spacing) followed by `path:line[:col]`.
fn find_label_loc(line: &str, labels: &[&str], rule: ColRule) -> Option<RawLoc> {
    token_hits(line, labels)
        .into_iter()
        .find_map(|(at, len)| path_line_col_at(line, at + len, rule))
}

fn path_line_col_at(line: &str, start: usize, rule: ColRule) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    let path_end = scan_run(bytes, start, &|byte| !NO_SPACE_COLON.contains(&byte));
    if path_end == start || bytes.get(path_end) != Some(&b':') {
        return None;
    }
    let (line_no, col, _) = colon_line_col(bytes, path_end)?;
    let col = if rule == ColRule::Omit { None } else { col };
    if rule == ColRule::Required && col.is_none() {
        return None;
    }
    Some(RawLoc {
        path: line[start..path_end].to_string(),
        line_no,
        col,
    })
}

/// Greedy `EXT:line[:col]` capture inside the leftmost delimited run.
///
/// The rightmost split wins, and at one split the extensions are tried in
/// declaration order (`.kt` before `.kts`), mirroring regex alternation.
fn ext_loc(
    line: &str,
    extensions: &[&str],
    delimiters: &[u8],
    tail: Tail,
    suffix: &str,
) -> Option<RawLoc> {
    let bytes = line.as_bytes();
    for (start, end) in runs(line, &|byte| !delimiters.contains(&byte)) {
        let mut best = None;
        for at in start + 1..end {
            let Some(rest) = line.get(at..) else {
                continue;
            };
            for extension in extensions {
                if !rest.starts_with(*extension) {
                    continue;
                }
                let after_extension = at + extension.len();
                let Some((line_no, col, cursor)) =
                    tail_after_extension(bytes, after_extension, tail)
                else {
                    continue;
                };
                if !suffix.is_empty() && !line[cursor..].starts_with(suffix) {
                    continue;
                }
                best = Some(RawLoc {
                    path: line[start..after_extension].to_string(),
                    line_no,
                    col,
                });
                break;
            }
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

/// Tail grammar that follows the `EXT:` of an extension anchor.
fn tail_after_extension(
    bytes: &[u8],
    after_extension: usize,
    tail: Tail,
) -> Option<(usize, Option<usize>, usize)> {
    if bytes.get(after_extension) != Some(&b':') {
        return None;
    }
    let (line_no, after_number) = digits_at(bytes, after_extension + 1)?;
    let mut cursor = after_number;
    let mut col = None;
    match tail {
        Tail::TrailingColon => {
            if bytes.get(cursor) != Some(&b':') {
                return None;
            }
            cursor += 1;
            if let Some((value, after_col)) = digits_at(bytes, cursor)
                && bytes.get(after_col) == Some(&b':')
            {
                col = Some(value);
                cursor = after_col;
            }
        }
        Tail::OptionalColumn => {
            if bytes.get(cursor) == Some(&b':')
                && let Some((value, _)) = digits_at(bytes, cursor + 1)
            {
                col = Some(value);
            }
        }
        Tail::RequiredColumn => {
            if bytes.get(cursor) != Some(&b':') {
                return None;
            }
            let (value, after_col) = digits_at(bytes, cursor + 1)?;
            col = Some(value);
            cursor = after_col;
        }
        Tail::LineOnly => {
            if bytes.get(cursor) != Some(&b':') {
                return None;
            }
            cursor += 1;
        }
    }
    Some((line_no, col, cursor))
}

// ---------------------------------------------------------------------------
// Path acceptance
// ---------------------------------------------------------------------------

/// Source extensions understood by the outline engine, plus dotnet `.fs`/`.vb`.
fn is_known_source_file(path: &str) -> bool {
    if Language::from_path(Path::new(path)).is_some() {
        return true;
    }
    extension(path).is_some_and(|extension| extension == "fs" || extension == "vb")
}

fn extension(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    let (_, extension) = name.rsplit_once('.')?;
    Some(extension.to_ascii_lowercase())
}

fn is_check_source_path(path: &str) -> bool {
    is_known_source_file(path) || path.contains('/')
}

fn normalize_location(raw: RawLoc, tool: Tool) -> Option<CheckLocation> {
    let path = raw.path;
    if path.is_empty() {
        return None;
    }
    if path.starts_with("node:") || path.contains("<anonymous>") || path.contains("node_modules/") {
        return None;
    }
    if path.contains("://")
        || !(is_check_source_path(&path) || tool.accepts_source_extension(&path))
    {
        return None;
    }
    if raw.line_no < 1 {
        return None;
    }
    Some(CheckLocation {
        path,
        line: raw.line_no,
        col: raw.col.filter(|col| *col >= 1),
    })
}

// ---------------------------------------------------------------------------
// Scanning primitives
// ---------------------------------------------------------------------------

/// ASCII decimal digits at `start`, saturating to `None` on overflow.
fn digits_at(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let mut i = start;
    let mut value: usize = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        value = value
            .checked_mul(10)?
            .checked_add(usize::from(bytes[i] - b'0'))?;
        i += 1;
    }
    (i > start).then_some((value, i))
}

/// `:` + line digits, then an optional `:` + column digits.
fn colon_line_col(bytes: &[u8], colon: usize) -> Option<(usize, Option<usize>, usize)> {
    let (line_no, after_number) = digits_at(bytes, colon + 1)?;
    let mut end = after_number;
    let mut col = None;
    if bytes.get(end) == Some(&b':')
        && let Some((value, after_col)) = digits_at(bytes, end + 1)
    {
        col = Some(value);
        end = after_col;
    }
    Some((line_no, col, end))
}

/// End of the run of `allowed` bytes starting at `start`.
fn scan_run(bytes: &[u8], start: usize, allowed: &dyn Fn(u8) -> bool) -> usize {
    let mut i = start;
    while i < bytes.len() && allowed(bytes[i]) {
        i += 1;
    }
    i
}

/// Maximal `allowed` byte runs in `line`.
fn runs(line: &str, allowed: &dyn Fn(u8) -> bool) -> Vec<(usize, usize)> {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if !allowed(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        i = scan_run(bytes, i, allowed);
        spans.push((start, i));
    }
    spans
}

/// Longest `allowed` run that ends at `end`.
fn path_before<'a>(line: &'a str, end: usize, allowed: &dyn Fn(u8) -> bool) -> Option<&'a str> {
    let bytes = line.as_bytes();
    let mut start = end;
    while start > 0 && allowed(bytes[start - 1]) {
        start -= 1;
    }
    (start < end).then(|| &line[start..end])
}

/// `(offset, len)` of every token hit, leftmost first.
fn token_hits(line: &str, tokens: &[&str]) -> Vec<(usize, usize)> {
    let mut hits: Vec<(usize, usize)> = tokens
        .iter()
        .flat_map(|token| {
            line.match_indices(*token)
                .map(move |(at, hit)| (at, hit.len()))
        })
        .collect();
    hits.sort_unstable_by_key(|(at, _)| *at);
    hits
}

fn strip_file_scheme(line: &str) -> Cow<'_, str> {
    if line.contains("file://") {
        Cow::Owned(line.replace("file://", ""))
    } else {
        Cow::Borrowed(line)
    }
}

fn is_space_byte(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | 0x0b | 0x0c)
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// ASCII `\b` at byte position `at`.
fn boundary_at(bytes: &[u8], at: usize) -> bool {
    let before = at > 0 && is_word_byte(bytes[at - 1]);
    let after = bytes.get(at).is_some_and(|byte| is_word_byte(*byte));
    before != after
}

fn skip_ws0(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < bytes.len() && is_space_byte(bytes[i]) {
        i += 1;
    }
    i
}

fn skip_ws(bytes: &[u8], start: usize) -> Option<usize> {
    let end = skip_ws0(bytes, start);
    (end > start).then_some(end)
}

fn skip_ascii_spaces(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    (i > start).then_some(i)
}

fn has_word(hay: &str, word: &str) -> bool {
    let bytes = hay.as_bytes();
    hay.match_indices(word)
        .any(|(at, hit)| boundary_at(bytes, at) && boundary_at(bytes, at + hit.len()))
}

fn has_go_check(command: &str) -> bool {
    word_followed_by_verb(
        command,
        "go",
        &["test", "build", "vet", "run", "check"],
        false,
    )
}

fn has_node_check(command: &str) -> bool {
    if ["node", "vitest", "jest", "tsx", "mocha", "ava"]
        .iter()
        .any(|word| has_word(command, word))
    {
        return true;
    }
    if word_followed_by_verb(command, "bun", &["test"], false) {
        return true;
    }
    ["pnpm", "npm", "yarn"]
        .iter()
        .any(|runner| word_followed_by_verb(command, runner, &["test", "vitest", "jest"], true))
}

/// `\bword\s+(?:run\s+)?verb\b` for one of `verbs`.
fn word_followed_by_verb(command: &str, word: &str, verbs: &[&str], run_prefix: bool) -> bool {
    let bytes = command.as_bytes();
    for (at, hit) in command.match_indices(word) {
        if !boundary_at(bytes, at) {
            continue;
        }
        let Some(start) = skip_ws(bytes, at + hit.len()) else {
            continue;
        };
        if verb_at(command, start, verbs) {
            return true;
        }
        if run_prefix
            && command[start..].starts_with("run")
            && let Some(next) = skip_ws(bytes, start + "run".len())
            && verb_at(command, next, verbs)
        {
            return true;
        }
    }
    false
}

fn verb_at(command: &str, start: usize, verbs: &[&str]) -> bool {
    let bytes = command.as_bytes();
    verbs
        .iter()
        .any(|verb| command[start..].starts_with(verb) && boundary_at(bytes, start + verb.len()))
}
