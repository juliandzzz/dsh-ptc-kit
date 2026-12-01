//! Go structural extractor.
//!
//! Methods are named `Receiver.Method` (e.g. `Server.ServeHTTP`): Go has no nesting to
//! derive a qualified name from, and this keeps both `Server.ServeHTTP` and `ServeHTTP`
//! symbol queries resolving (the latter through suffix matching).

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

/// Go has no attribute/decorator nodes.
const ATTR_KINDS: &[&str] = &[];
/// Go documents declarations with the contiguous `//` lines above them.
const LINE_COMMENT_IS_DOC: bool = true;

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "function_declaration" => emit_function(child, ctx, &mut out),
            "method_declaration" => emit_method(child, ctx, &mut out),
            "type_declaration" => emit_types(child, ctx, &mut out),
            "const_declaration" | "var_declaration" => emit_bindings(child, ctx, &mut out),
            _ => {}
        }
    }
    out
}

fn emit_function(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let Some(name) = ctx.field_text(node, "name") else {
        return;
    };
    let (start_line, end_line) = ctx.decl_span(node, ATTR_KINDS, LINE_COMMENT_IS_DOC);
    let sig = ctx.header_before(node, node.child_by_field_name("body"));
    out.push(OutlineNode::new(
        NodeKind::Fn,
        name,
        sig,
        is_exported(name),
        start_line,
        end_line,
    ));
}

fn emit_method(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let Some(name) = ctx.field_text(node, "name") else {
        return;
    };
    let receiver = node
        .child_by_field_name("receiver")
        .and_then(|receiver| receiver_type(ctx, receiver));
    let display_name = match receiver {
        Some(receiver) => format!("{receiver}.{name}"),
        None => name.to_string(),
    };
    let (start_line, end_line) = ctx.decl_span(node, ATTR_KINDS, LINE_COMMENT_IS_DOC);
    let sig = ctx.header_before(node, node.child_by_field_name("body"));
    out.push(OutlineNode::new(
        NodeKind::Method,
        display_name,
        sig,
        is_exported(name),
        start_line,
        end_line,
    ));
}

fn emit_types(declaration: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let grouped = has_child_kind(declaration, "(");
    let mut cursor = declaration.walk();
    for spec in declaration.children(&mut cursor) {
        if !matches!(spec.kind(), "type_spec" | "type_alias") {
            continue;
        }
        let Some(name) = ctx.field_text(spec, "name") else {
            continue;
        };
        let type_node = spec.child_by_field_name("type");
        let (kind, children) = match type_node {
            Some(ty) if ty.kind() == "struct_type" => {
                let children = if ctx.include_fields {
                    struct_fields(ty, ctx)
                } else {
                    Vec::new()
                };
                (NodeKind::Struct, children)
            }
            Some(ty) if ty.kind() == "interface_type" => {
                (NodeKind::Interface, interface_members(ty, ctx))
            }
            _ => (NodeKind::Type, Vec::new()),
        };
        let sig = format!(
            "type {}",
            ctx.header_before(spec, type_node.and_then(type_body))
        );
        let (start_line, end_line) = spec_span(declaration, spec, grouped, ctx);
        out.push(
            OutlineNode::new(kind, name, sig, is_exported(name), start_line, end_line)
                .with_children(children),
        );
    }
}

fn emit_bindings(declaration: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let grouped = has_child_kind(declaration, "(");
    let mut cursor = declaration.walk();
    for spec in declaration.children(&mut cursor) {
        if !matches!(spec.kind(), "const_spec" | "var_spec") {
            continue;
        }
        let (start_line, end_line) = spec_span(declaration, spec, grouped, ctx);
        let sig = spec_signature(ctx, spec);
        let mut names_cursor = spec.walk();
        for name_node in spec.children_by_field_name("name", &mut names_cursor) {
            let name = ctx.node_text(name_node);
            out.push(OutlineNode::new(
                NodeKind::Const,
                name,
                sig.clone(),
                is_exported(name),
                start_line,
                end_line,
            ));
        }
    }
}

fn struct_fields(ty: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let Some(body) = type_body(ty) else {
        return out;
    };
    let mut cursor = body.walk();
    for field in body.children(&mut cursor) {
        if field.kind() != "field_declaration" {
            continue;
        }
        let sig = ctx.first_line(field);
        let (start_line, end_line) = ctx.decl_span(field, ATTR_KINDS, LINE_COMMENT_IS_DOC);
        let mut names_cursor = field.walk();
        let names: Vec<&str> = field
            .children_by_field_name("name", &mut names_cursor)
            .map(|name| ctx.node_text(name))
            .collect();
        if names.is_empty() {
            // Embedded field: its field name is the base type name.
            if let Some(type_node) = field.child_by_field_name("type") {
                let name = base_type_name(ctx.node_text(type_node));
                if !name.is_empty() {
                    out.push(OutlineNode::new(
                        NodeKind::Field,
                        name.clone(),
                        sig.clone(),
                        is_exported(&name),
                        start_line,
                        end_line,
                    ));
                }
            }
            continue;
        }
        for name in names {
            out.push(OutlineNode::new(
                NodeKind::Field,
                name,
                sig.clone(),
                is_exported(name),
                start_line,
                end_line,
            ));
        }
    }
    out
}

fn interface_members(ty: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let mut cursor = ty.walk();
    for child in ty.children(&mut cursor) {
        match child.kind() {
            "method_spec" => {
                let Some(name) = ctx.field_text(child, "name") else {
                    continue;
                };
                let (start_line, end_line) = ctx.decl_span(child, ATTR_KINDS, LINE_COMMENT_IS_DOC);
                out.push(OutlineNode::new(
                    NodeKind::Method,
                    name,
                    ctx.header_before(child, None),
                    is_exported(name),
                    start_line,
                    end_line,
                ));
            }
            "interface_type_name" if ctx.include_fields => {
                let raw = ctx.node_text(child);
                let name = base_type_name(raw);
                if name.is_empty() {
                    continue;
                }
                let (start_line, end_line) = ctx.decl_span(child, ATTR_KINDS, LINE_COMMENT_IS_DOC);
                out.push(OutlineNode::new(
                    NodeKind::Field,
                    name.clone(),
                    ExtractCtx::normalize_sig(raw),
                    is_exported(&name),
                    start_line,
                    end_line,
                ));
            }
            _ => {}
        }
    }
    out
}

/// Span for a spec of a `type`/`const`/`var` declaration.
///
/// A grouped declaration (`type ( ... )`) shares one doc comment across its specs, so each
/// spec keeps its own lines; a single-spec declaration owns the doc comment above it.
fn spec_span(declaration: Node<'_>, spec: Node<'_>, grouped: bool, ctx: &ExtractCtx<'_>) -> (usize, usize) {
    let (start_line, end_line) = ctx.line_span(spec);
    if grouped {
        return (start_line, end_line);
    }
    (ctx.decl_span(declaration, ATTR_KINDS, LINE_COMMENT_IS_DOC).0, end_line)
}

fn has_child_kind(node: Node<'_>, kind: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| child.kind() == kind)
}

/// Body node used to cut a type header: the struct field list or the first interface member.
fn type_body(ty: Node<'_>) -> Option<Node<'_>> {
    match ty.kind() {
        "struct_type" => {
            let mut cursor = ty.walk();
            ty.children(&mut cursor)
                .find(|child| child.kind() == "field_declaration_list")
        }
        "interface_type" => ty.named_child(0),
        _ => None,
    }
}

fn receiver_type(ctx: &ExtractCtx<'_>, receiver: Node<'_>) -> Option<String> {
    let parameter = receiver.named_child(0)?;
    let ty = parameter.child_by_field_name("type")?;
    let name = base_type_name(ctx.node_text(ty));
    (!name.is_empty()).then_some(name)
}

/// `*pkg.Server[T]` -> `Server`.
fn base_type_name(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('*').trim();
    let head = trimmed.split('[').next().unwrap_or(trimmed).trim();
    head.rsplit('.').next().unwrap_or(head).trim().to_string()
}

fn spec_signature(ctx: &ExtractCtx<'_>, spec: Node<'_>) -> String {
    let text = ctx.node_text(spec).trim();
    if spec.start_position().row == spec.end_position().row && text.chars().count() <= 80 {
        return ExtractCtx::normalize_sig(text);
    }
    let end = spec
        .child_by_field_name("value")
        .map_or(spec.end_byte(), |value| value.start_byte());
    let head = ctx.source.get(spec.start_byte()..end).unwrap_or("");
    ExtractCtx::normalize_sig(head.trim().trim_end_matches('=').trim())
}

fn is_exported(name: &str) -> bool {
    name.chars().next().is_some_and(char::is_uppercase)
}
