//! Rust structural extractor (reference implementation for tree-sitter extractors).

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

/// Attributes are siblings of the item they annotate in the Rust grammar.
const ATTR_KINDS: &[&str] = &["attribute_item"];

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    walk_items(tree.root_node(), ctx, false, &mut out);
    out
}

fn walk_items(container: Node<'_>, ctx: &ExtractCtx<'_>, in_impl_or_trait: bool, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    for child in container.children(&mut cursor) {
        if let Some(node) = extract_item(child, ctx, in_impl_or_trait) {
            out.push(node);
        }
    }
}

fn is_pub(node: Node<'_>) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|c| c.kind() == "visibility_modifier")
}

fn extract_item(node: Node<'_>, ctx: &ExtractCtx<'_>, in_impl_or_trait: bool) -> Option<OutlineNode> {
    let (start_line, end_line) = ctx.decl_span(node, ATTR_KINDS, false);
    let public = is_pub(node);

    match node.kind() {
        "function_item" | "function_signature_item" => {
            let name = ctx.field_text(node, "name")?.to_string();
            let body = node.child_by_field_name("body");
            let sig = ctx.header_before(node, body);
            let kind = if in_impl_or_trait {
                NodeKind::Method
            } else {
                NodeKind::Fn
            };
            Some(OutlineNode::new(kind, name, sig, public, start_line, end_line))
        }
        "struct_item" => {
            let name = ctx.field_text(node, "name")?.to_string();
            let body = node.child_by_field_name("body");
            let sig = ctx.header_before(node, body);
            let mut children = Vec::new();
            if ctx.include_fields
                && let Some(body_node) = body
            {
                extract_struct_fields(body_node, ctx, &mut children);
            }
            Some(OutlineNode::new(NodeKind::Struct, name, sig, public, start_line, end_line).with_children(children))
        }
        "enum_item" => {
            let name = ctx.field_text(node, "name")?.to_string();
            let body = node.child_by_field_name("body");
            let sig = ctx.header_before(node, body);
            let mut children = Vec::new();
            if ctx.include_fields
                && let Some(body_node) = body
            {
                extract_enum_variants(body_node, ctx, &mut children);
            }
            Some(OutlineNode::new(NodeKind::Enum, name, sig, public, start_line, end_line).with_children(children))
        }
        "trait_item" => {
            let name = ctx.field_text(node, "name")?.to_string();
            let body = node.child_by_field_name("body");
            let sig = ctx.header_before(node, body);
            let mut children = Vec::new();
            if let Some(body_node) = body {
                walk_items(body_node, ctx, true, &mut children);
            }
            Some(OutlineNode::new(NodeKind::Trait, name, sig, public, start_line, end_line).with_children(children))
        }
        "impl_item" => {
            let body = node.child_by_field_name("body");
            let sig = ctx.header_before(node, body);
            let ty = ctx.field_text(node, "type").unwrap_or("impl");
            let name = simplify_type_name(ty);
            let mut children = Vec::new();
            if let Some(body_node) = body {
                walk_items(body_node, ctx, true, &mut children);
            }
            // Trait impls are effectively part of the type's public surface.
            let is_trait_impl = node.child_by_field_name("trait").is_some();
            Some(OutlineNode::new(NodeKind::Impl, name, sig, is_trait_impl, start_line, end_line).with_children(children))
        }
        "mod_item" => {
            let name = ctx.field_text(node, "name")?.to_string();
            let body = node.child_by_field_name("body");
            let sig = ctx.header_before(node, body);
            let mut children = Vec::new();
            if let Some(body_node) = body {
                walk_items(body_node, ctx, false, &mut children);
            }
            Some(OutlineNode::new(NodeKind::Module, name, sig, public, start_line, end_line).with_children(children))
        }
        "type_item" => {
            let name = ctx.field_text(node, "name")?.to_string();
            let sig = ctx.first_line(node);
            Some(OutlineNode::new(NodeKind::Type, name, sig, public, start_line, end_line))
        }
        "const_item" | "static_item" => {
            let name = ctx.field_text(node, "name")?.to_string();
            let sig = ctx.first_line(node);
            Some(OutlineNode::new(NodeKind::Const, name, sig, public, start_line, end_line))
        }
        "macro_definition" => {
            let name = ctx.field_text(node, "name")?.to_string();
            let sig = format!("macro_rules! {name}");
            Some(OutlineNode::new(NodeKind::Macro, name, sig, true, start_line, end_line))
        }
        _ => None,
    }
}

fn simplify_type_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let base = trimmed.split('<').next().unwrap_or(trimmed).trim();
    base.rsplit("::").next().unwrap_or(base).trim().to_string()
}

fn extract_struct_fields(body: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        if child.kind() == "field_declaration"
            && let Some(name) = ctx.field_text(child, "name")
        {
            let (s, e) = ctx.decl_span(child, ATTR_KINDS, false);
            let sig = ctx.first_line(child).trim_end_matches(',').to_string();
            out.push(OutlineNode::new(NodeKind::Field, name, sig, is_pub(child), s, e));
        }
    }
}

fn extract_enum_variants(body: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        if child.kind() == "enum_variant"
            && let Some(name) = ctx.field_text(child, "name")
        {
            let (s, e) = ctx.decl_span(child, ATTR_KINDS, false);
            let sig = ctx.first_line(child).trim_end_matches(',').to_string();
            out.push(OutlineNode::new(NodeKind::Field, name, sig, true, s, e));
        }
    }
}
