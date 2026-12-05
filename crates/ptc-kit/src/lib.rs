//! Stateless single-file structural outline engine for LLM/PTC coding workflows.

pub mod cancel;
pub mod ast_grep;
pub mod format;
pub mod diag;
pub mod fs_ops;
pub mod search;
pub mod patch;
pub mod hash;
pub mod lang;
pub mod model;
pub mod runtime;

use std::path::Path;

use crate::hash::split_lines;
use crate::lang::{extract_source, Language};
use crate::model::{flatten_nodes, FileOutline, OutlineOptions};

/// Outline a single file on disk.
pub fn outline_file(path: &Path, opts: &OutlineOptions) -> Result<FileOutline, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("expected a regular file, got directory/non-file: {}", path.display()));
    }
    let Some(lang) = Language::from_path(path) else {
        return Ok(FileOutline::unsupported(path.to_string_lossy().into_owned()));
    };
    let source = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    outline_source(&path.to_string_lossy(), lang, &source, opts)
}

/// Outline an in-memory source string.
pub fn outline_source(
    path: &str,
    lang: Language,
    source: &str,
    opts: &OutlineOptions,
) -> Result<FileOutline, String> {
    let lines = split_lines(source);
    let extracted = extract_source(lang, source, &lines, opts.include_fields)?;
    let items = flatten_nodes(lang.scope_sep(), &lines, &extracted.nodes, opts);
    Ok(FileOutline {
        path: path.to_string(),
        language: lang.code().to_string(),
        unsupported: false,
        total_lines: lines.len(),
        error_count: extracted.error_count,
        items,
    })
}
