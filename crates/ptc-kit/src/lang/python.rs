//! Python structural extractor.
//!
//! A `decorated_definition` spans its decorators, so decorated items keep the decorator
//! start line (removing the symbol must remove the decorators) while the signature stays
//! the readable `def` / `class` header.

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    walk_module(tree.root_node(), ctx, &mut out);
    out
}

fn walk_module(module: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = module.walk();
    for child in module.children(&mut cursor) {
        match child.kind() {
            "function_definition" => emit_function(child, child, ctx, NodeKind::Fn, out),
            "class_definition" => emit_class(child, child, ctx, out),
            "decorated_definition" => emit_decorated(child, ctx, false, out),
            "expression_statement" => emit_constant(child, ctx, out),
            _ => {}
        }
    }
}

fn emit_decorated(
    span: Node<'_>,
    ctx: &ExtractCtx<'_>,
    in_class: bool,
    out: &mut Vec<OutlineNode>,
) {
    let Some(definition) = span.child_by_field_name("definition") else {
        return;
    };
    match definition.kind() {
        "function_definition" => {
            let kind = if in_class {
                NodeKind::Method
            } else {
                NodeKind::Fn
            };
            emit_function(definition, span, ctx, kind, out);
        }
        "class_definition" => emit_class(definition, span, ctx, out),
        _ => {}
    }
}

fn emit_function(
    definition: Node<'_>,
    span: Node<'_>,
    ctx: &ExtractCtx<'_>,
    kind: NodeKind,
    out: &mut Vec<OutlineNode>,
) {
    let Some(name) = ctx.field_text(definition, "name") else {
        return;
    };
    let (start_line, end_line) = ctx.line_span(span);
    let sig = ctx.header_before(definition, definition.child_by_field_name("body"));
    out.push(OutlineNode::new(
        kind,
        name,
        sig,
        is_public_name(name),
        start_line,
        end_line,
    ));
}

fn emit_class(
    definition: Node<'_>,
    span: Node<'_>,
    ctx: &ExtractCtx<'_>,
    out: &mut Vec<OutlineNode>,
) {
    let Some(name) = ctx.field_text(definition, "name") else {
        return;
    };
    let (start_line, end_line) = ctx.line_span(span);
    let body = definition.child_by_field_name("body");
    let sig = ctx.header_before(definition, body);
    let children = body.map_or_else(Vec::new, |body| class_members(body, ctx));
    out.push(
        OutlineNode::new(
            NodeKind::Class,
            name,
            sig,
            is_public_name(name),
            start_line,
            end_line,
        )
        .with_children(children),
    );
}

fn class_members(body: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        match child.kind() {
            "function_definition" => emit_function(child, child, ctx, NodeKind::Method, &mut out),
            "class_definition" => emit_class(child, child, ctx, &mut out),
            "decorated_definition" => emit_decorated(child, ctx, true, &mut out),
            "expression_statement" if ctx.include_fields => emit_field(child, ctx, &mut out),
            _ => {}
        }
    }
    out
}

/// Module-level `UPPER_CASE` bindings and annotated literal bindings are constants.
fn emit_constant(statement: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let Some(assignment) = as_assignment(statement) else {
        return;
    };
    let Some(name_node) = assignment.child_by_field_name("left") else {
        return;
    };
    if name_node.kind() != "identifier" {
        return;
    }
    let name = ctx.node_text(name_node);
    if !is_upper_case(name) && !is_typed_literal(assignment) {
        return;
    }
    let (start_line, end_line) = ctx.line_span(statement);
    out.push(OutlineNode::new(
        NodeKind::Const,
        name,
        assignment_signature(ctx, assignment),
        is_public_name(name),
        start_line,
        end_line,
    ));
}

fn emit_field(statement: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let Some(assignment) = as_assignment(statement) else {
        return;
    };
    let Some(name_node) = assignment.child_by_field_name("left") else {
        return;
    };
    if name_node.kind() != "identifier" {
        return;
    }
    let name = ctx.node_text(name_node);
    let (start_line, end_line) = ctx.line_span(statement);
    out.push(OutlineNode::new(
        NodeKind::Field,
        name,
        assignment_signature(ctx, assignment),
        is_public_name(name),
        start_line,
        end_line,
    ));
}

fn as_assignment(statement: Node<'_>) -> Option<Node<'_>> {
    let inner = statement.named_child(0)?;
    (inner.kind() == "assignment").then_some(inner)
}

fn assignment_signature(ctx: &ExtractCtx<'_>, assignment: Node<'_>) -> String {
    let mut sig = ctx
        .field_text(assignment, "left")
        .unwrap_or("")
        .trim()
        .to_string();
    if let Some(annotation) = assignment.child_by_field_name("type") {
        sig.push_str(": ");
        sig.push_str(&ExtractCtx::normalize_sig(ctx.node_text(annotation)));
    }
    if let Some(value) = assignment.child_by_field_name("right") {
        let text = ExtractCtx::normalize_sig(ctx.node_text(value));
        if value.start_position().row == value.end_position().row && text.chars().count() <= 48 {
            sig.push_str(" = ");
            sig.push_str(&text);
        }
    }
    sig
}

fn is_upper_case(name: &str) -> bool {
    name.chars().any(char::is_uppercase)
        && name
            .chars()
            .all(|ch| ch.is_uppercase() || ch.is_numeric() || ch == '_')
}

fn is_typed_literal(assignment: Node<'_>) -> bool {
    assignment.child_by_field_name("type").is_some()
        && assignment
            .child_by_field_name("right")
            .is_some_and(|value| {
                matches!(
                    value.kind(),
                    "string" | "integer" | "float" | "true" | "false" | "none"
                )
            })
}

/// Single-underscore names are private; dunder protocol methods stay public.
fn is_public_name(name: &str) -> bool {
    let dunder = name.len() > 4 && name.starts_with("__") && name.ends_with("__");
    dunder || !name.starts_with('_')
}
