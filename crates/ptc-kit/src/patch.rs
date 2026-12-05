//! Multi-file atomic line#hash verification, drift hints, and in-memory edit staging.

use serde::{Deserialize, Serialize};

use std::cell::OnceCell;
use std::path::Path;

use crate::fs_ops::{read_utf8_text_checked, DiskReadError};
use crate::hash::{line_hash, split_lines};
use crate::lang::Language;
use crate::model::{FileOutline, OutlineItem, OutlineOptions};

#[derive(Debug, Clone, Deserialize)]
pub struct StageRequest {
    pub files: Vec<FileStageSpec>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FileStageSpec {
    pub path: String,
    #[serde(default)]
    pub disk_path: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    pub ops: Vec<EditOpSpec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum EditOpSpec {
    Range {
        from: String,
        #[serde(default)]
        to: Option<String>,
        lines: Vec<String>,
    },
    Insert {
        side: String,
        #[serde(rename = "ref")]
        anchor: String,
        lines: Vec<String>,
    },
    Find {
        find: String,
        replace: String,
        #[serde(default)]
        all: bool,
        #[serde(rename = "in", default)]
        in_symbol: Option<String>,
    },
    Ast {
        ast: String,
        rewrite: String,
        #[serde(default)]
        all: bool,
        #[serde(rename = "in", default)]
        in_symbol: Option<String>,
        #[serde(default)]
        selector: Option<String>,
        #[serde(default)]
        strictness: Option<String>,
    },
    Symbol {
        symbol: String,
        lines: Vec<String>,
    },
    #[serde(rename = "symbol_insert")]
    SymbolInsert {
        side: String,
        symbol: String,
        lines: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditSummary {
    #[serde(rename = "oldRange")]
    pub old_range: String,
    #[serde(rename = "newRange")]
    pub new_range: String,
    pub removed: usize,
    pub added: usize,
    pub delta: isize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<bool>,
}

/// Syntax delta measured on the staged result of a file: tree-sitter
/// `ERROR` / `MISSING` node counts before and after the applied edits.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyntaxWarning {
    /// `ERROR` / `MISSING` node count in the file before the edits.
    pub before: usize,
    /// `ERROR` / `MISSING` node count in the reconstructed file after the edits.
    pub after: usize,
    /// 1-based lines carrying an `ERROR` / `MISSING` node in the after tree.
    pub lines: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileStageSummary {
    pub path: String,
    pub applied: usize,
    pub skipped: usize,
    #[serde(rename = "totalLines", skip_serializing_if = "Option::is_none")]
    pub total_lines: Option<usize>,
    #[serde(rename = "netDelta")]
    pub net_delta: isize,
    #[serde(rename = "syntaxWarning", skip_serializing_if = "Option::is_none")]
    pub syntax_warning: Option<SyntaxWarning>,
    #[serde(rename = "afterContent", skip_serializing_if = "Option::is_none")]
    pub after_content: Option<String>,
    pub edits: Vec<EditSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StageResponse {
    pub ok: bool,
    pub skipped: bool,
    pub files: Vec<FileStageSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

const MAX_HASH_HINTS: usize = 5;
const MAX_FIND_MATCH_PREVIEW: usize = 8;
const MAX_PREVIEW_LINES: usize = 14;
const MAX_PREVIEW_CHARS: usize = 120;
const MAX_FIND_SNIPPET_CHARS: usize = 120;
/// Candidate symbols listed when a `symbol` query misses.
const MAX_AVAILABLE_SYMBOLS: usize = 8;
/// Implicated lines reported by a `syntaxWarning`.
const MAX_SYNTAX_WARNING_LINES: usize = 5;
/// Minimum similarity score before a missed `find` points at a closest line.
const CLOSEST_SCORE_THRESHOLD: i32 = 35;
/// Minimum share of probe tokens a candidate line must contain.
const CLOSEST_TOKEN_RATIO: f64 = 0.4;
/// Leading context lines in a closest-match preview.
const CLOSEST_CONTEXT_BEFORE: usize = 2;
/// Trailing context lines in a closest-match preview.
const CLOSEST_CONTEXT_AFTER: usize = 4;
/// Upper bound on closest-match preview lines.
const MAX_CLOSEST_PREVIEW_LINES: usize = 10;
/// Shortest trimmed probe line that outranks shorter candidates.
const PROBE_MIN_CHARS: usize = 6;
/// Shortest ASCII token considered for line and symbol similarity.
const MIN_TOKEN_CHARS: usize = 3;

/// Stage every file in the request and return verified post-edit contents.
///
/// All files are verified atomically before any content is returned, and every
/// failure is collected so callers see the complete set of problems at once.
pub fn stage_patch(req: &StageRequest) -> StageResponse {
    let mut files = Vec::with_capacity(req.files.len());
    let mut failures = Vec::new();
    for spec in &req.files {
        if crate::cancel::cancelled() {
            return StageResponse {
                ok: false,
                skipped: false,
                files: Vec::new(),
                error: Some("patch staging aborted".to_string()),
            };
        }
        match stage_file(spec) {
            Ok(file) => files.push(file),
            Err(error) => failures.push(error),
        }
    }
    if !failures.is_empty() {
        let count = failures.len();
        let error = if count == 1 {
            failures.remove(0)
        } else {
            let detail = failures
                .iter()
                .enumerate()
                .map(|(index, failure)| format!("=== Failure {} ===\n{failure}", index + 1))
                .collect::<Vec<_>>()
                .join("\n\n");
            format!("patch staging failed on {count} files (zero files modified):\n\n{detail}")
        };
        return StageResponse {
            ok: false,
            skipped: false,
            files: Vec::new(),
            error: Some(error),
        };
    }
    let skipped = files.iter().all(|file| file.after_content.is_none());
    StageResponse {
        ok: true,
        skipped,
        files,
        error: None,
    }
}

fn stage_file(spec: &FileStageSpec) -> Result<FileStageSummary, String> {
    if spec.ops.is_empty() {
        return Ok(FileStageSummary {
            path: spec.path.clone(),
            applied: 0,
            skipped: 0,
            total_lines: None,
            net_delta: 0,
            syntax_warning: None,
            after_content: None,
            edits: Vec::new(),
        });
    }
    let (original, eol, trailing_newline): (Vec<String>, &str, bool) = match &spec.text {
        Some(text) => {
            let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let trailing = text.ends_with('\n');
            (
                split_lines(text).into_iter().map(str::to_string).collect(),
                eol,
                trailing,
            )
        }
        None => {
            let disk_path = spec.disk_path.as_deref().unwrap_or(&spec.path);
            let (_resolved, text) = read_utf8_text_checked(Path::new(disk_path), &spec.path, None)
                .map_err(|err| match err {
                    DiskReadError::PermissionDenied(m)
                    | DiskReadError::NotFound(m)
                    | DiskReadError::Other(m) => m,
                    DiskReadError::TooLarge => unreachable!(),
                })?;
            let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let trailing = text.ends_with('\n');
            (
                split_lines(&text).into_iter().map(str::to_string).collect(),
                eol,
                trailing,
            )
        }
    };
    let total_lines = original.len();
    let op_count = spec.ops.len();
    let parsed = spec
        .ops
        .iter()
        .enumerate()
        .map(|(index, op)| {
            let label = if op_count == 1 {
                "edit".to_string()
            } else {
                format!("edits[{index}]")
            };
            parse_op(op, &label)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let resolved = resolve_all_on_lines(&parsed, &original, total_lines, &spec.path)?;
    let skipped = resolved.summaries.len() - resolved.active.len();
    if resolved.active.is_empty() {
        return Ok(FileStageSummary {
            path: spec.path.clone(),
            applied: 0,
            skipped,
            total_lines: Some(total_lines),
            net_delta: 0,
            syntax_warning: None,
            after_content: None,
            edits: resolved.summaries,
        });
    }
    let syntax_warning = compute_syntax_warning(&spec.path, &original, &resolved.active);
    let after_lines = apply_ops_to_lines(&original, &resolved.active);
    let after_content = if after_lines.is_empty() {
        String::new()
    } else if trailing_newline {
        format!("{}{eol}", after_lines.join(eol))
    } else {
        after_lines.join(eol)
    };
    Ok(FileStageSummary {
        path: spec.path.clone(),
        applied: resolved.active.len(),
        skipped,
        total_lines: Some((total_lines as isize + resolved.net_delta) as usize),
        net_delta: resolved.net_delta,
        syntax_warning,
        after_content: Some(after_content),
        edits: resolved.summaries,
    })
}

/// Measure the tree-sitter syntax delta of the applied edits.
///
/// Staging never fails here: unsupported file types, unavailable grammars, or a
/// non-increasing error count simply produce `None`.
fn compute_syntax_warning(
    path: &str,
    original: &[String],
    active: &[ResolvedOp],
) -> Option<SyntaxWarning> {
    if active.is_empty() {
        return None;
    }
    let language = Language::from_path(Path::new(path))?;
    let grammar = crate::runtime::get_language(language.grammar_id()?).ok()?;
    let before_text = original.join("\n");
    let after_text = apply_ops_to_lines(original, active).join("\n");
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&grammar).ok()?;
    let before_tree = crate::cancel::parse(&mut parser, &before_text)?;
    let after_tree = crate::cancel::parse(&mut parser, &after_text)?;
    let before = count_error_nodes(before_tree.root_node());
    let after = count_error_nodes(after_tree.root_node());
    if after <= before {
        return None;
    }
    let mut lines = Vec::new();
    collect_error_lines(after_tree.root_node(), &mut lines);
    lines.sort_unstable();
    lines.dedup();
    lines.truncate(MAX_SYNTAX_WARNING_LINES);
    Some(SyntaxWarning {
        before,
        after,
        lines,
    })
}

/// Replay sorted, non-overlapping resolved ops onto the original lines.
fn apply_ops_to_lines(original: &[String], active: &[ResolvedOp]) -> Vec<String> {
    let mut lines = Vec::with_capacity(original.len());
    let mut cursor = 0;
    for op in active {
        lines.extend_from_slice(&original[cursor..op.pos]);
        lines.extend_from_slice(&op.new_lines);
        cursor = op.end;
    }
    lines.extend_from_slice(&original[cursor..]);
    lines
}

/// Count `ERROR` / `MISSING` nodes without descending into clean subtrees.
fn count_error_nodes(node: tree_sitter::Node<'_>) -> usize {
    if !node.has_error() {
        return 0;
    }
    let mut total = usize::from(node.is_error() || node.is_missing());
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        total += count_error_nodes(child);
    }
    total
}

/// Collect the 1-based start lines of every `ERROR` / `MISSING` node.
fn collect_error_lines(node: tree_sitter::Node<'_>, lines: &mut Vec<usize>) {
    if !node.has_error() {
        return;
    }
    if node.is_error() || node.is_missing() {
        lines.push(node.start_position().row + 1);
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_error_lines(child, lines);
    }
}

#[derive(Clone)]
struct ParsedRef {
    line: usize,
    hash: String,
    raw: String,
}

enum ParsedOp {
    Range {
        from: ParsedRef,
        to: ParsedRef,
        start: usize,
        end: usize,
        lines: Vec<String>,
    },
    Insert {
        side: String,
        anchor: ParsedRef,
        lines: Vec<String>,
    },
    Find {
        find: String,
        replace: String,
        all: bool,
        in_symbol: Option<String>,
    },
    Ast {
        ast: String,
        rewrite: String,
        all: bool,
        in_symbol: Option<String>,
        selector: Option<String>,
        strictness: Option<String>,
    },
    Symbol {
        symbol: String,
        lines: Vec<String>,
    },
    SymbolInsert {
        side: String,
        symbol: String,
        lines: Vec<String>,
    },
}

fn parse_op(spec: &EditOpSpec, label: &str) -> Result<ParsedOp, String> {
    match spec {
        EditOpSpec::Range { from, to, lines } => {
            let from = parse_ref(from, &format!("{label}.from"))?;
            let to = match to {
                Some(raw) => {
                    let parsed = parse_ref(raw, &format!("{label}.to"))?;
                    if parsed.line < from.line {
                        return Err(format!(
                            "{label}: 'to' line ({}) must be >= 'from' line ({})",
                            parsed.line, from.line
                        ));
                    }
                    if parsed.line == from.line && parsed.hash != from.hash {
                        return Err(format!(
                            "{label}: 'from' ({}) and 'to' ({}) refer to line {} with different hashes",
                            from.raw, parsed.raw, from.line
                        ));
                    }
                    parsed
                }
                None => from.clone(),
            };
            let start = from.line;
            let end = to.line;
            Ok(ParsedOp::Range {
                from,
                to,
                start,
                end,
                lines: normalize_lines(lines),
            })
        }
        EditOpSpec::Insert {
            side,
            anchor,
            lines,
        } => {
            let side = side.clone();
            let anchor = parse_ref(anchor, &format!("{label}.{side}"))?;
            Ok(ParsedOp::Insert {
                side,
                anchor,
                lines: normalize_lines(lines),
            })
        }
        EditOpSpec::Find {
            find,
            replace,
            all,
            in_symbol,
        } => {
            if find.is_empty() {
                return Err(format!("{label}.find must be a non-empty string"));
            }
            let in_symbol = match in_symbol {
                Some(symbol) => Some(parse_symbol_query(symbol, &format!("{label}.in"))?),
                None => None,
            };
            Ok(ParsedOp::Find {
                find: find.replace("\r\n", "\n"),
                replace: replace.replace("\r\n", "\n"),
                all: *all,
                in_symbol,
            })
        }
        EditOpSpec::Ast {
            ast,
            rewrite,
            all,
            in_symbol,
            selector,
            strictness,
        } => {
            if ast.trim().is_empty() {
                return Err(format!("{label}.ast must be a non-empty string"));
            }
            let in_symbol = match in_symbol {
                Some(symbol) => Some(parse_symbol_query(symbol, &format!("{label}.in"))?),
                None => None,
            };
            if let Some(strict) = strictness.as_deref() {
                crate::ast_grep::parse_strictness(Some(strict))
                    .map_err(|msg| format!("{label}.strictness: {msg}"))?;
            }
            Ok(ParsedOp::Ast {
                ast: ast.replace("\r\n", "\n"),
                rewrite: rewrite.replace("\r\n", "\n"),
                all: *all,
                in_symbol,
                selector: selector.clone(),
                strictness: strictness.clone(),
            })
        }
        EditOpSpec::Symbol { symbol, lines } => Ok(ParsedOp::Symbol {
            symbol: parse_symbol_query(symbol, &format!("{label}.symbol"))?,
            lines: normalize_lines(lines),
        }),
        EditOpSpec::SymbolInsert {
            side,
            symbol,
            lines,
        } => {
            if side != "before" && side != "after" {
                return Err(format!(
                    "{label}.side must be \"before\" or \"after\"; got {}",
                    json_string(side)
                ));
            }
            Ok(ParsedOp::SymbolInsert {
                side: side.clone(),
                symbol: parse_symbol_query(symbol, &format!("{label}.symbol"))?,
                lines: normalize_lines(lines),
            })
        }
    }
}

/// Trim and validate a symbol query shared by `symbol`, `symbol_insert`, and `find.in`.
fn parse_symbol_query(value: &str, label: &str) -> Result<String, String> {
    let symbol = value.trim();
    if symbol.is_empty() {
        return Err(format!("{label} must be a non-empty symbol name"));
    }
    Ok(symbol.to_string())
}

fn normalize_lines(lines: &[String]) -> Vec<String> {
    let mut normalized = Vec::with_capacity(lines.len());
    for line in lines {
        let line = line.replace("\r\n", "\n");
        if line.contains('\n') {
            normalized.extend(line.split('\n').map(str::to_string));
        } else {
            normalized.push(line);
        }
    }
    normalized
}

struct ResolvedOp {
    pos: usize,
    end: usize,
    old_lines: Vec<String>,
    new_lines: Vec<String>,
    old_range: String,
}

struct ResolvedFile {
    active: Vec<ResolvedOp>,
    summaries: Vec<EditSummary>,
    net_delta: isize,
}

struct ResolveContext<'a> {
    original: &'a [String],
    total_lines: usize,
    file_path: &'a str,
    full_text: &'a str,
    line_starts: &'a [usize],
    /// Parsed at most once, and only when a symbol-targeted op needs it.
    symbols: OnceCell<Result<FileOutline, String>>,
}

impl ResolveContext<'_> {
    fn file_outline(&self) -> Result<&FileOutline, String> {
        let result = self.symbols.get_or_init(|| {
            let Some(language) = Language::from_path(Path::new(self.file_path)) else {
                return Err(format!(
                    "symbol targeting is not supported for {} (unsupported file type)",
                    self.file_path
                ));
            };
            let options = OutlineOptions {
                include_fields: true,
                ..OutlineOptions::default()
            };
            crate::outline_source(self.file_path, language, self.full_text, &options)
        });
        result.as_ref().map_err(Clone::clone)
    }
}

fn resolve_all_on_lines(
    parsed: &[ParsedOp],
    original: &[String],
    total_lines: usize,
    file_path: &str,
) -> Result<ResolvedFile, String> {
    if total_lines == 0 {
        return Err(format!(
            "File {file_path} is empty (0 lines); use tools.write to populate it"
        ));
    }
    let needs_text_index = parsed.iter().any(|op| {
        matches!(
            op,
            ParsedOp::Find { .. }
                | ParsedOp::Ast { .. }
                | ParsedOp::Symbol { .. }
                | ParsedOp::SymbolInsert { .. }
        )
    });
    let (full_text, line_starts) = if needs_text_index {
        let full = original.join("\n");
        let mut starts = Vec::with_capacity(original.len());
        let mut offset = 0;
        for line in original {
            starts.push(offset);
            offset += line.len() + 1;
        }
        (full, starts)
    } else {
        (String::new(), Vec::new())
    };
    let context = ResolveContext {
        original,
        total_lines,
        file_path,
        full_text: &full_text,
        line_starts: &line_starts,
        symbols: OnceCell::new(),
    };
    let mut resolved: Vec<ResolvedOp> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for (index, op) in parsed.iter().enumerate() {
        let label = if parsed.len() == 1 {
            "edit".to_string()
        } else {
            format!("edits[{index}]")
        };
        match resolve_one(op, &context, &label) {
            Ok(ops) => resolved.extend(ops),
            Err(error) => errors.push(error),
        }
    }
    if !errors.is_empty() {
        if errors.len() == 1 {
            return Err(errors.remove(0));
        }
        let detail = errors
            .iter()
            .enumerate()
            .map(|(index, error)| format!("[{}] {error}", index + 1))
            .collect::<Vec<_>>()
            .join("\n\n");
        return Err(format!(
            "{} edit validation errors in {file_path}:\n\n{detail}",
            errors.len()
        ));
    }
    resolved.sort_by_key(|op| (op.pos, op.end));
    let mut overlap_errors: Vec<String> = Vec::new();
    for pair in resolved.windows(2) {
        let prev = &pair[0];
        let curr = &pair[1];
        if prev.end > curr.pos {
            overlap_errors.push(format!(
                "Overlapping edits in {file_path}: ({}) overlaps ({})",
                prev.old_range, curr.old_range
            ));
        } else if prev.pos == prev.end && curr.pos == curr.end && prev.pos == curr.pos {
            overlap_errors.push(format!(
                "Conflicting inserts at the same position in {file_path}: ({}) and ({}); combine them into one edit",
                prev.old_range, curr.old_range
            ));
        }
    }
    if !overlap_errors.is_empty() {
        if overlap_errors.len() == 1 {
            return Err(overlap_errors.remove(0));
        }
        let detail = overlap_errors
            .iter()
            .enumerate()
            .map(|(index, error)| format!("[{}] {error}", index + 1))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!(
            "{} overlapping edit errors in {file_path}:\n{detail}",
            overlap_errors.len()
        ));
    }
    let mut active = Vec::new();
    let mut summaries = Vec::with_capacity(resolved.len());
    let mut cumulative_delta: isize = 0;
    for op in resolved {
        let skipped = op.old_lines == op.new_lines;
        let removed = op.old_lines.len();
        let added = op.new_lines.len();
        let delta = if skipped {
            0
        } else {
            added as isize - removed as isize
        };
        let new_start = op.pos as isize + 1 + cumulative_delta;
        let new_range = if skipped {
            op.old_range.clone()
        } else if added == 0 {
            format!("deleted@{new_start}")
        } else if added == 1 {
            new_start.to_string()
        } else {
            format!("{}-{}", new_start, new_start + added as isize - 1)
        };
        summaries.push(EditSummary {
            old_range: op.old_range.clone(),
            new_range,
            removed: if skipped { 0 } else { removed },
            added: if skipped { 0 } else { added },
            delta,
            skipped: if skipped { Some(true) } else { None },
        });
        if !skipped {
            cumulative_delta += delta;
            active.push(op);
        }
    }
    Ok(ResolvedFile {
        active,
        summaries,
        net_delta: cumulative_delta,
    })
}

fn resolve_one(
    spec: &ParsedOp,
    context: &ResolveContext<'_>,
    label: &str,
) -> Result<Vec<ResolvedOp>, String> {
    match spec {
        ParsedOp::Range {
            from,
            to,
            start,
            end,
            lines,
        } => {
            let (start, end) = (*start, *end);
            if end > context.total_lines {
                let range_label = if start == end {
                    format!("line {start}")
                } else {
                    format!("range {start}-{end}")
                };
                return Err(format!(
                    "{label}: {range_label} unavailable in {} ({} lines)",
                    context.file_path, context.total_lines
                ));
            }
            let old_lines = &context.original[start - 1..end];
            let from_hash = line_hash(&old_lines[0]);
            let to_hash = line_hash(&old_lines[old_lines.len() - 1]);
            let from_ok = from_hash == from.hash;
            let to_ok = if start == end {
                from_ok
            } else {
                to_hash == to.hash
            };
            if !from_ok || !to_ok {
                return Err(build_range_mismatch(
                    context,
                    label,
                    RangeMismatch {
                        from,
                        to,
                        start,
                        end,
                        from_ok,
                        to_ok,
                        from_hash: &from_hash,
                        to_hash: &to_hash,
                    },
                ));
            }
            Ok(vec![ResolvedOp {
                pos: start - 1,
                end,
                old_lines: old_lines.to_vec(),
                new_lines: normalize_lines(lines),
                old_range: if start == end {
                    start.to_string()
                } else {
                    format!("{start}-{end}")
                },
            }])
        }
        ParsedOp::Insert {
            side,
            anchor,
            lines,
        } => {
            let line = anchor.line;
            if line > context.total_lines {
                return Err(format!(
                    "{label}: line {line} unavailable in {} ({} lines)",
                    context.file_path, context.total_lines
                ));
            }
            let target = &context.original[line - 1];
            let actual_hash = line_hash(target);
            if actual_hash != anchor.hash {
                return Err(build_insert_mismatch(
                    context,
                    label,
                    side,
                    anchor,
                    &actual_hash,
                ));
            }
            let pos = if side.as_str() == "before" {
                line - 1
            } else {
                line
            };
            Ok(vec![ResolvedOp {
                pos,
                end: pos,
                old_lines: Vec::new(),
                new_lines: normalize_lines(lines),
                old_range: format!("{side}:{line}"),
            }])
        }
        ParsedOp::Find {
            find,
            replace,
            all,
            in_symbol,
        } => {
            let scope = match in_symbol {
                Some(symbol) => Some(resolve_find_scope(context, symbol, label)?),
                None => None,
            };
            resolve_find(context, find, replace, *all, scope.as_ref(), label)
        }
        ParsedOp::Ast {
            ast,
            rewrite,
            all,
            in_symbol,
            selector,
            strictness,
        } => {
            let scope = match in_symbol {
                Some(symbol) => Some(resolve_find_scope(context, symbol, label)?),
                None => None,
            };
            resolve_ast(
                context,
                ast,
                rewrite,
                *all,
                scope.as_ref(),
                selector.as_deref(),
                strictness.as_deref(),
                label,
            )
        }
        ParsedOp::Symbol { symbol, lines } => {
            let outline = context
                .file_outline()
                .map_err(|error| format!("{label}: {error}"))?;
            let item = resolve_symbol_item(outline, symbol, label, context.file_path)?;
            check_symbol_span(context, item, symbol, label)?;
            let start = item.start;
            let end = item.end;
            let old_lines = &context.original[start - 1..end];
            Ok(vec![ResolvedOp {
                pos: start - 1,
                end,
                old_lines: old_lines.to_vec(),
                new_lines: normalize_lines(lines),
                old_range: if start == end {
                    start.to_string()
                } else {
                    format!("{start}-{end}")
                },
            }])
        }
        ParsedOp::SymbolInsert {
            side,
            symbol,
            lines,
        } => {
            let outline = context
                .file_outline()
                .map_err(|error| format!("{label}: {error}"))?;
            let item = resolve_symbol_item(outline, symbol, label, context.file_path)?;
            check_symbol_span(context, item, symbol, label)?;
            let before = side == "before";
            let anchor_line = if before { item.start } else { item.end };
            let pos = if before { item.start - 1 } else { item.end };
            Ok(vec![ResolvedOp {
                pos,
                end: pos,
                old_lines: Vec::new(),
                new_lines: normalize_lines(lines),
                old_range: format!("{side}:{symbol}@{anchor_line}"),
            }])
        }
    }
}

/// One `find ... in "<symbol>"` window: the 1-based outline span plus its byte bounds.
struct FindScope {
    symbol: String,
    start_line: usize,
    end_line: usize,
    byte_start: usize,
    byte_end: usize,
}

fn resolve_find_scope(
    context: &ResolveContext<'_>,
    symbol: &str,
    label: &str,
) -> Result<FindScope, String> {
    let outline = context
        .file_outline()
        .map_err(|error| format!("{label}: {error}"))?;
    let item = resolve_symbol_item(outline, symbol, label, context.file_path)?;
    check_symbol_span(context, item, symbol, label)?;
    Ok(FindScope {
        symbol: symbol.to_string(),
        start_line: item.start,
        end_line: item.end,
        byte_start: context.line_starts[item.start - 1],
        byte_end: context.line_starts[item.end - 1] + context.original[item.end - 1].len(),
    })
}

fn check_symbol_span(
    context: &ResolveContext<'_>,
    item: &OutlineItem,
    symbol: &str,
    label: &str,
) -> Result<(), String> {
    if item.start == 0 || item.end < item.start || item.end > context.total_lines {
        return Err(format!(
            "{label}: symbol \"{symbol}\" resolved to invalid range {}-{} in {}",
            item.start, item.end, context.file_path
        ));
    }
    Ok(())
}

/// Resolve a symbol query by exact qualified name first, then by exact short name.
fn resolve_symbol_item<'a>(
    outline: &'a FileOutline,
    query: &str,
    label: &str,
    path: &str,
) -> Result<&'a OutlineItem, String> {
    let mut matches: Vec<&OutlineItem> = outline
        .items
        .iter()
        .filter(|item| item.qualified_name == query)
        .collect();
    if matches.is_empty() {
        matches = outline
            .items
            .iter()
            .filter(|item| item.name == query)
            .collect();
    }
    match matches.len() {
        1 => Ok(matches[0]),
        0 => Err(symbol_not_found_message(outline, query, label, path)),
        count => {
            let list = matches
                .iter()
                .map(|item| {
                    format!(
                        "  - {} ({}) @ {}-{}",
                        item.qualified_name,
                        item.kind.as_str(),
                        item.start_ref,
                        item.end_ref
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Err(format!(
                "{label}: symbol \"{query}\" is ambiguous in {path} ({count} matches — use a qualified name or from/to refs):\n{list}"
            ))
        }
    }
}

fn symbol_not_found_message(outline: &FileOutline, query: &str, label: &str, path: &str) -> String {
    let candidates = closest_symbol_candidates(outline, query);
    let body = if candidates.is_empty() {
        "  (none)".to_string()
    } else {
        candidates
            .iter()
            .map(|item| {
                format!(
                    "  - {} @ {}-{}",
                    item.qualified_name, item.start_ref, item.end_ref
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!("{label}: symbol \"{query}\" not found in {path}\nAvailable symbols:\n{body}")
}

/// Rank known symbols against a missed query, keeping the outline order for ties.
fn closest_symbol_candidates<'a>(outline: &'a FileOutline, query: &str) -> Vec<&'a OutlineItem> {
    let mut scored: Vec<(i32, usize, &OutlineItem)> = outline
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| (symbol_similarity(item, query), index, item))
        .collect();
    scored.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.cmp(&right.1)));
    scored
        .into_iter()
        .take(MAX_AVAILABLE_SYMBOLS)
        .map(|(_, _, item)| item)
        .collect()
}

fn symbol_similarity(item: &OutlineItem, query: &str) -> i32 {
    let query = query.to_ascii_lowercase();
    let name = item.name.to_ascii_lowercase();
    let qualified = item.qualified_name.to_ascii_lowercase();
    if name == query || qualified == query {
        return 100;
    }
    if !name.is_empty() && (name.starts_with(&query) || query.starts_with(&name)) {
        return 80;
    }
    if qualified.contains(&query) || (!name.is_empty() && query.contains(&name)) {
        return 60;
    }
    let name_tokens = ascii_tokens(&name);
    let shared = ascii_tokens(&query)
        .iter()
        .filter(|token| name_tokens.iter().any(|candidate| candidate == *token))
        .count();
    if shared == 0 {
        0
    } else {
        40 + 10 * shared as i32
    }
}

struct ByteGroup {
    start_line: usize,
    end_line: usize,
    hits: Vec<(usize, usize, String)>,
}

fn resolve_find(
    context: &ResolveContext<'_>,
    find: &str,
    replace: &str,
    all: bool,
    scope: Option<&FindScope>,
    label: &str,
) -> Result<Vec<ResolvedOp>, String> {
    let full_text = context.full_text;
    let line_starts = context.line_starts;
    let original = context.original;
    let search_start = scope.map_or(0, |scope| scope.byte_start);
    let search_end = scope.map_or(full_text.len(), |scope| scope.byte_end);
    let mut matches: Vec<(usize, usize)> = Vec::new();
    let mut search_from = search_start;
    while search_from <= search_end {
        let Some(relative) = full_text[search_from..search_end].find(find) else {
            break;
        };
        let start = search_from + relative;
        matches.push((start, start + find.len()));
        search_from = start + find.len();
    }
    if matches.is_empty() {
        let snippet = if find.chars().count() > MAX_FIND_SNIPPET_CHARS {
            format!("{}...", truncate_chars(find, MAX_FIND_SNIPPET_CHARS))
        } else {
            find.to_string()
        };
        let mut message = match scope {
            Some(scope) => format!(
                "{label}: find text not found inside symbol \"{}\" ({}:{}-{}): {}",
                scope.symbol,
                context.file_path,
                scope.start_line,
                scope.end_line,
                json_string(&snippet)
            ),
            None => format!(
                "{label}: find text not found in {}: {}",
                context.file_path,
                json_string(&snippet)
            ),
        };
        let window = match scope {
            Some(scope) => (scope.start_line - 1, scope.end_line),
            None => (0, original.len()),
        };
        if let Some(preview) = closest_line_preview(original, window.0, window.1, find) {
            message.push_str("\nClosest lines:\n");
            message.push_str(&preview);
        }
        return Err(message);
    }
    if !all && matches.len() > 1 {
        let mut previews = Vec::new();
        let mut seen_lines = std::collections::HashSet::new();
        for (start, _) in &matches {
            let line_index = find_line_index(line_starts, *start);
            if !seen_lines.insert(line_index) {
                continue;
            }
            previews.push(format_preview_line(line_index + 1, &original[line_index]));
            if previews.len() >= MAX_FIND_MATCH_PREVIEW {
                break;
            }
        }
        let extra = if seen_lines.len() < matches.len() {
            format!("\n... ({} total matches)", matches.len())
        } else {
            String::new()
        };
        return Err(format!(
            "{label}: find matched {} times in {} (expected unique match; narrow 'find', pass all: true, or use from/to):\n{}{extra}",
            matches.len(),
            context.file_path,
            previews.join("\n")
        ));
    }
    let replacements: Vec<(usize, usize, String)> = matches
        .into_iter()
        .map(|(start, end)| (start, end, replace.to_string()))
        .collect();
    Ok(byte_replacements_to_ops(context, &replacements))
}

#[allow(clippy::too_many_arguments)]
fn resolve_ast(
    context: &ResolveContext<'_>,
    ast: &str,
    rewrite: &str,
    all: bool,
    scope: Option<&FindScope>,
    selector: Option<&str>,
    strictness: Option<&str>,
    label: &str,
) -> Result<Vec<ResolvedOp>, String> {
    let scope_bytes = scope.map(|s| (s.byte_start, s.byte_end));
    let hits = crate::ast_grep::collect_file_rewrites(
        context.file_path,
        context.full_text,
        ast,
        rewrite,
        selector,
        strictness,
        scope_bytes,
    )
    .map_err(|msg| format!("{label}: {msg}"))?;
    if hits.is_empty() {
        let snippet = if ast.chars().count() > MAX_FIND_SNIPPET_CHARS {
            format!("{}...", truncate_chars(ast, MAX_FIND_SNIPPET_CHARS))
        } else {
            ast.to_string()
        };
        let message = match scope {
            Some(scope) => format!(
                "{label}: AST pattern not found inside symbol \"{}\" ({}:{}-{}): {}",
                scope.symbol,
                context.file_path,
                scope.start_line,
                scope.end_line,
                json_string(&snippet)
            ),
            None => format!(
                "{label}: AST pattern not found in {}: {}",
                context.file_path,
                json_string(&snippet)
            ),
        };
        return Err(message);
    }
    if !all && hits.len() > 1 {
        let mut previews = Vec::new();
        let mut seen_lines = std::collections::HashSet::new();
        for (start, _, _) in &hits {
            let line_index = find_line_index(context.line_starts, *start);
            if !seen_lines.insert(line_index) {
                continue;
            }
            previews.push(format_preview_line(
                line_index + 1,
                &context.original[line_index],
            ));
            if previews.len() >= MAX_FIND_MATCH_PREVIEW {
                break;
            }
        }
        let extra = if seen_lines.len() < hits.len() {
            format!("\n... ({} total matches)", hits.len())
        } else {
            String::new()
        };
        return Err(format!(
            "{label}: AST pattern matched {} times in {} (expected unique match; narrow 'ast', pass all: true, or scope with 'in'):\n{}{extra}",
            hits.len(),
            context.file_path,
            previews.join("\n")
        ));
    }
    Ok(byte_replacements_to_ops(context, &hits))
}

fn byte_replacements_to_ops(
    context: &ResolveContext<'_>,
    hits: &[(usize, usize, String)],
) -> Vec<ResolvedOp> {
    let full_text = context.full_text;
    let line_starts = context.line_starts;
    let original = context.original;
    let total = original.len();
    let mut groups: Vec<ByteGroup> = Vec::new();
    for (start, end, replacement) in hits {
        let start_line = find_line_index(line_starts, *start);
        let mut end_line = if *end > *start {
            find_line_index(line_starts, *end - 1)
        } else {
            start_line
        };
        if *end > *start && full_text.as_bytes()[*end - 1] == b'\n' && end_line + 1 < total {
            end_line += 1;
        }
        match groups.last_mut() {
            Some(last) if start_line <= last.end_line => {
                last.end_line = last.end_line.max(end_line);
                last.hits.push((*start, *end, replacement.clone()));
            }
            _ => groups.push(ByteGroup {
                start_line,
                end_line,
                hits: vec![(*start, *end, replacement.clone())],
            }),
        }
    }
    let mut ops = Vec::with_capacity(groups.len());
    for group in groups {
        let mut pos = group.start_line;
        let mut end = group.end_line + 1;
        let mut old_lines = original[pos..end].to_vec();
        let slice_start = line_starts[group.start_line];
        let slice_end = line_starts[group.end_line] + original[group.end_line].len();
        let mut updated = String::new();
        let mut cursor = slice_start;
        for (hit_start, hit_end, replacement) in &group.hits {
            updated.push_str(&full_text[cursor..*hit_start]);
            updated.push_str(replacement);
            cursor = *hit_end;
        }
        updated.push_str(&full_text[cursor..slice_end]);
        let mut new_lines = updated.split('\n').map(str::to_string).collect::<Vec<_>>();
        if old_lines != new_lines {
            let mut trim_start = 0;
            while trim_start < old_lines.len()
                && trim_start < new_lines.len()
                && old_lines[trim_start] == new_lines[trim_start]
            {
                trim_start += 1;
            }
            let mut old_end = old_lines.len();
            let mut new_end = new_lines.len();
            while old_end > trim_start
                && new_end > trim_start
                && old_lines[old_end - 1] == new_lines[new_end - 1]
            {
                old_end -= 1;
                new_end -= 1;
            }
            pos += trim_start;
            end = pos + (old_end - trim_start);
            old_lines = old_lines[trim_start..old_end].to_vec();
            new_lines = new_lines[trim_start..new_end].to_vec();
        }
        let old_range = if pos == end {
            if pos == 0 {
                "before:1".to_string()
            } else {
                format!("after:{pos}")
            }
        } else if pos + 1 == end {
            (pos + 1).to_string()
        } else {
            format!("{}-{end}", pos + 1)
        };
        ops.push(ResolvedOp {
            pos,
            end,
            old_lines,
            new_lines,
            old_range,
        });
    }
    ops
}

/// Best-effort hashed preview of the line closest to a missed `find`.
fn closest_line_preview(
    original: &[String],
    window_start: usize,
    window_end: usize,
    find: &str,
) -> Option<String> {
    let probe = probe_line(find)?;
    let probe_tokens = ascii_tokens(probe);
    let window_end = window_end.min(original.len());
    if window_start >= window_end {
        return None;
    }
    let (_, best) = (window_start..window_end)
        .map(|index| {
            (
                line_similarity(&original[index], probe, &probe_tokens),
                index,
            )
        })
        .filter(|(score, _)| *score >= CLOSEST_SCORE_THRESHOLD)
        .max_by(|left, right| left.0.cmp(&right.0).then(right.1.cmp(&left.1)))?;
    let first = best
        .saturating_sub(CLOSEST_CONTEXT_BEFORE)
        .max(window_start);
    let last = (best + CLOSEST_CONTEXT_AFTER)
        .min(window_end - 1)
        .min(first + MAX_CLOSEST_PREVIEW_LINES - 1);
    Some(format_numbered_preview(first + 1, &original[first..=last]))
}

/// First meaningful line of a `find` string, preferring lines of 6+ characters.
fn probe_line(find: &str) -> Option<&str> {
    let mut fallback = None;
    for line in find.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() >= PROBE_MIN_CHARS {
            return Some(trimmed);
        }
        if fallback.is_none() {
            fallback = Some(trimmed);
        }
    }
    fallback
}

/// Score a candidate line against a probe line: exact, substring, then token overlap.
fn line_similarity(line: &str, probe: &str, probe_tokens: &[String]) -> i32 {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return 0;
    }
    if trimmed == probe {
        return 100;
    }
    if probe.chars().count() >= 4
        && (trimmed.contains(probe) || (trimmed.chars().count() >= 4 && probe.contains(trimmed)))
    {
        return 70;
    }
    if probe_tokens.is_empty() {
        return 0;
    }
    let line_tokens = ascii_tokens(trimmed);
    let shared = probe_tokens
        .iter()
        .filter(|token| line_tokens.iter().any(|candidate| candidate == *token))
        .count();
    if shared == 0 {
        return 0;
    }
    let ratio = shared as f64 / probe_tokens.len() as f64;
    if ratio < CLOSEST_TOKEN_RATIO {
        return 0;
    }
    (40 + 10 * shared as i32 + (ratio * 20.0) as i32).min(90)
}

/// ASCII identifier-ish tokens of at least three characters.
fn ascii_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            current.push(char::from(byte));
        } else if !current.is_empty() {
            if current.len() >= MIN_TOKEN_CHARS {
                tokens.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.len() >= MIN_TOKEN_CHARS {
        tokens.push(current);
    }
    tokens
}

fn find_line_index(line_starts: &[usize], offset: usize) -> usize {
    let mut lo = 0;
    let mut hi = line_starts.len() - 1;
    while lo < hi {
        let mid = (lo + hi + 1) >> 1;
        if line_starts[mid] <= offset {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

struct RangeMismatch<'a> {
    from: &'a ParsedRef,
    to: &'a ParsedRef,
    start: usize,
    end: usize,
    from_ok: bool,
    to_ok: bool,
    from_hash: &'a str,
    to_hash: &'a str,
}

fn build_range_mismatch(
    context: &ResolveContext<'_>,
    label: &str,
    mismatch: RangeMismatch<'_>,
) -> String {
    let RangeMismatch {
        from,
        to,
        start,
        end,
        from_ok,
        to_ok,
        from_hash,
        to_hash,
    } = mismatch;
    let range = if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    };
    let mut details = Vec::new();
    if !from_ok {
        details.push(format!(
            "from expected {}, actual {start}#{from_hash}",
            from.raw
        ));
    }
    if !to_ok && start != end {
        details.push(format!("to expected {}, actual {end}#{to_hash}", to.raw));
    }
    let mut parts = vec![format!(
        "{label}: hash mismatch at {}:{range} ({})",
        context.file_path,
        details.join("; ")
    )];
    if start == end {
        let hint = format_single_ref_hint(
            "Hint: ",
            from,
            &find_hash_hits(context.original, &from.hash, start),
        );
        if let Some(hint) = hint {
            parts.push(hint);
        }
    } else {
        let pair_hits = find_range_pair_hits(context.original, from, to, start, end);
        if (1..=MAX_HASH_HINTS).contains(&pair_hits.len()) {
            let list = pair_hits
                .iter()
                .map(|hit| {
                    format!(
                        "{}#{}..{}#{} (offset {})",
                        hit.start,
                        from.hash,
                        hit.end,
                        to.hash,
                        format_offset(hit.delta)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("Hint: matching range found at [{list}]"));
        } else {
            let from_hint = if from_ok {
                None
            } else {
                format_single_ref_hint(
                    "Hint (from): ",
                    from,
                    &find_hash_hits(context.original, &from.hash, start),
                )
            };
            if let Some(hint) = from_hint {
                parts.push(hint);
            }
            let to_hint = if to_ok {
                None
            } else {
                format_single_ref_hint(
                    "Hint (to): ",
                    to,
                    &find_hash_hits(context.original, &to.hash, end),
                )
            };
            if let Some(hint) = to_hint {
                parts.push(hint);
            }
        }
    }
    parts.push(format!(
        "Nearby lines:\n{}",
        format_nearby(context.original, start, end)
    ));
    parts.join("\n")
}

fn build_insert_mismatch(
    context: &ResolveContext<'_>,
    label: &str,
    side: &str,
    anchor: &ParsedRef,
    actual_hash: &str,
) -> String {
    let line = anchor.line;
    let mut parts = vec![format!(
        "{label}: hash mismatch at {}:{side}:{line} ({side} expected {}, actual {line}#{actual_hash})",
        context.file_path, anchor.raw
    )];
    if let Some(hint) = format_single_ref_hint(
        "Hint: ",
        anchor,
        &find_hash_hits(context.original, &anchor.hash, line),
    ) {
        parts.push(hint);
    }
    parts.push(format!(
        "Nearby lines:\n{}",
        format_nearby(context.original, line, line)
    ));
    parts.join("\n")
}

struct HashHit {
    line: usize,
    hash: String,
    delta: isize,
}

fn find_hash_hits(lines: &[String], target_hash: &str, target_line: usize) -> Vec<HashHit> {
    let mut hits = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line_hash(line) == target_hash)
        .map(|(index, _)| {
            let line = index + 1;
            HashHit {
                line,
                hash: target_hash.to_string(),
                delta: line as isize - target_line as isize,
            }
        })
        .collect::<Vec<_>>();
    hits.sort_by(|a, b| a.delta.abs().cmp(&b.delta.abs()).then(a.line.cmp(&b.line)));
    hits
}

struct PairHit {
    start: usize,
    end: usize,
    delta: isize,
}

fn find_range_pair_hits(
    lines: &[String],
    from: &ParsedRef,
    to: &ParsedRef,
    start: usize,
    end: usize,
) -> Vec<PairHit> {
    let span = end - start;
    let mut hits = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let Some(end_index) = index.checked_add(span) else {
            continue;
        };
        if end_index >= lines.len() {
            continue;
        }
        if line_hash(line) == from.hash && line_hash(&lines[end_index]) == to.hash {
            let start_line = index + 1;
            hits.push(PairHit {
                start: start_line,
                end: start_line + span,
                delta: start_line as isize - start as isize,
            });
        }
    }
    hits.sort_by(|a, b| {
        a.delta
            .abs()
            .cmp(&b.delta.abs())
            .then(a.start.cmp(&b.start))
    });
    hits
}

fn format_single_ref_hint(prefix: &str, reference: &ParsedRef, hits: &[HashHit]) -> Option<String> {
    if hits.is_empty() || hits.len() > MAX_HASH_HINTS {
        return None;
    }
    if hits.len() == 1 {
        let hit = &hits[0];
        return Some(format!(
            "{prefix}hash {} found at [{}#{}] (offset {})",
            reference.hash,
            hit.line,
            hit.hash,
            format_offset(hit.delta)
        ));
    }
    let list = hits
        .iter()
        .map(|hit| {
            format!(
                "{}#{} (offset {})",
                hit.line,
                hit.hash,
                format_offset(hit.delta)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!("{prefix}hash {} found at [{list}]", reference.hash))
}

fn format_nearby(original: &[String], start: usize, end: usize) -> String {
    let window_start = start.saturating_sub(3).max(1);
    let window_end = end + 3;
    let first = (window_start - 1).min(original.len());
    let last = window_end.min(original.len());
    format_numbered_preview(window_start, &original[first..last])
}

fn format_numbered_preview(first_number: usize, lines: &[String]) -> String {
    if lines.is_empty() {
        return "(empty)".to_string();
    }
    if lines.len() <= MAX_PREVIEW_LINES {
        return lines
            .iter()
            .enumerate()
            .map(|(offset, line)| format_preview_line(first_number + offset, line))
            .collect::<Vec<_>>()
            .join("\n");
    }
    let head_count = MAX_PREVIEW_LINES.div_ceil(2);
    let tail_count = MAX_PREVIEW_LINES - head_count;
    let mut preview: Vec<String> = lines
        .iter()
        .take(head_count)
        .enumerate()
        .map(|(offset, line)| format_preview_line(first_number + offset, line))
        .collect();
    preview.push(format!(
        "... ({} lines omitted) ...",
        lines.len() - MAX_PREVIEW_LINES
    ));
    let tail_first = first_number + lines.len() - tail_count;
    preview.extend(
        lines
            .iter()
            .skip(lines.len() - tail_count)
            .enumerate()
            .map(|(offset, line)| format_preview_line(tail_first + offset, line)),
    );
    preview.join("\n")
}

fn format_preview_line(number: usize, text: &str) -> String {
    format!(
        "{number}#{}| {}",
        line_hash(text),
        truncate_chars(text, MAX_PREVIEW_CHARS)
    )
}

fn truncate_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((index, _)) => &text[..index],
        None => text,
    }
}

fn format_offset(delta: isize) -> String {
    if delta >= 0 {
        format!("+{delta}")
    } else {
        format!("{delta}")
    }
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""))
}

fn parse_ref(value: &str, label: &str) -> Result<ParsedRef, String> {
    let mismatch = || {
        format!(
            "{label} must match \"line#hash\" (e.g. \"42#a7f\"); got {}",
            json_string(value)
        )
    };
    let Some((line_part, hash_part)) = value.split_once('#') else {
        return Err(mismatch());
    };
    if line_part.is_empty()
        || line_part.starts_with('0')
        || !line_part.bytes().all(|byte| byte.is_ascii_digit())
        || hash_part.len() != 3
        || !hash_part.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(mismatch());
    }
    let Ok(line) = line_part.parse::<usize>() else {
        return Err(format!(
            "{label} has invalid line number in {}",
            json_string(value)
        ));
    };
    Ok(ParsedRef {
        line,
        hash: hash_part.to_ascii_lowercase(),
        raw: value.to_string(),
    })
}
