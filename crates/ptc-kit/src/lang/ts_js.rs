//! TypeScript / TSX / JavaScript structural extractor.
//!
//! `export` and `declare` wrappers are unwrapped for dispatch while their line span is kept,
//! so symbol slices still contain the modifiers that make an item meaningful.

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

/// Decorators are siblings of the member they annotate (declarations hold them as children).
const ATTR_KINDS: &[&str] = &["decorator"];

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    walk_container(tree.root_node(), ctx, &mut out);
    out
}

/// Walk a statement container: the program root or a namespace/module body.
fn walk_container(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    for child in container.children(&mut cursor) {
        match child.kind() {
            "export_statement" => {
                let Some(decl) = child.child_by_field_name("declaration") else {
                    continue;
                };
                let prefix = export_prefix(ctx, child, decl);
                if decl.kind() == "ambient_declaration" {
                    let Some(inner) = decl.named_child(0) else {
                        continue;
                    };
                    emit_decl(inner, child, &format!("{prefix}declare "), true, ctx, out);
                } else {
                    emit_decl(decl, child, &prefix, true, ctx, out);
                }
            }
            "ambient_declaration" => {
                let Some(inner) = child.named_child(0) else {
                    continue;
                };
                emit_decl(inner, child, "declare ", false, ctx, out);
            }
            _ => emit_decl(child, child, "", false, ctx, out),
        }
    }
}

fn emit_decl(
    decl: Node<'_>,
    span: Node<'_>,
    prefix: &str,
    public: bool,
    ctx: &ExtractCtx<'_>,
    out: &mut Vec<OutlineNode>,
) {
    let (start_line, end_line) = ctx.decl_span(span, ATTR_KINDS, false);
    match decl.kind() {
        "function_declaration" | "generator_function_declaration" | "function_signature" => {
            let Some(name) = ctx.field_text(decl, "name") else {
                return;
            };
            let sig = format!(
                "{prefix}{}",
                header(ctx, decl, decl.child_by_field_name("body"))
            );
            out.push(OutlineNode::new(
                NodeKind::Fn,
                name,
                sig,
                public,
                start_line,
                end_line,
            ));
        }
        "class_declaration" | "abstract_class_declaration" => {
            let Some(name) = ctx.field_text(decl, "name") else {
                return;
            };
            let body = decl.child_by_field_name("body");
            let sig = format!("{prefix}{}", header(ctx, decl, body));
            let children = body.map_or_else(Vec::new, |body| class_members(body, ctx));
            out.push(
                OutlineNode::new(NodeKind::Class, name, sig, public, start_line, end_line)
                    .with_children(children),
            );
        }
        "interface_declaration" => {
            let Some(name) = ctx.field_text(decl, "name") else {
                return;
            };
            let body = decl.child_by_field_name("body");
            let sig = format!("{prefix}{}", header(ctx, decl, body));
            let children = body.map_or_else(Vec::new, |body| interface_members(body, ctx));
            out.push(
                OutlineNode::new(NodeKind::Interface, name, sig, public, start_line, end_line)
                    .with_children(children),
            );
        }
        "type_alias_declaration" => {
            let Some(name) = ctx.field_text(decl, "name") else {
                return;
            };
            let value = decl.child_by_field_name("value");
            let head = header(ctx, decl, value);
            let mut sig = format!("{prefix}{}", head.trim_end_matches('=').trim());
            if let Some(value) = value {
                // Keep short aliases self-describing; long/complex ones only name the alias.
                let text = ExtractCtx::normalize_sig(ctx.node_text(value));
                if value.start_position().row == value.end_position().row
                    && text.chars().count() <= 60
                {
                    sig.push_str(" = ");
                    sig.push_str(&text);
                }
            }
            out.push(OutlineNode::new(
                NodeKind::Type,
                name,
                sig,
                public,
                start_line,
                end_line,
            ));
        }
        "enum_declaration" => {
            let Some(name) = ctx.field_text(decl, "name") else {
                return;
            };
            let body = decl.child_by_field_name("body");
            let sig = format!("{prefix}{}", header(ctx, decl, body));
            let children = body
                .filter(|_| ctx.include_fields)
                .map_or_else(Vec::new, |body| enum_members(body, ctx));
            out.push(
                OutlineNode::new(NodeKind::Enum, name, sig, public, start_line, end_line)
                    .with_children(children),
            );
        }
        "internal_module" | "module" => {
            let Some(raw_name) = ctx.field_text(decl, "name") else {
                return;
            };
            let name = raw_name.trim().trim_matches('"').trim_matches('\'');
            let body = decl.child_by_field_name("body");
            let sig = format!("{prefix}{}", header(ctx, decl, body));
            let mut children = Vec::new();
            if let Some(body) = body {
                walk_container(body, ctx, &mut children);
            }
            out.push(
                OutlineNode::new(NodeKind::Module, name, sig, public, start_line, end_line)
                    .with_children(children),
            );
        }
        "lexical_declaration" | "variable_declaration" => {
            emit_variables(decl, span, prefix, public, ctx, out);
        }
        _ => {}
    }
}

fn emit_variables(
    decl: Node<'_>,
    span: Node<'_>,
    prefix: &str,
    public: bool,
    ctx: &ExtractCtx<'_>,
    out: &mut Vec<OutlineNode>,
) {
    let keyword = decl_keyword(ctx, decl);
    let (start_line, end_line) = ctx.decl_span(span, ATTR_KINDS, false);
    let mut cursor = decl.walk();
    for declarator in decl.named_children(&mut cursor) {
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let Some(name_node) = declarator.child_by_field_name("name") else {
            continue;
        };
        // Destructuring patterns have no single clean name.
        if name_node.kind() != "identifier" {
            continue;
        }
        let name = ctx.node_text(name_node);
        let value = declarator.child_by_field_name("value");
        if let Some(value) = value.filter(|value| is_function_value(*value)) {
            let params = header(ctx, value, value.child_by_field_name("body"));
            let params = params.trim_end_matches("=>").trim_end();
            let sig = if value.kind() == "arrow_function" {
                format!("{prefix}{keyword} {name} = {params} => …")
            } else {
                format!("{prefix}{keyword} {name} = {params}")
            };
            out.push(OutlineNode::new(
                NodeKind::Fn,
                name,
                sig,
                public,
                start_line,
                end_line,
            ));
            continue;
        }
        let mut sig = format!("{prefix}{keyword} {name}");
        if let Some(annotation) = declarator.child_by_field_name("type") {
            sig.push_str(&ExtractCtx::normalize_sig(ctx.node_text(annotation)));
        }
        if let Some(value) = value.filter(|value| is_simple_value(ctx, *value)) {
            sig.push_str(" = ");
            sig.push_str(&ExtractCtx::normalize_sig(ctx.node_text(value)));
        }
        out.push(OutlineNode::new(
            NodeKind::Const,
            name,
            sig,
            public,
            start_line,
            end_line,
        ));
    }
}

fn class_members(body: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        let node_kind = match child.kind() {
            "method_definition" | "method_signature" | "abstract_method_signature" => {
                NodeKind::Method
            }
            "public_field_definition" | "field_definition" if ctx.include_fields => NodeKind::Field,
            _ => continue,
        };
        let name_node = child
            .child_by_field_name("name")
            .or_else(|| child.child_by_field_name("property"));
        let Some(name_node) = name_node else {
            continue;
        };
        let name = ctx.node_text(name_node);
        let (start_line, end_line) = ctx.decl_span(child, ATTR_KINDS, false);
        let sig = if node_kind == NodeKind::Method {
            header(ctx, child, child.child_by_field_name("body"))
        } else {
            member_signature(ctx, child)
        };
        out.push(OutlineNode::new(
            node_kind,
            name,
            sig,
            member_public(ctx, child, name),
            start_line,
            end_line,
        ));
    }
    out
}

fn interface_members(body: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        let (node_kind, name) = match child.kind() {
            "method_signature" => {
                let Some(name) = ctx.field_text(child, "name") else {
                    continue;
                };
                (NodeKind::Method, name)
            }
            "construct_signature" => (NodeKind::Method, "constructor"),
            "property_signature" if ctx.include_fields => {
                let Some(name) = ctx.field_text(child, "name") else {
                    continue;
                };
                (NodeKind::Field, name)
            }
            _ => continue,
        };
        let (start_line, end_line) = ctx.decl_span(child, ATTR_KINDS, false);
        // Interface members are part of the declared contract, hence always public.
        out.push(OutlineNode::new(
            node_kind,
            name,
            header(ctx, child, None),
            true,
            start_line,
            end_line,
        ));
    }
    out
}

fn enum_members(body: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        let name = match child.kind() {
            "enum_assignment" => ctx.field_text(child, "name"),
            "property_identifier" => Some(ctx.node_text(child)),
            _ => None,
        };
        let Some(name) = name else {
            continue;
        };
        let (start_line, end_line) = ctx.decl_span(child, ATTR_KINDS, false);
        let sig = ctx.first_line(child).trim_end_matches(',').to_string();
        out.push(OutlineNode::new(
            NodeKind::Field,
            name,
            sig,
            true,
            start_line,
            end_line,
        ));
    }
    out
}

fn member_signature(ctx: &ExtractCtx<'_>, node: Node<'_>) -> String {
    let value = node.child_by_field_name("value");
    let head = header(ctx, node, value);
    let mut sig = head.trim_end_matches('=').trim().to_string();
    if let Some(value) = value.filter(|value| is_simple_value(ctx, *value)) {
        sig.push_str(" = ");
        sig.push_str(&ExtractCtx::normalize_sig(ctx.node_text(value)));
    }
    sig
}

fn member_public(ctx: &ExtractCtx<'_>, node: Node<'_>, name: &str) -> bool {
    if name.starts_with('#') {
        return false;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "accessibility_modifier" {
            return !matches!(ctx.node_text(child), "private" | "protected");
        }
    }
    true
}

/// Rebuild `export [`default`] [`declare`]` from the wrapper's own tokens (decorators excluded).
fn export_prefix(ctx: &ExtractCtx<'_>, export: Node<'_>, decl: Node<'_>) -> String {
    let mut parts = Vec::new();
    let mut cursor = export.walk();
    for child in export.children(&mut cursor) {
        if child.id() == decl.id() {
            break;
        }
        if child.kind() == "decorator" {
            continue;
        }
        let text = ctx.node_text(child).trim();
        if !text.is_empty() {
            parts.push(text);
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("{} ", parts.join(" "))
    }
}

fn decl_keyword<'a>(ctx: &ExtractCtx<'a>, decl: Node<'_>) -> &'a str {
    let mut cursor = decl.walk();
    for child in decl.children(&mut cursor) {
        if matches!(child.kind(), "const" | "let" | "var") {
            return ctx.node_text(child).trim();
        }
    }
    "const"
}

/// Single-line header signature from the first non-decorator token up to `body`.
fn header(ctx: &ExtractCtx<'_>, node: Node<'_>, body: Option<Node<'_>>) -> String {
    let start = skip_decorators(node);
    let end = body.map_or_else(|| node.end_byte(), |body| body.start_byte());
    let raw = ctx.source.get(start..end.max(start)).unwrap_or("");
    ExtractCtx::normalize_sig(raw.trim().trim_end_matches(['{', ';']).trim())
}

fn skip_decorators(node: Node<'_>) -> usize {
    let mut start = node.start_byte();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() != "decorator" {
            break;
        }
        start = child.end_byte();
    }
    start
}

fn is_function_value(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "arrow_function" | "function" | "generator_function"
    )
}

/// Values cheap enough to keep in a signature; container bodies and functions are elided.
fn is_simple_value(ctx: &ExtractCtx<'_>, node: Node<'_>) -> bool {
    node.start_position().row == node.end_position().row
        && !matches!(
            node.kind(),
            "object" | "array" | "arrow_function" | "function" | "generator_function" | "class"
        )
        && ctx.node_text(node).chars().count() <= 48
}
