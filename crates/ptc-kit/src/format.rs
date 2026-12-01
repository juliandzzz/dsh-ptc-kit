//! Compact LLM-oriented plain text formatter for single-file outlines.

use std::fmt::Write;

use crate::model::FileOutline;

pub fn render_outline(file: &FileOutline) -> String {
    let mut out = String::new();
    if file.unsupported {
        let _ = writeln!(out, "# {} [unsupported]", file.path);
        return out;
    }
    if file.error_count > 0 {
        let _ = writeln!(
            out,
            "# {} [{}, {}L, {} parse err]",
            file.path, file.language, file.total_lines, file.error_count
        );
    } else {
        let _ = writeln!(
            out,
            "# {} [{}, {}L]",
            file.path, file.language, file.total_lines
        );
    }
    for item in &file.items {
        let indent = "  ".repeat(item.depth);
        let span = if item.start == item.end {
            item.start_ref.clone()
        } else {
            format!("{}-{}", item.start_ref, item.end_ref)
        };
        let label = if item.signature.is_empty() {
            format!("{} {}", item.kind.as_str(), item.name)
        } else {
            item.signature.clone()
        };
        let _ = writeln!(out, "{indent}{span}  {label}");
    }
    out
}
