//! Java structural extractor.

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

/// Annotations live inside the `modifiers` node, so only doc comments attach as siblings.
const ATTR_KINDS: &[&str] = &[];

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    walk(tree.root_node(), ctx, false, &mut out);
    out
}

/// Walk a declaration container; `default_public` covers implicit interface/annotation visibility.
fn walk(container: Node<'_>, ctx: &ExtractCtx<'_>, default_public: bool, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    for child in container.children(&mut cursor) {
        collect_item(child, ctx, default_public, out);
    }
}

fn collect_item(node: Node<'_>, ctx: &ExtractCtx<'_>, default_public: bool, out: &mut Vec<OutlineNode>) {
    match node.kind() {
        "class_declaration" | "interface_declaration" | "enum_declaration" | "record_declaration"
        | "annotation_type_declaration" => {
            if let Some(n) = type_node(node, ctx) {
                out.push(n);
            }
        }
        "method_declaration" | "constructor_declaration" | "compact_constructor_declaration"
        | "annotation_type_element_declaration" => {
            if let Some(name) = ctx.field_text(node, "name") {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let public = visibility(node, ctx).unwrap_or(default_public);
                let sig = ctx.header_before(node, node.child_by_field_name("body"));
                out.push(OutlineNode::new(NodeKind::Method, name, sig, public, s, e));
            }
        }
        "field_declaration" => {
            if ctx.include_fields {
                let public = visibility(node, ctx).unwrap_or(default_public);
                push_fields(node, public, ctx, out);
            }
        }
        "enum_constant" => {
            if !ctx.include_fields {
                return;
            }
            if let Some(name) = ctx.field_text(node, "name") {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let sig = ctx.header_before(node, None);
                out.push(OutlineNode::new(NodeKind::Field, name, sig, true, s, e));
            }
        }
        "enum_body_declarations" => walk(node, ctx, default_public, out),
        _ => {}
    }
}

fn type_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = ctx.field_text(node, "name")?;
    let kind = match node.kind() {
        "interface_declaration" | "annotation_type_declaration" => NodeKind::Interface,
        "enum_declaration" => NodeKind::Enum,
        _ => NodeKind::Class,
    };
    let body = node.child_by_field_name("body");
    let public = visibility(node, ctx).unwrap_or(false);
    let mut children = Vec::new();
    if let Some(body) = body {
        walk(body, ctx, kind == NodeKind::Interface, &mut children);
    }
    let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
    let sig = ctx.header_before(node, body);
    Some(OutlineNode::new(kind, name, sig, public, s, e).with_children(children))
}

/// Accessibility from the `modifiers` node; `None` when only non-access modifiers are present.
fn visibility(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<bool> {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() != "modifiers" {
            continue;
        }
        let mut is_protected = false;
        let mut is_private = false;
        for token in ctx.node_text(child).split_whitespace() {
            match token {
                "public" => return Some(true),
                "protected" => is_protected = true,
                "private" => is_private = true,
                _ => {}
            }
        }
        if is_private {
            return Some(false);
        }
        if is_protected {
            return Some(true);
        }
        return None;
    }
    None
}

/// Fields keep their declarator spans: a shared declaration's doc comment and annotations
/// document the declaration as a whole, so attaching them to every declarator would make
/// the slices overlap.
fn push_fields(node: Node<'_>, public: bool, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let sig = ctx.header_before(node, None);
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        if cursor.field_name() == Some("declarator") {
            let declarator = cursor.node();
            if let Some(name) = declarator.child_by_field_name("name").map(|n| ctx.node_text(n)) {
                let (s, e) = ctx.line_span(declarator);
                out.push(OutlineNode::new(NodeKind::Field, name, sig.clone(), public, s, e));
            }
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}
