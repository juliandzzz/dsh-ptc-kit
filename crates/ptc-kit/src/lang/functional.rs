//! Functional language extractors: Elixir, Haskell, OCaml, OCaml Interface.
//!
//! Every grammar node kind and field name matched here was verified against the
//! compiled Helix grammars (`to_sexp` dumps of realistic fixtures), never guessed.

use tree_sitter::{Node, Tree};

use crate::lang::{ExtractCtx, Language};
use crate::model::OutlineNode;

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let root = tree.root_node();
    match ctx.language {
        Language::Elixir => elixir::extract(root, ctx),
        Language::Haskell => haskell::extract(root, ctx),
        Language::Ocaml | Language::OcamlInterface => ocaml::extract(root, ctx),
        _ => Vec::new(),
    }
}

/// Span extended over directly attached leading siblings that `keep` accepts.
///
/// [`ExtractCtx::decl_span`] only recognizes `//`- and `/** */`-style doc comments, so the
/// functional grammars (Elixir `@doc`/`@spec` attributes, Haskell haddock, OCaml `(** *)`)
/// supply their own predicate here. A blank line always breaks the run.
fn leading_span(
    ctx: &ExtractCtx<'_>,
    node: Node<'_>,
    keep: impl Fn(&ExtractCtx<'_>, Node<'_>) -> bool,
) -> (usize, usize) {
    let (mut start_line, end_line) = ctx.line_span(node);
    let mut current = node;
    while let Some(previous) = current.prev_sibling() {
        if !keep(ctx, previous) {
            break;
        }
        let (previous_start, previous_end) = ctx.line_span(previous);
        if previous_end + 1 < start_line {
            break;
        }
        start_line = previous_start;
        current = previous;
    }
    (start_line, end_line)
}

/// Normalized single-line text of the source slice `start_byte..end_byte`.
///
/// Multi-line declarations (a Haskell record, say) keep a space before the commas that
/// started their continuation lines; drop it so the signature reads as one line.
fn slice_sig(ctx: &ExtractCtx<'_>, start_byte: usize, end_byte: usize) -> String {
    let start = start_byte.min(ctx.bytes.len());
    let end = end_byte.min(ctx.bytes.len()).max(start);
    ExtractCtx::normalize_sig(ctx.source.get(start..end).unwrap_or("")).replace(" ,", ",")
}

fn named_children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).filter(|child| child.is_named()).collect()
}

fn child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|child| child.kind() == kind)
}

mod elixir {
    use tree_sitter::Node;

    use super::{child_of_kind, leading_span};
    use crate::lang::ExtractCtx;
    use crate::model::{NodeKind, OutlineNode};

    /// Attributes that annotate the definition directly below them.
    const ATTACHED_ATTRS: [&str; 5] = ["doc", "spec", "deprecated", "impl", "since"];

    pub fn extract(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        walk(root, ctx, false, &mut out);
        out
    }

    /// Every Elixir definition is a `call`; module-like bodies are `do_block`s.
    fn walk(container: Node<'_>, ctx: &ExtractCtx<'_>, in_protocol: bool, out: &mut Vec<OutlineNode>) {
        let mut cursor = container.walk();
        for child in container.children(&mut cursor) {
            let node = match child.kind() {
                "call" => definition(child, ctx, in_protocol),
                "unary_operator" => attribute_definition(child, ctx),
                _ => None,
            };
            if let Some(node) = node {
                out.push(node);
            }
        }
    }

    fn definition(node: Node<'_>, ctx: &ExtractCtx<'_>, in_protocol: bool) -> Option<OutlineNode> {
        let target = node.child_by_field_name("target")?;
        if target.kind() != "identifier" {
            return None;
        }
        let keyword = ctx.node_text(target).trim();
        let (start_line, end_line) = leading_span(ctx, node, is_attached_attribute);
        let do_block = child_of_kind(node, "do_block");
        let signature = definition_signature(node, do_block, ctx);

        match keyword {
            "defmodule" | "defprotocol" | "defimpl" => {
                let name = alias_argument(node, ctx)?;
                let (kind, nested_protocol) = match keyword {
                    "defmodule" => (NodeKind::Module, false),
                    "defprotocol" => (NodeKind::Trait, true),
                    _ => (NodeKind::Impl, true),
                };
                let mut children = Vec::new();
                if let Some(block) = do_block {
                    walk(block, ctx, nested_protocol, &mut children);
                }
                Some(
                    OutlineNode::new(kind, name, signature, true, start_line, end_line)
                        .with_children(children),
                )
            }
            "defstruct" => {
                let children = if ctx.include_fields {
                    struct_fields(node, ctx)
                } else {
                    Vec::new()
                };
                Some(
                    OutlineNode::new(NodeKind::Struct, "defstruct", signature, true, start_line, end_line)
                        .with_children(children),
                )
            }
            "def" | "defp" | "defmacro" | "defmacrop" => {
                let name = callable_argument(node, ctx)?;
                let kind = match keyword {
                    "defmacro" | "defmacrop" => NodeKind::Macro,
                    _ if in_protocol => NodeKind::Method,
                    _ => NodeKind::Fn,
                };
                let public = matches!(keyword, "def" | "defmacro");
                Some(OutlineNode::new(kind, name, signature, public, start_line, end_line))
            }
            _ => None,
        }
    }

    /// `@type`, `@typep`, `@opaque` and `@callback` declare items of their own.
    fn attribute_definition(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let attribute = attribute_name(ctx, node)?;
        let (kind, public) = match attribute {
            "type" | "opaque" => (NodeKind::Type, true),
            "typep" => (NodeKind::Type, false),
            "callback" => (NodeKind::Method, true),
            _ => return None,
        };
        let operand = node.child_by_field_name("operand")?;
        let arguments = child_of_kind(operand, "arguments")?;
        let name = declared_head(arguments, ctx)?;
        let (start_line, end_line) = ctx.line_span(node);
        Some(OutlineNode::new(kind, name, ctx.first_line(node), public, start_line, end_line))
    }

    fn attribute_name<'a>(ctx: &ExtractCtx<'a>, node: Node<'_>) -> Option<&'a str> {
        if node.kind() != "unary_operator" {
            return None;
        }
        let operand = node.child_by_field_name("operand")?;
        if operand.kind() != "call" {
            return None;
        }
        let target = operand.child_by_field_name("target")?;
        (target.kind() == "identifier").then(|| ctx.node_text(target).trim())
    }

    fn is_attached_attribute(ctx: &ExtractCtx<'_>, node: Node<'_>) -> bool {
        attribute_name(ctx, node).is_some_and(|name| ATTACHED_ATTRS.contains(&name))
    }

    /// Name declared by a `@type`/`@callback` body: `id :: integer()` or `fetch(id()) :: t`.
    fn declared_head(arguments: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
        let mut cursor = arguments.walk();
        let first = arguments.children(&mut cursor).find(|child| child.is_named())?;
        let head = if first.kind() == "binary_operator" {
            first.child_by_field_name("left")?
        } else {
            first
        };
        callable_name(head, ctx)
    }

    fn callable_argument(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
        let arguments = child_of_kind(node, "arguments")?;
        let mut cursor = arguments.walk();
        let first = arguments.children(&mut cursor).find(|child| child.is_named())?;
        callable_name(first, ctx)
    }

    /// Resolve `name`, `name(args)` and `name(args) when guard` shapes to the name.
    fn callable_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
        match node.kind() {
            "call" => {
                let target = node.child_by_field_name("target")?;
                (target.kind() == "identifier").then(|| ctx.node_text(target).trim().to_string())
            }
            "identifier" => Some(ctx.node_text(node).trim().to_string()),
            "binary_operator" => callable_name(node.child_by_field_name("left")?, ctx),
            _ => None,
        }
    }

    fn alias_argument(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
        let arguments = child_of_kind(node, "arguments")?;
        let alias = child_of_kind(arguments, "alias")?;
        Some(ctx.node_text(alias).trim().to_string())
    }

    /// Header of a definition: everything up to `do`, or the whole one-liner minus `, do: ...`.
    fn definition_signature(node: Node<'_>, do_block: Option<Node<'_>>, ctx: &ExtractCtx<'_>) -> String {
        let head = match do_block {
            Some(block) => ctx.header_before(node, Some(block)),
            None => ctx.first_line(node),
        };
        match head.split_once(", do:") {
            Some((header, _)) => ExtractCtx::normalize_sig(header),
            None => head,
        }
    }

    /// Fields of a `defstruct`, honouring both the list and the keyword form.
    fn struct_fields(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let Some(arguments) = child_of_kind(node, "arguments") else {
            return Vec::new();
        };
        let mut fields = Vec::new();
        let mut cursor = arguments.walk();
        for container in arguments.children(&mut cursor) {
            let mut inner = container.walk();
            match container.kind() {
                "list" => {
                    for atom in container.children(&mut inner) {
                        if atom.kind() != "atom" {
                            continue;
                        }
                        let raw = ctx.node_text(atom).trim();
                        let name = raw.strip_prefix(':').unwrap_or(raw).to_string();
                        let (start_line, end_line) = ctx.line_span(atom);
                        fields.push(OutlineNode::new(
                            NodeKind::Field,
                            name.clone(),
                            name,
                            true,
                            start_line,
                            end_line,
                        ));
                    }
                }
                "keywords" => {
                    for pair in container.children(&mut inner) {
                        if pair.kind() != "pair" {
                            continue;
                        }
                        let Some(key) = pair.child_by_field_name("key") else {
                            continue;
                        };
                        let name = ctx.node_text(key).trim().trim_end_matches(':').trim().to_string();
                        if name.is_empty() {
                            continue;
                        }
                        let (start_line, end_line) = ctx.line_span(pair);
                        fields.push(OutlineNode::new(
                            NodeKind::Field,
                            name,
                            ExtractCtx::normalize_sig(ctx.node_text(pair)),
                            true,
                            start_line,
                            end_line,
                        ));
                    }
                }
                _ => {}
            }
        }
        fields
    }
}

mod haskell {
    use tree_sitter::Node;

    use super::{child_of_kind, leading_span, named_children, slice_sig};
    use crate::lang::ExtractCtx;
    use crate::model::{NodeKind, OutlineNode};

    /// Declaration kinds that can appear inside a `declarations` container.
    const DECL_KINDS: [&str; 8] = [
        "signature",
        "function",
        "bind",
        "data_type",
        "newtype",
        "type_synomym",
        "class",
        "instance",
    ];

    pub fn extract(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        let mut cursor = root.walk();
        for child in root.children(&mut cursor) {
            match child.kind() {
                "header" => {
                    if let Some(node) = module_node(child, ctx) {
                        out.push(node);
                    }
                }
                "declarations" => out.extend(declarations(child, ctx, NodeKind::Fn, NodeKind::Const)),
                _ => {}
            }
        }
        out
    }

    fn module_node(header: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(header, "module")?.trim().to_string();
        let signature = format!("module {name}");
        let (start_line, end_line) = ctx.line_span(header);
        Some(OutlineNode::new(NodeKind::Module, name, signature, true, start_line, end_line))
    }

    /// Walk one declaration container, coalescing `foo :: T` with `foo ... = ...`.
    fn declarations(
        container: Node<'_>,
        ctx: &ExtractCtx<'_>,
        fn_kind: NodeKind,
        bind_kind: NodeKind,
    ) -> Vec<OutlineNode> {
        let nodes: Vec<Node<'_>> = named_children(container)
            .into_iter()
            .filter(|node| DECL_KINDS.contains(&node.kind()))
            .collect();
        let carried = carried_doc_start(container, ctx).filter(|(_, carried_end)| {
            nodes
                .first()
                .is_some_and(|first| carried_end + 1 >= ctx.line_span(*first).0)
        });
        let carried_start = carried.map(|(start, _)| start);

        let mut out = Vec::new();
        let mut index = 0;
        while index < nodes.len() {
            let node = nodes[index];
            let mut consumed = 1;
            let entry = match node.kind() {
                "signature" => {
                    let name = decl_name(node, ctx);
                    let body = nodes.get(index + 1).copied().filter(|next| {
                        matches!(next.kind(), "function" | "bind")
                            && name.is_some()
                            && decl_name(*next, ctx) == name
                    });
                    if body.is_some() {
                        consumed = 2;
                    }
                    name.map(|name| {
                        let (start_line, end_line) = position_span(ctx, node, body);
                        OutlineNode::new(
                            fn_kind,
                            name,
                            function_signature(Some(node), body, ctx),
                            true,
                            start_line,
                            end_line,
                        )
                    })
                }
                "function" => decl_name(node, ctx).map(|name| {
                    let (start_line, end_line) = position_span(ctx, node, None);
                    OutlineNode::new(
                        fn_kind,
                        name,
                        function_signature(None, Some(node), ctx),
                        true,
                        start_line,
                        end_line,
                    )
                }),
                "bind" => decl_name(node, ctx).map(|name| {
                    let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
                    OutlineNode::new(
                        bind_kind,
                        name,
                        ctx.first_line(node),
                        true,
                        start_line,
                        end_line,
                    )
                }),
                "data_type" => decl_name(node, ctx).map(|name| data_node(node, &name, ctx)),
                "newtype" => decl_name(node, ctx).map(|name| newtype_node(node, &name, ctx)),
                "type_synomym" => decl_name(node, ctx).map(|name| {
                    let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
                    OutlineNode::new(
                        NodeKind::Type,
                        name,
                        ctx.header_before(node, None),
                        true,
                        start_line,
                        end_line,
                    )
                }),
                "class" => decl_name(node, ctx).map(|name| {
                    let body = node.child_by_field_name("declarations");
                    let children = body
                        .map(|body| declarations(body, ctx, NodeKind::Method, NodeKind::Method))
                        .unwrap_or_default();
                    let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
                    let signature = strip_where(&ctx.header_before(node, body));
                    OutlineNode::new(NodeKind::Trait, name, signature, true, start_line, end_line)
                        .with_children(children)
                }),
                "instance" => Some(instance_node(node, ctx)),
                _ => None,
            };

            let mut entry = entry;
            if index == 0
                && let Some(carried_start) = carried_start
                && let Some(entry_node) = entry.as_mut()
                && entry_node.start_line == ctx.line_span(node).0
            {
                entry_node.start_line = carried_start;
            }
            if let Some(entry_node) = entry {
                out.push(entry_node);
            }
            index += consumed;
        }
        out
    }

    fn instance_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
        let body = node.child_by_field_name("declarations");
        let signature = strip_where(&ctx.header_before(node, body));
        let name = node
            .child_by_field_name("patterns")
            .map(|patterns| ExtractCtx::normalize_sig(ctx.node_text(patterns)))
            .filter(|name| !name.is_empty())
            .or_else(|| ctx.field_text(node, "name").map(|name| name.trim().to_string()))
            .unwrap_or_else(|| signature.clone());
        let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
        let children = body
            .map(|body| declarations(body, ctx, NodeKind::Method, NodeKind::Method))
            .unwrap_or_default();
        OutlineNode::new(NodeKind::Impl, name, signature, true, start_line, end_line)
            .with_children(children)
    }

    fn data_node(node: Node<'_>, name: &str, ctx: &ExtractCtx<'_>) -> OutlineNode {
        let constructors = node.child_by_field_name("constructors");
        let kind = if constructors.is_some_and(has_record_constructor) {
            NodeKind::Struct
        } else {
            NodeKind::Enum
        };
        let signature = match constructors {
            Some(constructors) => slice_sig(ctx, node.start_byte(), constructors.end_byte()),
            None => ctx.first_line(node),
        };
        let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
        let children = match constructors {
            Some(constructors) if ctx.include_fields => data_fields(constructors, kind, ctx),
            _ => Vec::new(),
        };
        OutlineNode::new(kind, name, signature, true, start_line, end_line).with_children(children)
    }

    fn newtype_node(node: Node<'_>, name: &str, ctx: &ExtractCtx<'_>) -> OutlineNode {
        let signature = match node.child_by_field_name("constructor") {
            Some(constructor) => slice_sig(ctx, node.start_byte(), constructor.end_byte()),
            None => ctx.first_line(node),
        };
        let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
        OutlineNode::new(NodeKind::Struct, name, signature, true, start_line, end_line)
    }

    fn has_record_constructor(constructors: Node<'_>) -> bool {
        let mut cursor = constructors.walk();
        constructors
            .children(&mut cursor)
            .filter(|child| child.kind() == "data_constructor")
            .filter_map(|child| child.child_by_field_name("constructor"))
            .any(|inner| inner.kind() == "record")
    }

    fn data_fields(constructors: Node<'_>, kind: NodeKind, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        let mut cursor = constructors.walk();
        for declaration in constructors
            .children(&mut cursor)
            .filter(|child| child.kind() == "data_constructor")
        {
            let Some(inner) = declaration.child_by_field_name("constructor") else {
                continue;
            };
            match inner.kind() {
                "record" if kind == NodeKind::Struct => {
                    let Some(fields) = inner.child_by_field_name("fields") else {
                        continue;
                    };
                    let mut field_cursor = fields.walk();
                    for field in fields.children(&mut field_cursor) {
                        if field.kind() != "field" {
                            continue;
                        }
                        let Some(field_name) = field.child_by_field_name("name") else {
                            continue;
                        };
                        let (start_line, end_line) = ctx.line_span(field);
                        out.push(OutlineNode::new(
                            NodeKind::Field,
                            ctx.node_text(field_name).trim(),
                            ExtractCtx::normalize_sig(ctx.node_text(field)),
                            true,
                            start_line,
                            end_line,
                        ));
                    }
                }
                "prefix" if kind == NodeKind::Enum => {
                    let Some(variant) = inner.child_by_field_name("name") else {
                        continue;
                    };
                    let (start_line, end_line) = ctx.line_span(declaration);
                    out.push(OutlineNode::new(
                        NodeKind::Field,
                        ctx.node_text(variant).trim(),
                        ExtractCtx::normalize_sig(ctx.node_text(declaration)),
                        true,
                        start_line,
                        end_line,
                    ));
                }
                _ => {}
            }
        }
        out
    }

    /// Declaration name: the grammar names signatures/functions/binds with `name`.
    fn decl_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
        if let Some(name) = node.child_by_field_name("name") {
            return Some(ctx.node_text(name).trim().to_string());
        }
        // Infix definitions (`a == b = ...`) carry no `name` field; the operator is the symbol.
        if let Some(infix) = child_of_kind(node, "infix")
            && let Some(operator) = infix.child_by_field_name("operator")
        {
            return Some(ctx.node_text(operator).trim().to_string());
        }
        let text = ctx.node_text(node);
        let head = text.split("::").next()?.trim();
        (!head.is_empty()).then(|| head.to_string())
    }

    /// Span of a function, extended over both its signature and any attached doc comment.
    fn position_span(ctx: &ExtractCtx<'_>, anchor: Node<'_>, body: Option<Node<'_>>) -> (usize, usize) {
        let (start_line, _) = leading_span(ctx, anchor, is_doc_comment);
        let end_line = ctx.line_span(body.unwrap_or(anchor)).1;
        (start_line, end_line)
    }

    fn function_signature(
        signature: Option<Node<'_>>,
        body: Option<Node<'_>>,
        ctx: &ExtractCtx<'_>,
    ) -> String {
        match (signature, body) {
            (Some(signature), _) => ctx.header_before(signature, None),
            (None, Some(body)) => match body.child_by_field_name("match") {
                Some(match_node) => ctx
                    .header_before(body, Some(match_node))
                    .trim_end_matches('=')
                    .trim()
                    .to_string(),
                None => ctx.first_line(body),
            },
            (None, None) => String::new(),
        }
    }

    fn strip_where(signature: &str) -> String {
        signature.strip_suffix(" where").unwrap_or(signature).trim().to_string()
    }

    /// Haddock comment that documents the declaration below it.
    fn is_doc_comment(ctx: &ExtractCtx<'_>, node: Node<'_>) -> bool {
        let text = ctx.node_text(node).trim_start();
        match node.kind() {
            "haddock" => text.starts_with("-- |") || text.starts_with("--|"),
            "comment" => text.starts_with("{-|") || text.starts_with("{- |"),
            _ => false,
        }
    }

    /// Doc run the grammar parked on the sibling *before* `declarations`.
    ///
    /// tree-sitter-haskell attaches a doc comment that precedes the first declaration
    /// (after the last import, or after the module header when there is none) to that
    /// preceding node instead of to the declaration, so the run is recovered from its tail.
    fn carried_doc_start(container: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<(usize, usize)> {
        let previous = container.prev_sibling()?;
        let tail = match previous.kind() {
            "imports" => named_children(previous).last().copied()?,
            _ => previous,
        };
        let mut current = tail;
        let mut carried: Option<(usize, usize)> = None;
        loop {
            if !is_doc_comment(ctx, current) {
                break;
            }
            let (start, end) = ctx.line_span(current);
            if let Some((earliest_start, _)) = carried
                && end + 1 < earliest_start
            {
                break;
            }
            carried = Some((start, end));
            match current.prev_sibling() {
                Some(previous) => current = previous,
                None => break,
            }
        }
        carried
    }
}

mod ocaml {
    use tree_sitter::Node;

    use super::{child_of_kind, leading_span, named_children, slice_sig};
    use crate::lang::ExtractCtx;
    use crate::model::{NodeKind, OutlineNode};

    pub fn extract(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        walk_items(root, ctx, &mut out);
        out
    }

    fn push(out: &mut Vec<OutlineNode>, node: Option<OutlineNode>) {
        if let Some(node) = node {
            out.push(node);
        }
    }

    /// `compilation_unit`, `structure` and `signature` share one item vocabulary.
    fn walk_items(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let mut cursor = container.walk();
        for child in container.children(&mut cursor) {
            match child.kind() {
                "value_definition" => value_definitions(child, ctx, out),
                "type_definition" => type_definitions(child, ctx, out),
                "value_specification" => push(out, value_specification(child, ctx)),
                "exception_definition" => push(out, exception_definition(child, ctx)),
                "external" => push(out, external(child, ctx)),
                "module_definition" => push(out, module_definition(child, ctx)),
                "module_type_definition" => push(out, module_type_definition(child, ctx)),
                "class_definition" => push(out, class_definition(child, ctx)),
                "class_type_definition" => push(out, class_type_definition(child, ctx)),
                _ => {}
            }
        }
    }

    /// `let`/`let rec`, one node per `let_binding` (including `and` siblings).
    fn value_definitions(item: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let bindings: Vec<Node<'_>> = named_children(item)
            .into_iter()
            .filter(|child| child.kind() == "let_binding")
            .collect();
        // `rec` is an anonymous token, so it never shows up in `named_children`.
        let recursive = child_of_kind(item, "rec").is_some();

        for (index, binding) in bindings.iter().enumerate() {
            let Some(pattern) = binding.child_by_field_name("pattern") else {
                continue;
            };
            if pattern.kind() != "value_name" {
                continue;
            }
            let name = ctx.node_text(pattern).trim().to_string();
            if name.is_empty() {
                continue;
            }
            let body = binding.child_by_field_name("body");
            let kind = if is_function(*binding, body) {
                NodeKind::Fn
            } else {
                NodeKind::Const
            };
            let prefix = if index > 0 {
                "and"
            } else if recursive {
                "let rec"
            } else {
                "let"
            };
            let head = ctx.header_before(*binding, body);
            let head = head.trim_end_matches('=').trim();
            let signature = ExtractCtx::normalize_sig(&format!("{prefix} {head}"));
            let (start_line, end_line) = item_span(ctx, item, *binding, bindings.len(), index);
            out.push(OutlineNode::new(kind, name, signature, true, start_line, end_line));
        }
    }

    fn is_function(binding: Node<'_>, body: Option<Node<'_>>) -> bool {
        let has_parameters = named_children(binding)
            .iter()
            .any(|child| child.kind() == "parameter");
        has_parameters || body.is_some_and(|body| body.kind() == "fun_expression")
    }

    /// Span of one binding; the item itself carries the span when it has a single binding.
    fn item_span(
        ctx: &ExtractCtx<'_>,
        item: Node<'_>,
        binding: Node<'_>,
        binding_count: usize,
        index: usize,
    ) -> (usize, usize) {
        if index == 0 {
            let (start_line, _) = leading_span(ctx, item, is_doc_comment);
            let end_line = if binding_count == 1 {
                ctx.line_span(item).1
            } else {
                ctx.line_span(binding).1
            };
            (start_line, end_line)
        } else {
            ctx.line_span(binding)
        }
    }

    fn value_specification(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let children = named_children(node);
        let name = children.iter().find(|child| child.kind() == "value_name")?;
        let kind = if children.iter().any(|child| child.kind() == "function_type") {
            NodeKind::Fn
        } else {
            NodeKind::Const
        };
        let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
        Some(OutlineNode::new(
            kind,
            ctx.node_text(*name).trim(),
            ctx.first_line(node),
            true,
            start_line,
            end_line,
        ))
    }

    /// `type`/`and` bindings; record fields and variant constructors become children.
    fn type_definitions(item: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let bindings: Vec<Node<'_>> = named_children(item)
            .into_iter()
            .filter(|child| child.kind() == "type_binding")
            .collect();

        for (index, binding) in bindings.iter().enumerate() {
            let Some(name_node) = binding.child_by_field_name("name") else {
                continue;
            };
            let name = ctx.node_text(name_node).trim().to_string();
            let body = binding.child_by_field_name("body");
            let single_line = ctx.line_span(*binding).0 == ctx.line_span(*binding).1;
            let signature = match body {
                Some(body) if single_line && index == 0 => {
                    slice_sig(ctx, item.start_byte(), body.end_byte())
                }
                Some(body) if single_line => {
                    format!("and {}", slice_sig(ctx, binding.start_byte(), body.end_byte()))
                }
                _ => format!("type {name}"),
            };
            let children = match body {
                Some(body) if ctx.include_fields => type_fields(body, ctx),
                _ => Vec::new(),
            };
            let (start_line, end_line) = item_span(ctx, item, *binding, bindings.len(), index);
            out.push(
                OutlineNode::new(NodeKind::Type, name, signature, true, start_line, end_line)
                    .with_children(children),
            );
        }
    }

    fn type_fields(body: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        let mut cursor = body.walk();
        for child in body.children(&mut cursor) {
            let name_kind = match child.kind() {
                "constructor_declaration" => "constructor_name",
                "field_declaration" => "field_name",
                _ => continue,
            };
            let Some(name_node) = child_of_kind(child, name_kind) else {
                continue;
            };
            let (start_line, end_line) = ctx.line_span(child);
            out.push(OutlineNode::new(
                NodeKind::Field,
                ctx.node_text(name_node).trim(),
                ExtractCtx::normalize_sig(ctx.node_text(child)),
                true,
                start_line,
                end_line,
            ));
        }
        out
    }

    fn exception_definition(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let declaration = child_of_kind(node, "constructor_declaration")?;
        let name = child_of_kind(declaration, "constructor_name")?;
        let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
        Some(OutlineNode::new(
            NodeKind::Enum,
            ctx.node_text(name).trim(),
            ctx.first_line(node),
            true,
            start_line,
            end_line,
        ))
    }

    fn external(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = child_of_kind(node, "value_name")?;
        let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
        Some(OutlineNode::new(
            NodeKind::Fn,
            ctx.node_text(name).trim(),
            ctx.first_line(node),
            true,
            start_line,
            end_line,
        ))
    }

    fn module_definition(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let binding = child_of_kind(node, "module_binding")?;
        let name = ctx.field_text(binding, "name")?.trim().to_string();
        // `module M = struct ... end` names its body, `module M : sig ... end` does not.
        let body = binding
            .child_by_field_name("body")
            .or_else(|| child_of_kind(binding, "signature"));
        let mut children = Vec::new();
        if let Some(body) = body {
            walk_items(body, ctx, &mut children);
        }
        let signature = match body {
            Some(body) => header_signature(ctx, node, body),
            None => format!("module {name}"),
        };
        let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
        Some(
            OutlineNode::new(NodeKind::Module, name, signature, true, start_line, end_line)
                .with_children(children),
        )
    }

    fn module_type_definition(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let body = node.child_by_field_name("body");
        let mut children = Vec::new();
        if let Some(body) = body {
            walk_items(body, ctx, &mut children);
        }
        let signature = match body {
            Some(body) => header_signature(ctx, node, body),
            None => format!("module type {name}"),
        };
        let (start_line, end_line) = leading_span(ctx, node, is_doc_comment);
        Some(
            OutlineNode::new(NodeKind::Interface, name, signature, true, start_line, end_line)
                .with_children(children),
        )
    }

    /// Header of a `module`/`module type`/`class`/`class type` body, minus the `=` tail.
    fn header_signature(ctx: &ExtractCtx<'_>, item: Node<'_>, body: Node<'_>) -> String {
        ctx.header_before(item, Some(body))
            .trim_end_matches('=')
            .trim()
            .to_string()
    }

    fn class_definition(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let binding = child_of_kind(node, "class_binding")?;
        class_item(node, binding, "class", ctx)
    }

    fn class_type_definition(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let binding = child_of_kind(node, "class_type_binding")?;
        class_item(node, binding, "class type", ctx)
    }

    fn class_item(
        item: Node<'_>,
        binding: Node<'_>,
        keyword: &str,
        ctx: &ExtractCtx<'_>,
    ) -> Option<OutlineNode> {
        let name = ctx.field_text(binding, "name")?.trim().to_string();
        let body = binding.child_by_field_name("body");
        let mut children = Vec::new();
        if let Some(body) = body {
            class_members(body, ctx, &mut children);
        }
        let signature = match body {
            Some(body) => header_signature(ctx, item, body),
            None => format!("{keyword} {name}"),
        };
        let (start_line, end_line) = leading_span(ctx, item, is_doc_comment);
        Some(
            OutlineNode::new(NodeKind::Class, name, signature, true, start_line, end_line)
                .with_children(children),
        )
    }

    fn class_members(body: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let mut cursor = body.walk();
        for child in body.children(&mut cursor) {
            match child.kind() {
                "method_definition" | "method_specification" => {
                    let Some(name) = child
                        .child_by_field_name("name")
                        .or_else(|| child_of_kind(child, "method_name"))
                    else {
                        continue;
                    };
                    let body = child.child_by_field_name("body");
                    let signature = ctx
                        .header_before(child, body)
                        .trim_end_matches('=')
                        .trim()
                        .to_string();
                    let (start_line, end_line) = ctx.line_span(child);
                    out.push(OutlineNode::new(
                        NodeKind::Method,
                        ctx.node_text(name).trim(),
                        signature,
                        true,
                        start_line,
                        end_line,
                    ));
                }
                "instance_variable_definition" if ctx.include_fields => {
                    let Some(name) = child.child_by_field_name("name") else {
                        continue;
                    };
                    let (start_line, end_line) = ctx.line_span(child);
                    out.push(OutlineNode::new(
                        NodeKind::Field,
                        ctx.node_text(name).trim(),
                        ctx.first_line(child),
                        true,
                        start_line,
                        end_line,
                    ));
                }
                _ => {}
            }
        }
    }

    /// OCaml outer doc comment: `(** ... *)` documents the item below it.
    fn is_doc_comment(ctx: &ExtractCtx<'_>, node: Node<'_>) -> bool {
        if node.kind() != "comment" {
            return false;
        }
        let text = ctx.node_text(node).trim();
        text.starts_with("(**") && text.len() > 4
    }
}
