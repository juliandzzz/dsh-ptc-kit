//! C and C++ structural extractor.

use tree_sitter::{Node, Tree};

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

/// `[[...]]` attributes parse as siblings of the declaration they annotate.
const ATTR_KINDS: &[&str] = &["attribute_declaration"];

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    walk_container(tree.root_node(), None, ctx, &mut out);
    out
}

/// Walk a declaration container (translation unit, namespace, or `extern "C"` block).
fn walk_container(container: Node<'_>, access: Option<bool>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    for child in container.children(&mut cursor) {
        if child.kind() == "linkage_specification" {
            if let Some(body) = child.child_by_field_name("body") {
                walk_container(body, access, ctx, out);
            }
            continue;
        }
        collect_item(child, access, ctx, out);
    }
}

/// Walk a class/struct/union body, honoring `public:` / `private:` / `protected:` sections.
fn walk_class_body(body: Node<'_>, default_public: bool, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut public = default_public;
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        match child.kind() {
            "access_specifier" => public = ctx.node_text(child).trim() == "public",
            "{" | "}" | "comment" => {}
            _ => collect_item(child, Some(public), ctx, out),
        }
    }
}

fn collect_item(node: Node<'_>, access: Option<bool>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    match node.kind() {
        "namespace_definition" => {
            if let Some(n) = namespace_node(node, ctx) {
                out.push(n);
            }
        }
        "template_declaration" => {
            if let Some(n) = template_node(node, access, ctx) {
                out.push(n);
            }
        }
        "class_specifier" | "struct_specifier" | "union_specifier" | "enum_specifier" => {
            if let Some(n) = record_node(node, None, access.unwrap_or(true), node, ctx) {
                out.push(n);
            }
        }
        "function_definition" => {
            if let Some(n) = function_node(node, access, ctx) {
                out.push(n);
            }
        }
        "declaration" | "field_declaration" => {
            if let Some(spec) = node.child_by_field_name("type") {
                let tagged = matches!(
                    spec.kind(),
                    "class_specifier" | "struct_specifier" | "union_specifier" | "enum_specifier"
                );
                if tagged
                    && spec.child_by_field_name("body").is_some()
                    && let Some(n) = record_node(spec, None, access.unwrap_or(true), node, ctx)
                {
                    out.push(n);
                }
            }
            if is_function_declaration(node) {
                if let Some(n) = function_node(node, access, ctx) {
                    out.push(n);
                }
            } else if node.kind() == "field_declaration" && ctx.include_fields {
                push_fields(node, access.unwrap_or(true), ctx, out);
            }
        }
        "type_definition" => {
            if let Some(n) = type_definition_node(node, access, ctx) {
                out.push(n);
            }
        }
        "alias_declaration" => {
            if let Some(name) = ctx.field_text(node, "name") {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                let sig = ctx.header_before(node, None);
                out.push(OutlineNode::new(NodeKind::Type, name, sig, access.unwrap_or(true), s, e));
            }
        }
        "preproc_def" | "preproc_function_def" => {
            if let Some(name) = ctx.field_text(node, "name") {
                let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
                out.push(OutlineNode::new(NodeKind::Macro, name, ctx.first_line(node), true, s, e));
            }
        }
        _ => {}
    }
}

fn namespace_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = ctx.field_text(node, "name").unwrap_or("(anonymous)");
    let body = node.child_by_field_name("body")?;
    let mut children = Vec::new();
    walk_container(body, None, ctx, &mut children);
    let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
    let sig = ctx.header_before(node, Some(body));
    Some(OutlineNode::new(NodeKind::Module, name, sig, true, s, e).with_children(children))
}

/// Unwrap `template <...>` while keeping the template header in the signature and span.
fn template_node(node: Node<'_>, access: Option<bool>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let inner = inner_template_item(node)?;
    let mut outline = match inner.kind() {
        "class_specifier" | "struct_specifier" | "union_specifier" | "enum_specifier" => {
            record_node(inner, None, access.unwrap_or(true), node, ctx)?
        }
        "function_definition" | "declaration" => function_node(inner, access, ctx)?,
        _ => return None,
    };
    let body = inner.child_by_field_name("body");
    outline.signature = ctx.header_before(node, body);
    let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
    outline.start_line = s;
    outline.end_line = e.max(s);
    Some(outline)
}

fn inner_template_item<'t>(node: Node<'t>) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| child.is_named() && child.kind() != "template_parameter_list" && child.kind() != "comment")
}

/// Build a class/struct/union/enum node from a specifier that has a body.
fn record_node(
    spec: Node<'_>,
    name_fallback: Option<&str>,
    public: bool,
    span: Node<'_>,
    ctx: &ExtractCtx<'_>,
) -> Option<OutlineNode> {
    let body = spec.child_by_field_name("body")?;
    let name = ctx.field_text(spec, "name").or(name_fallback)?;
    let (kind, default_public) = match spec.kind() {
        "class_specifier" => (NodeKind::Class, false),
        "enum_specifier" => (NodeKind::Enum, true),
        _ => (NodeKind::Struct, true),
    };
    let mut children = Vec::new();
    if kind == NodeKind::Enum {
        push_enumerators(body, ctx, &mut children);
    } else {
        walk_class_body(body, default_public, ctx, &mut children);
    }
    let (s, e) = ctx.decl_span(span, ATTR_KINDS, false);
    let sig = ctx.header_before(span, Some(body));
    Some(OutlineNode::new(kind, name, sig, public, s, e).with_children(children))
}

fn push_enumerators(body: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    if !ctx.include_fields {
        return;
    }
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        if child.kind() != "enumerator" {
            continue;
        }
        if let Some(name) = ctx.field_text(child, "name") {
            let (s, e) = ctx.decl_span(child, ATTR_KINDS, false);
            let sig = ctx.first_line(child).trim_end_matches(',').to_string();
            out.push(OutlineNode::new(NodeKind::Field, name, sig, true, s, e));
        }
    }
}

fn function_node(node: Node<'_>, access: Option<bool>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let declarator = node.child_by_field_name("declarator")?;
    if node.kind() != "function_definition" && find_function_declarator(declarator).is_none() {
        return None;
    }
    let name = declarator_name(declarator, ctx)?;
    let public = match access {
        Some(public) => public,
        None => !has_static_storage(node, ctx),
    };
    let kind = if access.is_some() || name.contains("::") {
        NodeKind::Method
    } else {
        NodeKind::Fn
    };
    let body = node.child_by_field_name("body");
    let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
    Some(OutlineNode::new(kind, name, ctx.header_before(node, body), public, s, e))
}

/// A `function_declarator` reached through return-type decorations (`char *f()`).
fn find_function_declarator<'t>(node: Node<'t>) -> Option<Node<'t>> {
    match node.kind() {
        "function_declarator" => Some(node),
        "pointer_declarator" | "reference_declarator" | "attributed_declarator" => node
            .child_by_field_name("declarator")
            .or_else(|| node.named_child(0))
            .and_then(find_function_declarator),
        _ => None,
    }
}

/// Exclude function-pointer variables such as `int (*cb)(int)`.
fn is_function_declaration(node: Node<'_>) -> bool {
    let Some(declarator) = node.child_by_field_name("declarator") else {
        return false;
    };
    let Some(function) = find_function_declarator(declarator) else {
        return false;
    };
    !matches!(
        function.child_by_field_name("declarator").map(|inner| inner.kind()),
        Some("parenthesized_declarator")
    )
}

fn declarator_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    match node.kind() {
        "identifier" | "field_identifier" | "type_identifier" => Some(ctx.node_text(node).to_string()),
        "destructor_name" | "operator_name" | "qualified_identifier" => {
            Some(ExtractCtx::normalize_sig(ctx.node_text(node)))
        }
        "function_declarator" | "pointer_declarator" | "reference_declarator" | "array_declarator"
        | "parenthesized_declarator" | "attributed_declarator" => node
            .child_by_field_name("declarator")
            .or_else(|| node.named_child(0))
            .and_then(|inner| declarator_name(inner, ctx)),
        _ => None,
    }
}

fn has_static_storage(node: Node<'_>, ctx: &ExtractCtx<'_>) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|child| child.kind() == "storage_class_specifier")
        .any(|child| ctx.node_text(child).split_whitespace().any(|token| token == "static"))
}

/// Fields of a (possibly multi-declarator) declaration keep their declarator spans.
///
/// The leading doc comment and attributes document the declaration as a whole, so
/// attaching them to every declarator would make the slices overlap.
fn push_fields(node: Node<'_>, public: bool, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let sig = ctx.header_before(node, None);
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return;
    }
    loop {
        if cursor.field_name() == Some("declarator") {
            let declarator = cursor.node();
            if let Some(name) = declarator_name(declarator, ctx) {
                let (s, e) = ctx.line_span(declarator);
                out.push(OutlineNode::new(NodeKind::Field, name, sig.clone(), public, s, e));
            }
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
}

fn type_definition_node(node: Node<'_>, access: Option<bool>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let public = access.unwrap_or(true);
    let declarator = node.child_by_field_name("declarator")?;
    let alias = declarator_name(declarator, ctx)?;
    if let Some(spec) = node.child_by_field_name("type") {
        let tagged = matches!(
            spec.kind(),
            "class_specifier" | "struct_specifier" | "union_specifier" | "enum_specifier"
        );
        if tagged && spec.child_by_field_name("body").is_some() {
            return record_node(spec, Some(alias.as_str()), public, node, ctx);
        }
    }
    let (s, e) = ctx.decl_span(node, ATTR_KINDS, false);
    Some(OutlineNode::new(NodeKind::Type, alias, ctx.header_before(node, None), public, s, e))
}
