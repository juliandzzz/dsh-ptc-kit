//! YAML / TOML / JSON structural extractor.
//!
//! Config files outline by key, not by declaration: every mapping key becomes a
//! `NodeKind::Key` node whose span covers its whole value block, so a parent key
//! covers its nested subtree. Sequence entries that name themselves (`id`/`name`)
//! become labelled children instead of anonymous indices, while scalar-only
//! sequences are deliberately not expanded.

use tree_sitter::{Node, Tree};

use crate::lang::{ExtractCtx, Language};
use crate::model::{NodeKind, OutlineNode};

/// Longest scalar text rendered inside a signature.
const MAX_PREVIEW_CHARS: usize = 48;

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let root = tree.root_node();
    let mut out = Vec::new();
    match ctx.language {
        Language::Yaml => yaml_document(root, ctx, &mut out),
        Language::Toml => toml_document(root, ctx, &mut out),
        Language::Json => json_document(root, ctx, &mut out),
        other => unreachable!("structured extractor called with {other:?}"),
    }
    out
}

/// Named children; config grammars interleave punctuation, so unnamed children are noise.
fn named<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

/// Single-line, length-bounded scalar text for signatures.
fn preview(raw: &str) -> String {
    let line = raw.lines().next().unwrap_or("").trim();
    let mut out: String = line.chars().take(MAX_PREVIEW_CHARS).collect();
    if line.chars().count() > MAX_PREVIEW_CHARS {
        out.push('…');
    }
    out
}

fn strip_quotes(raw: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = raw.strip_prefix(quote).and_then(|rest| rest.strip_suffix(quote)) {
            return inner;
        }
    }
    raw
}

fn has_single_short_line(raw: &str) -> bool {
    let line = raw.trim();
    !line.contains('\n') && line.chars().count() <= MAX_PREVIEW_CHARS
}

/// Full key text on one line, unquoted. Keys are not length-truncated so that
/// `find_symbols` can match them exactly.
fn key_name(raw: &str) -> String {
    strip_quotes(raw.trim()).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 1-based inclusive span with trailing blank lines trimmed: the TOML grammar
/// attaches a trailing blank line to the table that precedes it.
fn trimmed_span(node: Node<'_>, ctx: &ExtractCtx<'_>) -> (usize, usize) {
    let (start, mut end) = ctx.line_span(node);
    while end > start && ctx.lines.get(end - 1).is_none_or(|line| line.trim().is_empty()) {
        end -= 1;
    }
    (start, end)
}

// ---------------------------------------------------------------- YAML

fn yaml_document(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    match node.kind() {
        "stream" | "document" => {
            for child in named(node) {
                yaml_document(child, ctx, out);
            }
        }
        _ => {
            let payload = yaml_payload(node);
            match payload.kind() {
                "block_mapping" | "flow_mapping" => yaml_mapping(payload, ctx, out),
                "block_sequence" | "flow_sequence" => yaml_entries(payload, ctx, out),
                _ => {}
            }
        }
    }
}

/// Peel `block_node`/`flow_node` wrappers down to the payload. Anchors and tags
/// precede the payload, so the last named child wins.
fn yaml_payload(node: Node<'_>) -> Node<'_> {
    let mut current = node;
    while matches!(current.kind(), "block_node" | "flow_node") {
        let Some(child) = named(current).last().copied() else {
            break;
        };
        current = child;
    }
    current
}

fn yaml_is_collection(node: Node<'_>) -> bool {
    matches!(node.kind(), "block_mapping" | "flow_mapping" | "block_sequence" | "flow_sequence")
}

fn yaml_is_pair(node: Node<'_>) -> bool {
    matches!(node.kind(), "block_mapping_pair" | "flow_pair")
}

fn yaml_scalar_text(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let payload = yaml_payload(node);
    if yaml_is_collection(payload) {
        return None;
    }
    Some(key_name(ctx.node_text(payload)))
}

fn yaml_mapping(map: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for pair in named(map) {
        if !yaml_is_pair(pair) {
            continue;
        }
        if let Some(node) = yaml_pair_node(pair, ctx) {
            out.push(node);
        }
    }
}

fn yaml_pair_node(pair: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = yaml_scalar_text(pair.child_by_field_name("key")?, ctx)?;
    if name.is_empty() {
        return None;
    }
    let (start, end) = trimmed_span(pair, ctx);
    let mut children = Vec::new();
    let signature = ExtractCtx::normalize_sig(&match pair.child_by_field_name("value") {
        Some(value) => {
            let payload = yaml_payload(value);
            let raw = ctx.node_text(payload);
            if yaml_is_collection(payload) {
                yaml_collect(payload, ctx, &mut children);
                if matches!(payload.kind(), "flow_sequence" | "flow_mapping") && has_single_short_line(raw) {
                    format!("{name}: {}", raw.trim())
                } else {
                    format!("{name}:")
                }
            } else {
                format!("{name}: {}", preview(raw))
            }
        }
        None => name.clone(),
    });
    Some(OutlineNode::new(NodeKind::Key, name, signature, true, start, end).with_children(children))
}

fn yaml_collect(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    match node.kind() {
        "block_mapping" | "flow_mapping" => yaml_mapping(node, ctx, out),
        "block_sequence" | "flow_sequence" => yaml_entries(node, ctx, out),
        _ => {}
    }
}

fn yaml_entries(sequence: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for item in named(sequence) {
        let payload = yaml_item_payload(item);
        match payload.kind() {
            "block_mapping" | "flow_mapping" => yaml_entry(payload, ctx, out),
            "block_sequence" | "flow_sequence" => yaml_entries(payload, ctx, out),
            // Scalar items are skipped: an outline must not explode a string list.
            _ => {}
        }
    }
}

fn yaml_item_payload(item: Node<'_>) -> Node<'_> {
    if item.kind() == "block_sequence_item" {
        match named(item).first() {
            Some(child) => yaml_payload(*child),
            None => item,
        }
    } else {
        yaml_payload(item)
    }
}

/// One named entry for a mapping inside a sequence, labelled by its `id`/`name` key.
/// Unlabelled mappings contribute their keys directly so nested config stays visible.
fn yaml_entry(map: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let pairs: Vec<Node<'_>> = named(map).into_iter().filter(|pair| yaml_is_pair(*pair)).collect();
    let Some((label_idx, label_key, label_value)) = yaml_identity(&pairs, ctx) else {
        for pair in pairs {
            if let Some(node) = yaml_pair_node(pair, ctx) {
                out.push(node);
            }
        }
        return;
    };
    let (start, end) = trimmed_span(map, ctx);
    let mut children = Vec::new();
    for (idx, pair) in pairs.iter().enumerate() {
        if idx == label_idx {
            continue;
        }
        if let Some(node) = yaml_pair_node(*pair, ctx) {
            children.push(node);
        }
    }
    let signature = ExtractCtx::normalize_sig(&format!("- {label_key}: {label_value}"));
    out.push(OutlineNode::new(NodeKind::Key, label_value, signature, true, start, end).with_children(children));
}

/// `(pair index, key, value)` of the first `id`/`name` scalar pair.
fn yaml_identity(pairs: &[Node<'_>], ctx: &ExtractCtx<'_>) -> Option<(usize, String, String)> {
    pairs.iter().enumerate().find_map(|(idx, pair)| {
        let key = yaml_scalar_text(pair.child_by_field_name("key")?, ctx)?;
        if key != "id" && key != "name" {
            return None;
        }
        let value = yaml_scalar_text(pair.child_by_field_name("value")?, ctx)?;
        (!value.is_empty()).then_some((idx, key, value))
    })
}

// ---------------------------------------------------------------- JSON

fn json_document(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    match node.kind() {
        "document" => {
            for child in named(node) {
                json_document(child, ctx, out);
            }
        }
        "object" => json_object(node, ctx, out),
        "array" => json_entries(node, ctx, out),
        _ => {}
    }
}

fn json_object(object: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for pair in named(object) {
        if pair.kind() != "pair" {
            continue;
        }
        if let Some(node) = json_pair_node(pair, ctx) {
            out.push(node);
        }
    }
}

fn json_pair_node(pair: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = json_string_text(pair.child_by_field_name("key")?, ctx);
    if name.is_empty() {
        return None;
    }
    let (start, end) = trimmed_span(pair, ctx);
    let mut children = Vec::new();
    let signature = ExtractCtx::normalize_sig(&match pair.child_by_field_name("value") {
        Some(value) => match value.kind() {
            "object" => {
                json_object(value, ctx, &mut children);
                format!("\"{name}\": {{")
            }
            "array" => {
                json_entries(value, ctx, &mut children);
                format!("\"{name}\": [")
            }
            _ => format!("\"{name}\": {}", preview(ctx.node_text(value))),
        },
        None => format!("\"{name}\":"),
    });
    Some(OutlineNode::new(NodeKind::Key, name, signature, true, start, end).with_children(children))
}

fn json_entries(array: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for value in named(array) {
        match value.kind() {
            "object" => json_entry(value, ctx, out),
            "array" => json_entries(value, ctx, out),
            _ => {}
        }
    }
}

/// One named entry for an object inside an array, labelled by its `id`/`name` string.
fn json_entry(object: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let pairs: Vec<Node<'_>> = named(object).into_iter().filter(|pair| pair.kind() == "pair").collect();
    let Some((label_idx, label_key, label_value)) = json_identity(&pairs, ctx) else {
        for pair in pairs {
            if let Some(node) = json_pair_node(pair, ctx) {
                out.push(node);
            }
        }
        return;
    };
    let (start, end) = trimmed_span(object, ctx);
    let mut children = Vec::new();
    for (idx, pair) in pairs.iter().enumerate() {
        if idx == label_idx {
            continue;
        }
        if let Some(node) = json_pair_node(*pair, ctx) {
            children.push(node);
        }
    }
    let name = preview(strip_quotes(&label_value));
    let signature = ExtractCtx::normalize_sig(&format!("\"{label_key}\": {label_value}"));
    out.push(OutlineNode::new(NodeKind::Key, name, signature, true, start, end).with_children(children));
}

/// `(pair index, key, value)` of the first `id`/`name` string pair.
fn json_identity(pairs: &[Node<'_>], ctx: &ExtractCtx<'_>) -> Option<(usize, String, String)> {
    pairs.iter().enumerate().find_map(|(idx, pair)| {
        let key = json_string_text(pair.child_by_field_name("key")?, ctx);
        if key != "id" && key != "name" {
            return None;
        }
        let value = pair.child_by_field_name("value")?;
        if value.kind() != "string" {
            return None;
        }
        let rendered = preview(ctx.node_text(value));
        (!strip_quotes(&rendered).is_empty()).then_some((idx, key, rendered))
    })
}

/// Text of a JSON `string` node without its surrounding quotes.
fn json_string_text(node: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    let content = named(node)
        .into_iter()
        .find(|child| child.kind() == "string_content")
        .map(|child| ctx.node_text(child));
    let raw = content.unwrap_or_else(|| ctx.node_text(node));
    key_name(raw)
}

// ---------------------------------------------------------------- TOML

fn toml_document(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for item in named(node) {
        match item.kind() {
            "table" | "table_array_element" => toml_section(item, ctx, out),
            "pair" => {
                if let Some(node) = toml_pair_node(item, ctx) {
                    out.push(node);
                }
            }
            _ => {}
        }
    }
}

/// A `[table]` / `[[array_table]]` section; its span covers the whole section body.
fn toml_section(section: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut name = String::new();
    let mut children = Vec::new();
    for child in named(section) {
        match child.kind() {
            "bare_key" | "quoted_key" | "dotted_key" if name.is_empty() => {
                name = toml_key_text(child, ctx);
            }
            "pair" => {
                if let Some(node) = toml_pair_node(child, ctx) {
                    children.push(node);
                }
            }
            _ => {}
        }
    }
    if name.is_empty() {
        return;
    }
    let (start, end) = trimmed_span(section, ctx);
    let signature = ExtractCtx::normalize_sig(&if section.kind() == "table_array_element" {
        format!("[[{name}]]")
    } else {
        format!("[{name}]")
    });
    out.push(OutlineNode::new(NodeKind::Key, name, signature, true, start, end).with_children(children));
}

/// A `key = value` pair; inline tables contribute their own keys as children.
fn toml_pair_node(pair: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let members = named(pair);
    let name = toml_key_text(*members.first()?, ctx);
    if name.is_empty() {
        return None;
    }
    let (start, end) = trimmed_span(pair, ctx);
    let mut children = Vec::new();
    let signature = match members.get(1) {
        Some(value) => {
            let rendered = toml_value(value, ctx, &mut children);
            format!("{name} = {rendered}")
        }
        None => name.clone(),
    };
    Some(OutlineNode::new(NodeKind::Key, name, signature, true, start, end).with_children(children))
}

fn toml_value(value: &Node<'_>, ctx: &ExtractCtx<'_>, children: &mut Vec<OutlineNode>) -> String {
    match value.kind() {
        "inline_table" => {
            for pair in named(*value) {
                if pair.kind() == "pair"
                    && let Some(node) = toml_pair_node(pair, ctx)
                {
                    children.push(node);
                }
            }
            toml_short(*value, ctx).unwrap_or_else(|| "{ … }".to_string())
        }
        "array" => toml_short(*value, ctx).unwrap_or_else(|| "[ … ]".to_string()),
        _ => preview(ctx.node_text(*value)),
    }
}

/// Verbatim source text when it stays on one short line.
fn toml_short(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let raw = ctx.node_text(node);
    has_single_short_line(raw).then(|| raw.trim().to_string())
}

fn toml_key_text(key: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    key_name(ctx.node_text(key))
}
