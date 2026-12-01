//! Direct local-disk hashed file reading (`read`).
//!
//! Offloads file I/O, binary/UTF-8 checks, line splitting, and FNV-1a hashing out of the
//! long-lived Node host so large files never bloat the V8 heap.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::hash::{line_hash, split_lines};

const BINARY_SAMPLE_BYTES: usize = 8192;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HashedLine {
    pub number: usize,
    pub text: String,
    pub hash: String,
    #[serde(rename = "ref")]
    pub line_ref: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadResponse {
    pub ok: bool,
    #[serde(rename = "resolvedPath", skip_serializing_if = "Option::is_none")]
    pub resolved_path: Option<String>,
    #[serde(rename = "totalLines", default)]
    pub total_lines: usize,
    #[serde(default)]
    pub lines: Vec<HashedLine>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub enum DiskReadError {
    PermissionDenied(String),
    NotFound(String),
    TooLarge,
    Other(String),
}

pub fn resolve_abs(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    }
}

pub fn read_utf8_text_checked(
    path: &Path,
    display: &str,
    max_bytes: Option<u64>,
) -> Result<(String, String), DiskReadError> {
    let abs = resolve_abs(path);
    let meta = std::fs::metadata(&abs).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => DiskReadError::PermissionDenied(format!("EACCES: cannot read \"{display}\": {e}")),
        ErrorKind::NotFound => DiskReadError::NotFound(format!("ENOENT: cannot read \"{display}\": {e}")),
        _ => DiskReadError::Other(format!("cannot read \"{display}\": {e}")),
    })?;
    if !meta.is_file() {
        return Err(DiskReadError::Other(format!(
            "cannot read \"{display}\": not a regular file"
        )));
    }
    if let Some(limit) = max_bytes
        && meta.len() > limit
    {
        return Err(DiskReadError::TooLarge);
    }
    let raw = std::fs::read(&abs).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => DiskReadError::PermissionDenied(format!("EACCES: cannot read \"{display}\": {e}")),
        ErrorKind::NotFound => DiskReadError::NotFound(format!("ENOENT: cannot read \"{display}\": {e}")),
        _ => DiskReadError::Other(format!("cannot read \"{display}\": {e}")),
    })?;
    let sample_len = raw.len().min(BINARY_SAMPLE_BYTES);
    if raw[..sample_len].contains(&0) {
        return Err(DiskReadError::Other(format!(
            "cannot read \"{display}\": binary file"
        )));
    }
    let text = String::from_utf8(raw).map_err(|_| {
        DiskReadError::Other(format!("cannot read \"{display}\": invalid UTF-8 text"))
    })?;
    Ok((abs.to_string_lossy().into_owned(), text))
}

pub fn read_file_range(
    path: &Path,
    display: &str,
    start: Option<usize>,
    end: Option<usize>,
) -> ReadResponse {
    let (resolved_path, text) = match read_utf8_text_checked(path, display, None) {
        Ok(v) => v,
        Err(DiskReadError::PermissionDenied(msg)) => {
            return ReadResponse {
                ok: false,
                resolved_path: None,
                total_lines: 0,
                lines: Vec::new(),
                code: Some("EACCES".to_string()),
                error: Some(msg),
            };
        }
        Err(DiskReadError::NotFound(msg)) => {
            return ReadResponse {
                ok: false,
                resolved_path: None,
                total_lines: 0,
                lines: Vec::new(),
                code: Some("ENOENT".to_string()),
                error: Some(msg),
            };
        }
        Err(DiskReadError::Other(msg)) => {
            return ReadResponse {
                ok: false,
                resolved_path: None,
                total_lines: 0,
                lines: Vec::new(),
                code: None,
                error: Some(msg),
            };
        }
        Err(DiskReadError::TooLarge) => unreachable!(),
    };

    let raw_lines = split_lines(&text);
    let total_lines = raw_lines.len();
    let (slice_start, slice_end) = match start {
        None => (1usize, total_lines),
        Some(s) => {
            let e = end.unwrap_or(s).min(total_lines);
            (s, e)
        }
    };

    let mut out = Vec::new();
    if slice_start >= 1 && slice_start <= slice_end {
        out.reserve(slice_end - slice_start + 1);
        for (idx, line) in raw_lines[slice_start - 1..slice_end].iter().enumerate() {
            let number = slice_start + idx;
            let hash = line_hash(line);
            let line_ref = format!("{number}#{hash}");
            out.push(HashedLine {
                number,
                text: (*line).to_string(),
                hash,
                line_ref,
            });
        }
    }

    ReadResponse {
        ok: true,
        resolved_path: Some(resolved_path),
        total_lines,
        lines: out,
        code: None,
        error: None,
    }
}

