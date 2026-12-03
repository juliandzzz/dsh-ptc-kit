//! SMT-LIB 2 structural extractor over tree-sitter-smt2.
//!
//! Commands are flat in the grammar; declarations expose a `name` field and
//! datatypes expose constructors. Assertions, checks, and options are not
//! outline symbols, so they are skipped.

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut nodes = Vec::new();
    let mut cursor = tree.root_node().walk();
    for child in tree.root_node().named_children(&mut cursor) {
        collect_command(child, ctx, &mut nodes);
    }
    nodes
}

fn collect_command(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    match node.kind() {
        "declare_const" | "define_const" => {
            out.push(simple_node(node, ctx, NodeKind::Const, "body"));
        }
        "declare_fun" | "define_fun" | "define_fun_rec" => {
            out.push(simple_node(node, ctx, NodeKind::Fn, "body"));
        }
        "declare_sort" | "define_sort" => {
            out.push(simple_node(node, ctx, NodeKind::Type, "body"));
        }
        "declare_datatype" => out.push(datatype_node(node, ctx)),
        "declare_datatypes" => collect_datatype_group(node, ctx, out),
        "define_funs_rec" => collect_function_group(node, ctx, out),
        _ => {}
    }
}

fn simple_node(
    node: Node<'_>,
    ctx: &ExtractCtx<'_>,
    kind: NodeKind,
    body_field: &str,
) -> OutlineNode {
    let name = field_name(node, ctx).unwrap_or_else(|| ctx.first_line(node));
    let signature = declaration_header(node, ctx, body_field);
    node_with_children(node, ctx, kind, name, signature, Vec::new())
}

fn datatype_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let name = field_name(node, ctx).unwrap_or_else(|| "datatype".to_string());
    let signature = declaration_header(node, ctx, "datatype");
    let children = node
        .child_by_field_name("datatype")
        .map(|datatype| constructor_fields(datatype, ctx))
        .unwrap_or_default();
    node_with_children(node, ctx, NodeKind::Enum, name, signature, children)
}

fn collect_datatype_group(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut sorts = Vec::new();
    let mut datatypes = Vec::new();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "sort_declaration" => sorts.push(child),
            "datatype" => datatypes.push(child),
            _ => {}
        }
    }
    if sorts.is_empty() && datatypes.is_empty() {
        return;
    }
    let mut names: Vec<String> = sorts
        .iter()
        .filter_map(|sort| field_name(*sort, ctx))
        .collect();
    if names.is_empty() {
        names.extend(
            datatypes
                .iter()
                .filter_map(|datatype| field_name(*datatype, ctx)),
        );
    }
    if names.is_empty() {
        names.push("datatypes".to_string());
    }
    let single = names.len() == 1 && sorts.len() <= 1;
    let children = if single {
        datatypes
            .first()
            .map(|datatype| constructor_fields(*datatype, ctx))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let kind = if single {
        NodeKind::Enum
    } else {
        NodeKind::Module
    };
    out.push(node_with_children(
        node,
        ctx,
        kind,
        names.join(", "),
        ctx.first_line(node),
        children,
    ));
}

fn collect_function_group(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut names = Vec::new();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "function_declaration"
            && let Some(name) = field_name(child, ctx)
        {
            names.push(name);
        }
    }
    if names.is_empty() {
        return;
    }
    let single = names.len() == 1;
    let kind = if single {
        NodeKind::Fn
    } else {
        NodeKind::Module
    };
    out.push(node_with_children(
        node,
        ctx,
        kind,
        names.join(", "),
        ctx.first_line(node),
        Vec::new(),
    ));
}

fn constructor_fields(datatype: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut fields = Vec::new();
    let mut cursor = datatype.walk();
    for child in datatype.named_children(&mut cursor) {
        if child.kind() != "constructor" {
            continue;
        }
        let Some(name) = field_name(child, ctx) else {
            continue;
        };
        let (start_line, end_line) = ctx.line_span(child);
        fields.push(OutlineNode::new(
            NodeKind::Field,
            name,
            ctx.node_text(child).trim().to_string(),
            true,
            start_line,
            end_line,
        ));
    }
    fields
}

fn declaration_header(node: Node<'_>, ctx: &ExtractCtx<'_>, body_field: &str) -> String {
    if let Some(body) = node.child_by_field_name(body_field) {
        return ctx.header_before(node, Some(body));
    }
    ExtractCtx::normalize_sig(ctx.node_text(node))
}

fn field_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    ctx.field_text(node, "name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ToString::to_string)
}

fn node_with_children(
    node: Node<'_>,
    ctx: &ExtractCtx<'_>,
    kind: NodeKind,
    name: String,
    signature: String,
    children: Vec<OutlineNode>,
) -> OutlineNode {
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(kind, name, signature, true, start_line, end_line).with_children(children)
}
