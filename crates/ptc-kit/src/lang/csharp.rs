//! C# structural extractor.

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

/// Attributes usually sit inside the declaration; some positions keep the list as a sibling.
const ATTR_KINDS: &[&str] = &["attribute_list"];

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    collect(tree.root_node(), ctx, false, &mut out);
    out
}

/// Walk a declaration container; `default_public` covers implicit interface visibility.
fn collect(container: Node<'_>, ctx: &ExtractCtx<'_>, default_public: bool, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        let child = cursor.node();
        if child.kind() == "file_scoped_namespace_declaration" {
            file_scoped_namespace(child, ctx, out);
            break;
        }
        collect_item(child, ctx, default_public, out);
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

fn collect_item(node: Node<'_>, ctx: &ExtractCtx<'_>, default_public: bool, out: &mut Vec<OutlineNode>) {
    match node.kind() {
        "namespace_declaration" => {
            if let Some(name) = ctx.field_text(node, "name") {
                let body = node.child_by_field_name("body");
                let mut children = Vec::new();
                if let Some(body) = body {
                    collect(body, ctx, false, &mut children);
                }
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let sig = ctx.header_before(node, body);
                out.push(OutlineNode::new(NodeKind::Module, name, sig, true, s, e).with_children(children));
            }
        }
        "class_declaration" | "struct_declaration" | "record_declaration" | "interface_declaration"
        | "enum_declaration" => {
            if let Some(n) = type_node(node, ctx) {
                out.push(n);
            }
        }
        "delegate_declaration" => {
            if let Some(name) = ctx.field_text(node, "name") {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let public = accessibility(node, ctx).unwrap_or(default_public);
                let sig = ctx.header_before(node, None);
                out.push(OutlineNode::new(NodeKind::Type, name, sig, public, s, e));
            }
        }
        "method_declaration" | "constructor_declaration" | "destructor_declaration" => {
            if let Some(name) = method_name(node, ctx) {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let public = accessibility(node, ctx).unwrap_or(default_public);
                let sig = ctx.header_before(node, node.child_by_field_name("body"));
                out.push(OutlineNode::new(NodeKind::Method, name, sig, public, s, e));
            }
        }
        "property_declaration" => {
            let public = accessibility(node, ctx).unwrap_or(default_public);
            if !ctx.include_fields && !public {
                return;
            }
            if let Some(name) = ctx.field_text(node, "name") {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let sig = ctx.header_before(node, node.child_by_field_name("accessors"));
                out.push(OutlineNode::new(NodeKind::Field, name, sig, public, s, e));
            }
        }
        "field_declaration" => {
            if ctx.include_fields {
                let public = accessibility(node, ctx).unwrap_or(default_public);
                push_fields(node, public, ctx, out);
            }
        }
        "enum_member_declaration" => {
            if !ctx.include_fields {
                return;
            }
            if let Some(name) = ctx.field_text(node, "name") {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let sig = ctx.header_before(node, None);
                out.push(OutlineNode::new(NodeKind::Field, name, sig, true, s, e));
            }
        }
        _ => {}
    }
}

/// A file-scoped namespace owns every declaration that follows it in the compilation unit.
fn file_scoped_namespace(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let Some(name) = ctx.field_text(node, "name") else {
        return;
    };
    let (start, _) = ctx.decl_span(node, ATTR_KINDS, false);
    let mut children = Vec::new();
    let mut sibling = node.next_sibling();
    while let Some(next) = sibling {
        collect_item(next, ctx, false, &mut children);
        sibling = next.next_sibling();
    }
    let end = children.last().map_or(start, |child| child.end_line.max(start));
    let sig = ctx.header_before(node, None);
    out.push(OutlineNode::new(NodeKind::Module, name, sig, true, start, end).with_children(children));
}

fn type_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = ctx.field_text(node, "name")?;
    let kind = type_kind(node);
    let body = node.child_by_field_name("body");
    let public = accessibility(node, ctx).unwrap_or(false);
    let mut children = Vec::new();
    if let Some(body) = body {
        collect(body, ctx, kind == NodeKind::Interface, &mut children);
    }
    let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
    let sig = ctx.header_before(node, body);
    Some(OutlineNode::new(kind, name, sig, public, s, e).with_children(children))
}

fn type_kind(node: Node<'_>) -> NodeKind {
    match node.kind() {
        "struct_declaration" => NodeKind::Struct,
        "interface_declaration" => NodeKind::Interface,
        "enum_declaration" => NodeKind::Enum,
        "record_declaration" if has_child(node, "struct") => NodeKind::Struct,
        _ => NodeKind::Class,
    }
}

fn method_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let name = ctx.field_text(node, "name")?;
    if node.kind() == "destructor_declaration" && ctx.node_text(node).trim_start().starts_with('~') {
        return Some(format!("~{name}"));
    }
    Some(name.to_string())
}

/// Accessibility from `modifier` children; `None` when unspecified (default internal/private).
fn accessibility(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<bool> {
    let mut is_public = false;
    let mut is_protected = false;
    let mut is_private = false;
    let mut is_internal = false;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() != "modifier" {
            continue;
        }
        match ctx.node_text(child).trim() {
            "public" => is_public = true,
            "protected" => is_protected = true,
            "private" => is_private = true,
            "internal" => is_internal = true,
            _ => {}
        }
    }
    if is_public {
        Some(true)
    } else if is_private {
        Some(false)
    } else if is_protected {
        Some(true)
    } else if is_internal {
        Some(false)
    } else {
        None
    }
}

/// Fields keep their declarator spans: a shared declaration's doc comment and attributes
/// document the declaration as a whole, so attaching them to every declarator would make
/// the slices overlap.
fn push_fields(node: Node<'_>, public: bool, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let sig = ctx.header_before(node, None);
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() != "variable_declaration" {
            continue;
        }
        let mut inner = child.walk();
        for declarator in child.children(&mut inner) {
            if declarator.kind() != "variable_declarator" {
                continue;
            }
            if let Some(name) = declarator.child_by_field_name("name").map(|n| ctx.node_text(n)) {
                let (s, e) = ctx.line_span(declarator);
                out.push(OutlineNode::new(NodeKind::Field, name, sig.clone(), public, s, e));
            }
        }
    }
}

fn has_child(node: Node<'_>, kind: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| child.kind() == kind)
}
