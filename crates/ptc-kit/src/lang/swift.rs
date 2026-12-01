//! Swift structural extractor.

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

/// Swift `@attributes` live inside the `modifiers` node, so only doc comments attach as siblings.
const ATTR_KINDS: &[&str] = &[];

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    walk(tree.root_node(), ctx, false, false, &mut out);
    out
}

/// Walk a declaration container; `in_type`/`in_protocol` control member kind and default visibility.
fn walk(
    container: Node<'_>,
    ctx: &ExtractCtx<'_>,
    in_type: bool,
    in_protocol: bool,
    out: &mut Vec<OutlineNode>,
) {
    let mut cursor = container.walk();
    for child in container.children(&mut cursor) {
        collect_item(child, ctx, in_type, in_protocol, out);
    }
}

fn collect_item(
    node: Node<'_>,
    ctx: &ExtractCtx<'_>,
    in_type: bool,
    in_protocol: bool,
    out: &mut Vec<OutlineNode>,
) {
    match node.kind() {
        "class_declaration" => {
            if let Some(n) = type_node(node, ctx, in_protocol) {
                out.push(n);
            }
        }
        "protocol_declaration" => {
            if let Some(n) = protocol_node(node, ctx) {
                out.push(n);
            }
        }
        "function_declaration" | "protocol_function_declaration" => {
            if let Some(name) = ctx.field_text(node, "name") {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let public = visibility(node, ctx).unwrap_or(in_protocol);
                let kind = if in_type || in_protocol {
                    NodeKind::Method
                } else {
                    NodeKind::Fn
                };
                out.push(OutlineNode::new(kind, name, signature(node, ctx), public, s, e));
            }
        }
        "init_declaration" | "deinit_declaration" => {
            let name = if node.kind() == "deinit_declaration" {
                "deinit"
            } else {
                "init"
            };
            let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
            let public = visibility(node, ctx).unwrap_or(in_protocol);
            out.push(OutlineNode::new(NodeKind::Method, name, signature(node, ctx), public, s, e));
        }
        "subscript_declaration" => {
            let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
            let public = visibility(node, ctx).unwrap_or(in_protocol);
            out.push(OutlineNode::new(NodeKind::Method, "subscript", signature(node, ctx), public, s, e));
        }
        "typealias_declaration" => {
            if let Some(name) = ctx.field_text(node, "name") {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let public = visibility(node, ctx).unwrap_or(in_protocol);
                out.push(OutlineNode::new(NodeKind::Type, name, ctx.first_line(node), public, s, e));
            }
        }
        "property_declaration" | "protocol_property_declaration" => {
            if !ctx.include_fields {
                return;
            }
            if let Some(name) = property_name(node, ctx) {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let public = visibility(node, ctx).unwrap_or(in_protocol);
                out.push(OutlineNode::new(NodeKind::Field, name, ctx.first_line(node), public, s, e));
            }
        }
        "enum_entry" => {
            if !ctx.include_fields {
                return;
            }
            if let Some(name) = ctx.field_text(node, "name") {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                out.push(OutlineNode::new(NodeKind::Field, name, ctx.first_line(node), true, s, e));
            }
        }
        _ => {}
    }
}

fn type_node(node: Node<'_>, ctx: &ExtractCtx<'_>, in_protocol: bool) -> Option<OutlineNode> {
    let name = ctx.field_text(node, "name")?;
    let keyword = ctx.field_text(node, "declaration_kind").unwrap_or("class");
    let kind = match keyword {
        "struct" => NodeKind::Struct,
        "enum" => NodeKind::Enum,
        "extension" => NodeKind::Impl,
        // `class` and `actor` have no distinct OutlineNode kind.
        _ => NodeKind::Class,
    };
    let body = node.child_by_field_name("body");
    let mut children = Vec::new();
    if let Some(body) = body {
        walk(body, ctx, true, in_protocol, &mut children);
    }
    let public = visibility(node, ctx).unwrap_or(false);
    let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
    let sig = ctx.header_before(node, body);
    Some(OutlineNode::new(kind, name, sig, public, s, e).with_children(children))
}

fn protocol_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = ctx.field_text(node, "name")?;
    let body = node.child_by_field_name("body");
    let public = visibility(node, ctx).unwrap_or(false);
    let mut children = Vec::new();
    if let Some(body) = body {
        walk(body, ctx, true, true, &mut children);
    }
    let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
    let sig = ctx.header_before(node, body);
    Some(OutlineNode::new(NodeKind::Trait, name, sig, public, s, e).with_children(children))
}

fn signature(node: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    if let Some(body) = node.child_by_field_name("body") {
        return ctx.header_before(node, Some(body));
    }
    if let Some(accessor) = first_child_of_kind(node, "computed_property") {
        return ctx.header_before(node, Some(accessor));
    }
    ctx.header_before(node, None)
}

fn property_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let pattern = node.child_by_field_name("name")?;
    if let Some(bound) = pattern.child_by_field_name("bound_identifier") {
        return Some(ctx.node_text(bound).to_string());
    }
    (pattern.kind() == "simple_identifier").then(|| ctx.node_text(pattern).to_string())
}

/// Accessibility from the first `visibility_modifier`; `None` means the internal default.
fn visibility(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<bool> {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() != "modifiers" {
            continue;
        }
        let mut inner = child.walk();
        for modifier in child.children(&mut inner) {
            if modifier.kind() == "visibility_modifier" {
                let text = ctx.node_text(modifier);
                return Some(text.starts_with("public") || text.starts_with("open"));
            }
        }
    }
    None
}

fn first_child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|child| child.kind() == kind)
}
