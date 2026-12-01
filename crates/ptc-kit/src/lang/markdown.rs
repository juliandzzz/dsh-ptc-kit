//! Markdown structural extractor: YAML frontmatter plus a nested ATX/Setext heading tree.
//!
//! Line scanning is deliberate: frontmatter, fences, and headings are line-level constructs,
//! so scanning keeps every section `end_line` exact without a tree-sitter tree.

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

/// State of an open fenced code block.
#[derive(Clone, Copy)]
struct Fence {
    byte: u8,
    len: usize,
}

struct Heading {
    level: usize,
    /// 1-based line holding the heading text.
    line: usize,
    text: String,
}

pub fn extract(ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let lines = ctx.lines;
    let mut nodes = Vec::new();

    let mut body_start = 0;
    if let Some(end) = frontmatter_end(lines) {
        nodes.push(OutlineNode::new(
            NodeKind::Frontmatter,
            "frontmatter",
            "--- frontmatter",
            true,
            1,
            end,
        ));
        body_start = end;
    }

    let headings = scan_headings(lines, body_start);
    if headings.is_empty() {
        return nodes;
    }
    let ends = section_ends(lines, &headings);
    let mut idx = 0;
    nodes.extend(build_tree(&headings, &ends, &mut idx, 0));
    nodes
}

/// 1-based last line of a closed leading YAML frontmatter block, if any.
///
/// Only line 1 (after a UTF-8 BOM and surrounding whitespace) may open the block.
fn frontmatter_end(lines: &[&str]) -> Option<usize> {
    let first = lines.first()?.trim_start_matches('\u{feff}').trim();
    if first != "---" {
        return None;
    }
    lines.iter().enumerate().skip(1).find_map(|(idx, line)| {
        let trimmed = line.trim();
        (trimmed == "---" || trimmed == "...").then_some(idx + 1)
    })
}

fn scan_headings(lines: &[&str], start: usize) -> Vec<Heading> {
    let mut headings = Vec::new();
    let mut fence: Option<Fence> = None;
    let mut i = start;
    while i < lines.len() {
        let line = lines[i];
        if let Some(open) = fence {
            if closes_fence(line, open) {
                fence = None;
            }
            i += 1;
            continue;
        }
        if let Some(open) = opens_fence(line) {
            fence = Some(open);
            i += 1;
            continue;
        }
        if let Some((level, text)) = atx_heading(line) {
            headings.push(Heading { level, line: i + 1, text });
            i += 1;
            continue;
        }
        if is_paragraph_line(line)
            && i + 1 < lines.len()
            && let Some(level) = setext_underline(lines[i + 1])
        {
            headings.push(Heading { level, line: i + 1, text: line.trim().to_string() });
            i += 2;
            continue;
        }
        i += 1;
    }
    headings
}

/// Last line of every heading's section: the line before the next same-or-higher
/// heading, with trailing blank lines trimmed so parents still cover their children.
fn section_ends(lines: &[&str], headings: &[Heading]) -> Vec<usize> {
    let mut ends = Vec::with_capacity(headings.len());
    for (idx, heading) in headings.iter().enumerate() {
        let mut end = lines.len();
        for next in &headings[idx + 1..] {
            if next.level <= heading.level {
                end = next.line - 1;
                break;
            }
        }
        ends.push(trim_trailing_blank(lines, heading.line, end));
    }
    ends
}

fn trim_trailing_blank(lines: &[&str], start: usize, mut end: usize) -> usize {
    while end > start && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    end.max(start)
}

/// Nest headings by level; heading levels are bounded (ATX 1..=6, Setext 1..=2),
/// so this recursion is at most six frames deep.
fn build_tree(
    headings: &[Heading],
    ends: &[usize],
    idx: &mut usize,
    parent_level: usize,
) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    while *idx < headings.len() {
        let current = *idx;
        let heading = &headings[current];
        if heading.level <= parent_level {
            break;
        }
        *idx += 1;
        let children = build_tree(headings, ends, idx, heading.level);
        let signature = format!("{} {}", "#".repeat(heading.level), heading.text);
        out.push(
            OutlineNode::new(
                NodeKind::Heading,
                heading.text.clone(),
                signature,
                true,
                heading.line,
                ends[current],
            )
            .with_children(children),
        );
    }
    out
}

/// Leading indentation in bytes, or `None` when the line is indented enough to be
/// a code block (4+ spaces or a leading tab) and therefore cannot hold a heading.
fn indent(line: &str) -> Option<usize> {
    let mut spaces = 0;
    for byte in line.bytes() {
        match byte {
            b' ' => spaces += 1,
            b'\t' => return None,
            _ => break,
        }
        if spaces > 3 {
            return None;
        }
    }
    Some(spaces)
}

fn opens_fence(line: &str) -> Option<Fence> {
    let start = indent(line)?;
    let rest = line.get(start..)?;
    let byte = *rest.as_bytes().first()?;
    if byte != b'`' && byte != b'~' {
        return None;
    }
    let len = rest.bytes().take_while(|b| *b == byte).count();
    if len < 3 {
        return None;
    }
    // A backtick fence's info string may not contain backticks.
    if byte == b'`' && rest[len..].contains('`') {
        return None;
    }
    Some(Fence { byte, len })
}

fn closes_fence(line: &str, fence: Fence) -> bool {
    let Some(start) = indent(line) else {
        return false;
    };
    let rest = &line[start..];
    let len = rest.bytes().take_while(|b| *b == fence.byte).count();
    len >= fence.len && rest[len..].trim().is_empty()
}

/// `(level, text)` for an ATX heading (`#`..`######` followed by space/tab or EOL).
fn atx_heading(line: &str) -> Option<(usize, String)> {
    let start = indent(line)?;
    let rest = &line[start..];
    let level = rest.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let after = &rest[level..];
    if !after.is_empty() && !after.starts_with(' ') && !after.starts_with('\t') {
        return None;
    }
    let text = strip_closing_hashes(after.trim());
    if text.is_empty() {
        return None;
    }
    Some((level, text.to_string()))
}

/// Drop a trailing `###` closing sequence, which must follow whitespace.
fn strip_closing_hashes(text: &str) -> &str {
    let trimmed = text.trim_end();
    let closed = trimmed.trim_end_matches('#');
    if closed.len() == trimmed.len() || closed.is_empty() {
        return trimmed;
    }
    if closed.ends_with(' ') || closed.ends_with('\t') {
        closed.trim_end()
    } else {
        trimmed
    }
}

/// Setext heading level from an underline line (`===` -> 1, `---` -> 2).
fn setext_underline(line: &str) -> Option<usize> {
    let start = indent(line)?;
    let rest = line[start..].trim_end();
    let byte = *rest.as_bytes().first()?;
    if byte != b'=' && byte != b'-' {
        return None;
    }
    if !rest.bytes().all(|b| b == byte) {
        return None;
    }
    Some(if byte == b'=' { 1 } else { 2 })
}

/// Text that can be the first line of a Setext heading paragraph.
///
/// Block markers are excluded so a list item, quote, or table row followed by
/// `---` stays a thematic break instead of growing a bogus heading.
fn is_paragraph_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || indent(line).is_none() {
        return false;
    }
    let first = trimmed.as_bytes()[0];
    if matches!(first, b'-' | b'+' | b'*' | b'>' | b'|' | b'<' | b'#' | b'`' | b'~') {
        return false;
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 {
        let rest = &trimmed[digits..];
        if rest.starts_with('.') || rest.starts_with(')') {
            return false;
        }
    }
    true
}
