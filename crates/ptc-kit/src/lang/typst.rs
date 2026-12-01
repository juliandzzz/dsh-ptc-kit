//! Typst structural extractor: nested `section`/`heading` trees and `#let` declarations.

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    walk_container(tree.root_node(), ctx, &mut out);
    out
}

fn walk_container(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    for child in container.children(&mut cursor) {
        match child.kind() {
            "section" => {
                if let Some(node) = extract_section(child, ctx) {
                    out.push(node);
                }
            }
            "let" => {
                if let Some(node) = extract_let(child, ctx) {
                    out.push(node);
                }
            }
            "code" | "content" => walk_container(child, ctx, out),
            _ => {}
        }
    }
}

fn extract_section(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let mut cursor = node.walk();
    let mut heading_node = None;
    let mut content_node = None;
    for child in node.children(&mut cursor) {
        match child.kind() {
            "heading" if heading_node.is_none() => heading_node = Some(child),
            "content" if content_node.is_none() => content_node = Some(child),
            _ => {}
        }
    }
    let heading = heading_node?;
    let raw_heading = ctx.node_text(heading).trim();
    let signature = ExtractCtx::normalize_sig(raw_heading);
    let name = heading_name(raw_heading);
    if name.is_empty() {
        return None;
    }

    let (start_line, raw_end) = ctx.line_span(node);
    let end_line = trim_section_end(ctx.lines, start_line, raw_end);

    let mut children = Vec::new();
    if let Some(content) = content_node {
        walk_container(content, ctx, &mut children);
    }

    Some(OutlineNode::new(NodeKind::Heading, name, signature, true, start_line, end_line).with_children(children))
}

fn extract_let(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let pattern = node.child_by_field_name("pattern")?;
    let value = node.child_by_field_name("value");

    let (kind, name) = match pattern.kind() {
        "call" => {
            let ident = pattern.child_by_field_name("item")?;
            (NodeKind::Fn, ctx.node_text(ident).trim().to_string())
        }
        "ident" => {
            let is_fn = value.is_some_and(|v| v.kind() == "lambda");
            let kind = if is_fn { NodeKind::Fn } else { NodeKind::Const };
            (kind, ctx.node_text(pattern).trim().to_string())
        }
        _ => return None,
    };
    if name.is_empty() {
        return None;
    }

    // In markup mode, `#let ...` has an anonymous `#` sibling right before `let`.
    let anchor = prev_hash_sibling(node).unwrap_or(node);
    let (start_line, _) = ctx.decl_span(anchor, &[], false);
    let (_, end_line) = ctx.line_span(node);

    let signature = build_let_signature(node, pattern, value, kind, ctx);
    Some(OutlineNode::new(kind, name, signature, true, start_line, end_line))
}

fn prev_hash_sibling(node: Node<'_>) -> Option<Node<'_>> {
    let prev = node.prev_sibling()?;
    (prev.kind() == "#").then_some(prev)
}

fn build_let_signature(
    node: Node<'_>,
    pattern: Node<'_>,
    value: Option<Node<'_>>,
    kind: NodeKind,
    ctx: &ExtractCtx<'_>,
) -> String {
    let prefix = if prev_hash_sibling(node).is_some() { "#let" } else { "let" };
    let pat_text = ExtractCtx::normalize_sig(ctx.node_text(pattern));
    if kind == NodeKind::Fn {
        return ExtractCtx::normalize_sig(&format!("{prefix} {pat_text}"));
    }
    if let Some(val) = value {
        let raw_val = ctx.node_text(val).trim();
        if !raw_val.contains('\n') && raw_val.chars().count() <= 60 {
            return ExtractCtx::normalize_sig(&format!("{prefix} {pat_text} = {raw_val}"));
        }
    }
    ExtractCtx::normalize_sig(&format!("{prefix} {pat_text}"))
}

/// Strip leading `=` markers and trailing `<label>` from a Typst heading.
fn heading_name(raw_heading: &str) -> String {
    let without_eq = raw_heading.trim_start_matches('=').trim();
    let without_label = match without_eq.rsplit_once('<') {
        Some((head, tail)) if tail.ends_with('>') && !tail.contains(char::is_whitespace) => head.trim(),
        _ => without_eq,
    };
    ExtractCtx::normalize_sig(without_label)
}

/// Trim trailing blank lines (and parbreak boundaries) from a Typst `section` span.
fn trim_section_end(lines: &[&str], start_line: usize, raw_end: usize) -> usize {
    let mut end = raw_end.min(lines.len()).max(start_line);
    while end > start_line {
        let t = lines[end - 1].trim();
        // tree-sitter-typst sometimes extends a section's end row onto the next heading's line.
        if t.is_empty() || (end > start_line && t.starts_with('=')) {
            end -= 1;
            continue;
        }
        break;
    }
    end.max(start_line)
}
