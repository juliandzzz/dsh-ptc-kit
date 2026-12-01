//! Infrastructure and configuration extractors: HCL, Nix, INI, KDL, JSON5, RON.
//!
//! These formats outline by container and key rather than by declaration: blocks,
//! sections, attrsets, and objects become parents whose children are the entries
//! they hold. Container spans cover their whole body, so a parent always encloses
//! its descendants.
//!
//! These entries are the outline itself, so `include_fields` does not gate them:
//! unlike code struct fields, hiding them would leave an empty file. None of these
//! grammars express visibility, so every node is public.

use tree_sitter::{Node, Tree};

use crate::lang::{ExtractCtx, Language};
use crate::model::{NodeKind, OutlineNode};

/// Longest scalar text rendered inside a signature.
const MAX_PREVIEW_CHARS: usize = 48;

/// Longest single-line value kept verbatim in a signature.
const MAX_INLINE_CHARS: usize = 60;

/// HCL block types that open a top-level Terraform construct.
const HCL_MODULE_BLOCKS: [&str; 8] = [
    "resource",
    "data",
    "module",
    "variable",
    "output",
    "locals",
    "provider",
    "terraform",
];

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let root = tree.root_node();
    let mut out = Vec::new();
    match ctx.language {
        Language::Hcl => hcl_document(root, ctx, &mut out),
        Language::Nix => nix_document(root, ctx, &mut out),
        Language::Ini => ini_document(root, ctx, &mut out),
        Language::Kdl => kdl_document(root, ctx, &mut out),
        Language::Json5 => json5_document(root, ctx, &mut out),
        Language::Ron => ron_document(root, ctx, &mut out),
        other => unreachable!("infra/config extractor called with {other:?}"),
    }
    out
}

// ---------------------------------------------------------------- helpers

/// Named children; these grammars interleave punctuation, so unnamed children are noise.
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

/// Strip matching single or double quotes from a scalar.
fn strip_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = trimmed
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    trimmed
}

/// Key text on one line, unquoted.
fn key_name(raw: &str) -> String {
    strip_quotes(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Verbatim text when it stays on one short line, otherwise a preview.
fn inline_or_preview(raw: &str) -> String {
    let line = raw.trim();
    if !line.contains('\n') && line.chars().count() <= MAX_INLINE_CHARS {
        line.to_string()
    } else {
        preview(line)
    }
}

fn child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    named(node).into_iter().find(|child| child.kind() == kind)
}

// ---------------------------------------------------------------- HCL

fn hcl_document(root: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for child in named(root) {
        if child.kind() == "body" {
            hcl_body(child, ctx, out, true);
        }
    }
}

fn hcl_body(body: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>, top_level: bool) {
    for child in named(body) {
        let node = match child.kind() {
            "attribute" => hcl_attribute_node(child, ctx),
            "block" => hcl_block_node(child, ctx, top_level),
            _ => None,
        };
        if let Some(node) = node {
            out.push(node);
        }
    }
}

/// A Terraform block. Top-level constructs become modules, nested sub-blocks keys.
fn hcl_block_node(block: Node<'_>, ctx: &ExtractCtx<'_>, top_level: bool) -> Option<OutlineNode> {
    let members = named(block);
    let type_node = members
        .iter()
        .find(|member| member.kind() == "identifier")?;
    let block_type = ctx.node_text(*type_node).trim();
    if block_type.is_empty() {
        return None;
    }
    let labels: Vec<String> = members
        .iter()
        .filter(|member| member.kind() == "string_lit")
        .map(|member| hcl_string_value(*member, ctx))
        .collect();
    let body = members
        .iter()
        .find(|member| member.kind() == "body")
        .copied();
    let name = if labels.is_empty() {
        block_type.to_string()
    } else {
        format!("{block_type}.{}", labels.join("."))
    };
    let kind = if top_level && HCL_MODULE_BLOCKS.contains(&block_type) {
        NodeKind::Module
    } else {
        NodeKind::Key
    };
    let signature = ctx.header_before(block, body);
    let mut children = Vec::new();
    if let Some(body_node) = body {
        hcl_body(body_node, ctx, &mut children, false);
    }
    let (start, end) = ctx.line_span(block);
    Some(OutlineNode::new(kind, name, signature, true, start, end).with_children(children))
}

/// Text of a quoted HCL string literal used as a block label.
fn hcl_string_value(node: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    match child_of_kind(node, "template_literal") {
        Some(literal) => ctx.node_text(literal).trim().to_string(),
        None => key_name(ctx.node_text(node)),
    }
}

/// A block attribute; object values contribute their elements as children.
fn hcl_attribute_node(attribute: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let members = named(attribute);
    let name_node = members
        .iter()
        .find(|member| member.kind() == "identifier")?;
    let name = ctx.node_text(*name_node).trim().to_string();
    if name.is_empty() {
        return None;
    }
    let expression = members
        .iter()
        .rev()
        .find(|member| member.kind() == "expression")
        .copied();
    let mut children = Vec::new();
    let signature = match expression {
        Some(value) => {
            let rendered = hcl_value(value, ctx, &mut children);
            ExtractCtx::normalize_sig(&format!("{name} = {rendered}"))
        }
        None => name.clone(),
    };
    let (start, end) = ctx.line_span(attribute);
    Some(OutlineNode::new(NodeKind::Key, name, signature, true, start, end).with_children(children))
}

/// Render an HCL expression, expanding object elements into child nodes.
fn hcl_value(
    expression: Node<'_>,
    ctx: &ExtractCtx<'_>,
    children: &mut Vec<OutlineNode>,
) -> String {
    let value = if expression.kind() == "expression" {
        child_of_kind(expression, "collection_value")
            .or_else(|| child_of_kind(expression, "literal_value"))
            .or_else(|| child_of_kind(expression, "template_expr"))
            .unwrap_or(expression)
    } else {
        expression
    };
    match value.kind() {
        "collection_value" => match child_of_kind(value, "object") {
            Some(object) => {
                hcl_object_entries(object, ctx, children);
                "{".to_string()
            }
            None => "[".to_string(),
        },
        _ => inline_or_preview(ctx.node_text(value)),
    }
}

fn hcl_object_entries(object: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for element in named(object) {
        if element.kind() != "object_elem" {
            continue;
        }
        let (Some(key), Some(value)) = (
            element.child_by_field_name("key"),
            element.child_by_field_name("val"),
        ) else {
            continue;
        };
        let name = key_name(ctx.node_text(key));
        if name.is_empty() {
            continue;
        }
        let mut children = Vec::new();
        let rendered = hcl_value(value, ctx, &mut children);
        let signature = ExtractCtx::normalize_sig(&format!("{name} = {rendered}"));
        let (start, end) = ctx.line_span(element);
        out.push(
            OutlineNode::new(NodeKind::Key, name, signature, true, start, end)
                .with_children(children),
        );
    }
}

// ---------------------------------------------------------------- Nix

fn nix_document(root: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let expression = root.child_by_field_name("expression").unwrap_or(root);
    nix_scope(expression, ctx, out);
}

/// Unwrap top-level function and let wrappers, emitting every enclosing binding set.
fn nix_scope(expression: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    match expression.kind() {
        "function_expression" => {
            if let Some(body) = expression.child_by_field_name("body") {
                nix_scope(body, ctx, out);
            }
        }
        "let_expression" => {
            if let Some(set) = child_of_kind(expression, "binding_set") {
                nix_bindings(set, ctx, out);
            }
            if let Some(body) = expression.child_by_field_name("body") {
                nix_scope(body, ctx, out);
            }
        }
        "attrset_expression" | "rec_attrset_expression" => {
            if let Some(set) = child_of_kind(expression, "binding_set") {
                nix_bindings(set, ctx, out);
            }
        }
        _ => {}
    }
}

fn nix_bindings(bindings: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for child in named(bindings) {
        if child.kind() == "binding"
            && let Some(node) = nix_binding_node(child, ctx)
        {
            out.push(node);
        }
    }
}

fn nix_binding_node(binding: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let attrpath = binding.child_by_field_name("attrpath")?;
    let name = nix_attrpath_name(attrpath, ctx);
    if name.is_empty() {
        return None;
    }
    let value = binding.child_by_field_name("expression");
    let kind = if value.is_some_and(|node| node.kind() == "function_expression") {
        NodeKind::Fn
    } else {
        NodeKind::Key
    };
    let mut children = Vec::new();
    if let Some(value_node) = value {
        nix_value_children(value_node, ctx, &mut children);
    }
    let signature = ctx
        .first_line(binding)
        .trim_end_matches(';')
        .trim()
        .to_string();
    let (start, end) = ctx.line_span(binding);
    Some(OutlineNode::new(kind, name, signature, true, start, end).with_children(children))
}

/// Attrset bindings below a value, following a function body to its attrset.
fn nix_value_children(value: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    match value.kind() {
        "attrset_expression" | "rec_attrset_expression" => {
            if let Some(set) = child_of_kind(value, "binding_set") {
                nix_bindings(set, ctx, out);
            }
        }
        "function_expression" => {
            if let Some(body) = value.child_by_field_name("body") {
                nix_value_children(body, ctx, out);
            }
        }
        _ => {}
    }
}

/// Dotted attrpath with quoted components unquoted.
fn nix_attrpath_name(attrpath: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    named(attrpath)
        .into_iter()
        .map(|attr| nix_attr_name(attr, ctx))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(".")
}

fn nix_attr_name(attr: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    if attr.kind() == "string_expression" {
        key_name(ctx.node_text(attr))
    } else {
        ctx.node_text(attr).trim().to_string()
    }
}

// ---------------------------------------------------------------- INI

fn ini_document(root: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for child in named(root) {
        match child.kind() {
            "section" => {
                if let Some(node) = ini_section(child, ctx) {
                    out.push(node);
                }
            }
            "setting" => {
                if let Some(node) = ini_setting(child, ctx) {
                    out.push(node);
                }
            }
            _ => {}
        }
    }
}

/// A section header; its span covers the whole section body.
fn ini_section(section: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = ini_section_name(section, ctx)?;
    let mut children = Vec::new();
    for child in named(section) {
        if child.kind() == "setting"
            && let Some(node) = ini_setting(child, ctx)
        {
            children.push(node);
        }
    }
    let (start, end) = ctx.line_span(section);
    let signature = format!("[{name}]");
    Some(
        OutlineNode::new(NodeKind::Heading, name, signature, true, start, end)
            .with_children(children),
    )
}

fn ini_section_name(section: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let header = child_of_kind(section, "section_name")?;
    let name = match child_of_kind(header, "text") {
        Some(text) => ctx.node_text(text).trim().to_string(),
        None => ctx
            .node_text(header)
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim()
            .to_string(),
    };
    (!name.is_empty()).then_some(name)
}

fn ini_setting(setting: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name_node = child_of_kind(setting, "setting_name")?;
    let name = ctx.node_text(name_node).trim().to_string();
    if name.is_empty() {
        return None;
    }
    let value = child_of_kind(setting, "setting_value")
        .map(|node| ctx.node_text(node).trim())
        .unwrap_or("");
    let signature = if value.is_empty() {
        name.clone()
    } else {
        format!("{name} = {value}")
    };
    let (start, end) = ctx.line_span(setting);
    Some(OutlineNode::new(
        NodeKind::Key,
        name,
        ExtractCtx::normalize_sig(&signature),
        true,
        start,
        end,
    ))
}

// ---------------------------------------------------------------- KDL

fn kdl_document(root: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    kdl_nodes(named(root), ctx, out);
}

fn kdl_nodes(nodes: Vec<Node<'_>>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for child in nodes {
        if child.kind() == "node"
            && let Some(node) = kdl_node(child, ctx)
        {
            out.push(node);
        }
    }
}

fn kdl_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = named(node)
        .into_iter()
        .find(|child| child.kind() == "identifier")
        .map(|child| ctx.node_text(child).trim().to_string())?;
    if name.is_empty() {
        return None;
    }
    let signature = ctx.first_line(node);
    let mut children = Vec::new();
    if let Some(children_node) = node.child_by_field_name("children") {
        kdl_nodes(named(children_node), ctx, &mut children);
    }
    let (start, end) = ctx.line_span(node);
    Some(OutlineNode::new(NodeKind::Key, name, signature, true, start, end).with_children(children))
}

// ---------------------------------------------------------------- JSON5

fn json5_document(root: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for child in named(root) {
        match child.kind() {
            "object" => json5_object(child, ctx, out),
            "array" => json5_entries(child, ctx, out),
            _ => {}
        }
    }
}

fn json5_object(object: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for member in named(object) {
        if member.kind() == "member"
            && let Some(node) = json5_member_node(member, ctx)
        {
            out.push(node);
        }
    }
}

fn json5_member_node(member: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let key = member.child_by_field_name("name")?;
    let name = json5_key_name(key, ctx);
    if name.is_empty() {
        return None;
    }
    let value = member.child_by_field_name("value");
    let mut children = Vec::new();
    let rendered = match value {
        Some(value_node) => match value_node.kind() {
            "object" => {
                json5_object(value_node, ctx, &mut children);
                "{".to_string()
            }
            "array" => {
                json5_entries(value_node, ctx, &mut children);
                "[".to_string()
            }
            _ => preview(ctx.node_text(value_node)),
        },
        None => String::new(),
    };
    let key_text = ctx.node_text(key).trim();
    let signature = if rendered.is_empty() {
        key_text.to_string()
    } else {
        ExtractCtx::normalize_sig(&format!("{key_text}: {rendered}"))
    };
    let (start, end) = ctx.line_span(member);
    Some(OutlineNode::new(NodeKind::Key, name, signature, true, start, end).with_children(children))
}

fn json5_entries(array: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for value in named(array) {
        match value.kind() {
            "object" => json5_entry(value, ctx, out),
            "array" => json5_entries(value, ctx, out),
            _ => {}
        }
    }
}

/// One object inside an array, labelled by its id/name member when present.
fn json5_entry(object: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let members: Vec<Node<'_>> = named(object)
        .into_iter()
        .filter(|member| member.kind() == "member")
        .collect();
    let Some((identity, key_text, value_text)) = json5_identity(&members, ctx) else {
        for member in members {
            if let Some(node) = json5_member_node(member, ctx) {
                out.push(node);
            }
        }
        return;
    };
    let mut children = Vec::new();
    for (index, member) in members.iter().enumerate() {
        if index == identity {
            continue;
        }
        if let Some(node) = json5_member_node(*member, ctx) {
            children.push(node);
        }
    }
    let name = preview(strip_quotes(&value_text));
    let signature = ExtractCtx::normalize_sig(&format!("{key_text}: {value_text}"));
    let (start, end) = ctx.line_span(object);
    out.push(
        OutlineNode::new(NodeKind::Key, name, signature, true, start, end).with_children(children),
    );
}

/// Member index, key source, and value source of the first scalar id/name member.
fn json5_identity(members: &[Node<'_>], ctx: &ExtractCtx<'_>) -> Option<(usize, String, String)> {
    members.iter().enumerate().find_map(|(index, member)| {
        let key = member.child_by_field_name("name")?;
        let name = json5_key_name(key, ctx);
        if name != "id" && name != "name" {
            return None;
        }
        let value = member.child_by_field_name("value")?;
        if matches!(value.kind(), "object" | "array") {
            return None;
        }
        let rendered = ctx.node_text(value).trim().to_string();
        (!preview(strip_quotes(&rendered)).is_empty()).then_some((
            index,
            ctx.node_text(key).trim().to_string(),
            rendered,
        ))
    })
}

fn json5_key_name(key: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    let raw = ctx.node_text(key).trim();
    if key.kind() == "string" {
        key_name(raw)
    } else {
        raw.to_string()
    }
}

// ---------------------------------------------------------------- RON

fn ron_document(root: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for child in named(root) {
        match child.kind() {
            "struct" => {
                if let Some(node) = ron_struct_node(child, ctx, None) {
                    out.push(node);
                }
            }
            "map" => ron_map_entries(child, ctx, out),
            "enum_variant" => out.push(ron_leaf(child, ctx)),
            _ => {}
        }
    }
}

fn ron_leaf(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let name = key_name(ctx.node_text(node));
    let signature = inline_or_preview(ctx.node_text(node));
    let (start, end) = ctx.line_span(node);
    OutlineNode::new(NodeKind::Key, name, signature, true, start, end)
}

/// A named struct; an explicit label overrides the declared struct name for array entries.
fn ron_struct_node(
    node: Node<'_>,
    ctx: &ExtractCtx<'_>,
    label: Option<String>,
) -> Option<OutlineNode> {
    let struct_name = child_of_kind(node, "struct_name")
        .map(|name| ctx.node_text(name).trim().to_string())
        .unwrap_or_default();
    let name = label.unwrap_or(struct_name);
    if name.is_empty() {
        return None;
    }
    let children = ron_struct_entries(node, ctx);
    let signature = ctx.first_line(node);
    let (start, end) = ctx.line_span(node);
    Some(
        OutlineNode::new(NodeKind::Struct, name, signature, true, start, end)
            .with_children(children),
    )
}

fn ron_struct_entries(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    named(node)
        .into_iter()
        .filter(|child| child.kind() == "struct_entry")
        .filter_map(|entry| ron_entry_node(entry, ctx))
        .collect()
}

fn ron_entry_node(entry: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let (key, value) = ron_entry_parts(entry)?;
    let name = ron_key_name(key, ctx);
    if name.is_empty() {
        return None;
    }
    ron_member_node(entry, &name, value, ctx)
}

fn ron_map_entries(map: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for entry in named(map) {
        if entry.kind() != "map_entry" {
            continue;
        }
        let Some((key, value)) = ron_entry_parts(entry) else {
            continue;
        };
        let name = ron_key_name(key, ctx);
        if let Some(node) = ron_member_node(entry, &name, value, ctx) {
            out.push(node);
        }
    }
}

/// Shared field/map-entry builder: a struct value becomes a nested struct node.
fn ron_member_node(
    entry: Node<'_>,
    name: &str,
    value: Node<'_>,
    ctx: &ExtractCtx<'_>,
) -> Option<OutlineNode> {
    if name.is_empty() {
        return None;
    }
    let rendered = ron_value_preview(value, ctx);
    let kind = if ron_struct_has_entries(value) {
        NodeKind::Struct
    } else {
        NodeKind::Key
    };
    let mut children = Vec::new();
    ron_value_children(value, ctx, &mut children);
    let signature = ExtractCtx::normalize_sig(&format!("{name}: {rendered}"));
    let (start, end) = ctx.line_span(entry);
    Some(
        OutlineNode::new(kind, name.to_string(), signature, true, start, end)
            .with_children(children),
    )
}

fn ron_entry_parts(entry: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    let members = named(entry);
    if members.len() < 2 {
        return None;
    }
    Some((*members.first()?, *members.last()?))
}

fn ron_key_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    let raw = ctx.node_text(node).trim();
    if node.kind() == "string" {
        key_name(raw)
    } else {
        raw.to_string()
    }
}

fn ron_value_preview(value: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    match value.kind() {
        "struct" => {
            if ron_struct_has_entries(value) {
                let name = child_of_kind(value, "struct_name")
                    .map(|node| ctx.node_text(node).trim().to_string())
                    .unwrap_or_default();
                format!("{name}(")
            } else {
                inline_or_preview(ctx.node_text(value))
            }
        }
        "map" | "array" | "tuple" => inline_or_preview(ctx.node_text(value)),
        _ => inline_or_preview(ctx.node_text(value)),
    }
}

fn ron_value_children(value: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    match value.kind() {
        "struct" => out.extend(ron_struct_entries(value, ctx)),
        "map" => ron_map_entries(value, ctx, out),
        "array" => ron_array_items(value, ctx, out),
        _ => {}
    }
}

fn ron_struct_has_entries(node: Node<'_>) -> bool {
    named(node)
        .into_iter()
        .any(|child| child.kind() == "struct_entry")
}

fn ron_array_items(array: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for item in named(array) {
        match item.kind() {
            "struct" => {
                if let Some(node) = ron_array_struct(item, ctx) {
                    out.push(node);
                }
            }
            "map" => ron_map_entries(item, ctx, out),
            "array" => ron_array_items(item, ctx, out),
            _ => {}
        }
    }
}

/// An array element struct, labelled by its id/name member when it has one.
fn ron_array_struct(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let entries: Vec<Node<'_>> = named(node)
        .into_iter()
        .filter(|child| child.kind() == "struct_entry")
        .collect();
    let identity = entries.iter().enumerate().find_map(|(index, entry)| {
        let (key, value) = ron_entry_parts(*entry)?;
        let name = ron_key_name(key, ctx);
        if name != "id" && name != "name" {
            return None;
        }
        if matches!(value.kind(), "struct" | "map" | "array") {
            return None;
        }
        let label = preview(strip_quotes(ctx.node_text(value)));
        (!label.is_empty()).then_some((index, label))
    });
    let (name, skip) = match identity {
        Some((index, label)) => (label, Some(index)),
        None => (
            child_of_kind(node, "struct_name")
                .map(|name| ctx.node_text(name).trim().to_string())
                .unwrap_or_default(),
            None,
        ),
    };
    if name.is_empty() {
        return None;
    }
    let mut children = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if Some(index) == skip {
            continue;
        }
        if let Some(child) = ron_entry_node(*entry, ctx) {
            children.push(child);
        }
    }
    let signature = ctx.first_line(node);
    let (start, end) = ctx.line_span(node);
    Some(
        OutlineNode::new(NodeKind::Struct, name, signature, true, start, end)
            .with_children(children),
    )
}
