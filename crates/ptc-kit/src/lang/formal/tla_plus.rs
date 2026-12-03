//! TLA+ structural extractor over tree-sitter-tlaplus.
//!
//! Modules and their `_unit` declarations map directly onto outline nodes;
//! theorem spans already include their proof, and `LOCAL` definitions are marked
//! non-public without losing their child node.

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut nodes = Vec::new();
    collect_container(tree.root_node(), ctx, true, &mut nodes);
    nodes
}

fn collect_container(
    node: Node<'_>,
    ctx: &ExtractCtx<'_>,
    public: bool,
    out: &mut Vec<OutlineNode>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_unit(child, ctx, public, out);
    }
}

fn collect_unit(node: Node<'_>, ctx: &ExtractCtx<'_>, public: bool, out: &mut Vec<OutlineNode>) {
    match node.kind() {
        "module" => out.push(module_node(node, ctx, public)),
        "module_definition" => out.push(module_definition_node(node, ctx, public)),
        "pcal_algorithm" => out.push(pcal_algorithm_node(node, ctx, public)),
        "pcal_definitions" | "pcal_algorithm_body" => {
            collect_container(node, ctx, public, out);
        }
        "pcal_macro" | "pcal_procedure" | "pcal_process" => {
            out.push(pcal_child_node(node, ctx, public));
        }
        "operator_definition" | "function_definition" => {
            out.push(definition_node(node, ctx, public));
        }
        "theorem" => out.push(theorem_node(node, ctx, public)),
        "assumption" => out.push(assumption_node(node, ctx, public)),
        "recursive_declaration" => {}
        "constant_declaration" => collect_declarations(node, ctx, public, NodeKind::Const, out),
        "variable_declaration" => collect_declarations(node, ctx, public, NodeKind::Field, out),
        "instance" => out.push(instance_node(node, ctx, public)),
        "local_definition" => collect_local(node, ctx, out),
        _ => {}
    }
}

fn module_node(node: Node<'_>, ctx: &ExtractCtx<'_>, public: bool) -> OutlineNode {
    let name = field_name(node, ctx).unwrap_or_else(|| "module".to_string());
    let mut children = Vec::new();
    collect_container(node, ctx, true, &mut children);
    node_with_children(
        node,
        ctx,
        NodeKind::Module,
        name.clone(),
        format!("MODULE {name}"),
        public,
        children,
    )
}

fn module_definition_node(node: Node<'_>, ctx: &ExtractCtx<'_>, public: bool) -> OutlineNode {
    let name = first_identifier_name(node, ctx)
        .or_else(|| {
            node.child_by_field_name("definition")
                .map(|instance| instance_name(instance, ctx))
        })
        .unwrap_or_else(|| "module".to_string());
    node_with_children(
        node,
        ctx,
        NodeKind::Module,
        name,
        ctx.first_line(node),
        public,
        Vec::new(),
    )
}

fn pcal_algorithm_node(node: Node<'_>, ctx: &ExtractCtx<'_>, public: bool) -> OutlineNode {
    let name = field_name(node, ctx).unwrap_or_else(|| "algorithm".to_string());
    let mut children = Vec::new();
    collect_container(node, ctx, true, &mut children);
    node_with_children(
        node,
        ctx,
        NodeKind::Module,
        name.clone(),
        format!("ALGORITHM {name}"),
        public,
        children,
    )
}

fn pcal_child_node(node: Node<'_>, ctx: &ExtractCtx<'_>, public: bool) -> OutlineNode {
    let name = field_name(node, ctx).unwrap_or_else(|| node.kind().to_string());
    let kind = if node.kind() == "pcal_macro" {
        NodeKind::Macro
    } else {
        NodeKind::Module
    };
    node_with_children(
        node,
        ctx,
        kind,
        name,
        ctx.first_line(node),
        public,
        Vec::new(),
    )
}

fn definition_node(node: Node<'_>, ctx: &ExtractCtx<'_>, public: bool) -> OutlineNode {
    let name = field_name(node, ctx).unwrap_or_else(|| ctx.first_line(node));
    let header = body_header(node, ctx, "definition");
    node_with_children(node, ctx, NodeKind::Fn, name, header, public, Vec::new())
}

fn theorem_node(node: Node<'_>, ctx: &ExtractCtx<'_>, public: bool) -> OutlineNode {
    let name = field_name(node, ctx).unwrap_or_else(|| "theorem".to_string());
    let header = body_header(node, ctx, "statement");
    node_with_children(
        node,
        ctx,
        NodeKind::Theorem,
        name,
        header,
        public,
        Vec::new(),
    )
}

fn assumption_node(node: Node<'_>, ctx: &ExtractCtx<'_>, public: bool) -> OutlineNode {
    let name = field_name(node, ctx).unwrap_or_else(|| "assumption".to_string());
    node_with_children(
        node,
        ctx,
        NodeKind::Theorem,
        name,
        ctx.first_line(node),
        public,
        Vec::new(),
    )
}

fn instance_node(node: Node<'_>, ctx: &ExtractCtx<'_>, public: bool) -> OutlineNode {
    node_with_children(
        node,
        ctx,
        NodeKind::Impl,
        instance_name(node, ctx),
        ctx.first_line(node),
        public,
        Vec::new(),
    )
}

fn collect_declarations(
    node: Node<'_>,
    ctx: &ExtractCtx<'_>,
    public: bool,
    kind: NodeKind,
    out: &mut Vec<OutlineNode>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() != "identifier" && child.kind() != "operator_declaration" {
            continue;
        }
        let name = ctx.node_text(child).trim().to_string();
        out.push(node_with_children(
            node,
            ctx,
            kind,
            name,
            ctx.first_line(node),
            public,
            Vec::new(),
        ));
    }
}

fn collect_local(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut children = Vec::new();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_unit(child, ctx, false, &mut children);
    }
    let (start_line, end_line) = ctx.line_span(node);
    for mut child in children {
        child.start_line = start_line;
        child.end_line = end_line;
        child.public = false;
        out.push(child);
    }
}

fn node_with_children(
    node: Node<'_>,
    ctx: &ExtractCtx<'_>,
    kind: NodeKind,
    name: String,
    signature: String,
    public: bool,
    children: Vec<OutlineNode>,
) -> OutlineNode {
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(kind, name, signature, public, start_line, end_line).with_children(children)
}

fn body_header(node: Node<'_>, ctx: &ExtractCtx<'_>, body_field: &str) -> String {
    let mut cursor = node.walk();
    if let Some(equals) = node
        .named_children(&mut cursor)
        .find(|child| child.kind() == "def_eq")
    {
        return ctx.header_before(node, Some(equals));
    }
    if let Some(body) = node.child_by_field_name(body_field) {
        return ctx.header_before(node, Some(body));
    }
    ctx.first_line(node)
}

fn field_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    ctx.field_text(node, "name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(ToString::to_string)
}

fn first_identifier_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(child.kind(), "identifier" | "operator_declaration") {
            let name = ctx.node_text(child).trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

fn instance_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(child.kind(), "identifier_ref" | "identifier") {
            return ctx.node_text(child).trim().to_string();
        }
    }
    field_name(node, ctx).unwrap_or_else(|| "instance".to_string())
}
