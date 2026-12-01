//! Kotlin, Scala, Ruby, PHP, Lua, and Dart structural extractors.

use tree_sitter::{Node, Tree};

use crate::lang::{ExtractCtx, Language};
use crate::model::OutlineNode;

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let root = tree.root_node();
    match ctx.language {
        Language::Kotlin => kotlin::extract(root, ctx),
        Language::Scala => scala::extract(root, ctx),
        Language::Ruby => ruby::extract(root, ctx),
        Language::Php => php::extract(root, ctx),
        Language::Lua => lua::extract(root, ctx),
        Language::Dart => dart::extract(root, ctx),
        _ => Vec::new(),
    }
}

/// Header decoration the span already shows, so it stays out of signatures.
const DECORATIONS: &[&str] = &["annotation", "attribute_list", "marker_annotation"];

/// Direct child of `kind`.
fn child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|child| child.kind() == kind)
}

/// Named children of `node`, in source order.
fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|child| child.is_named())
        .collect()
}

/// Children carrying `field`, in source order (`Order.empty` carries two `name` fields).
fn field_children<'t>(node: Node<'t>, field: &str) -> Vec<Node<'t>> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    if !cursor.goto_first_child() {
        return out;
    }
    loop {
        if cursor.field_name() == Some(field) {
            out.push(cursor.node());
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    out
}

/// Text of a `modifiers` child of `kind` (`private`, `data`, `const`, `abstract`).
fn modifier_text(node: Node<'_>, ctx: &ExtractCtx<'_>, kind: &str) -> Option<String> {
    let modifiers = child_of_kind(node, "modifiers")?;
    child_of_kind(modifiers, kind).map(|found| ctx.node_text(found).trim().to_string())
}

/// Byte offset where a declaration header starts: past leading annotations and attributes,
/// keeping semantic modifiers such as `private` or `sealed`.
fn header_start(node: Node<'_>) -> usize {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if DECORATIONS.contains(&child.kind()) {
            continue;
        }
        if child.kind() == "modifiers" {
            let mut inner = child.walk();
            match child.children(&mut inner).find(|inner| !DECORATIONS.contains(&inner.kind())) {
                Some(first) => return first.start_byte(),
                None => continue,
            }
        }
        return child.start_byte();
    }
    node.start_byte()
}

/// Collapsed single-line source text for `[start_byte, end_byte)` without trailing punctuation.
fn sig_between(ctx: &ExtractCtx<'_>, start_byte: usize, end_byte: usize) -> String {
    let start = start_byte.min(ctx.bytes.len());
    let end = end_byte.min(ctx.bytes.len()).max(start);
    let raw = ctx.source.get(start..end).unwrap_or("");
    let trimmed = raw
        .trim()
        .trim_end_matches(['{', ':', ';', '=', ','])
        .trim();
    ExtractCtx::normalize_sig(trimmed)
}

/// Header signature for a declaration, stopping at `body` when the grammar nests one.
fn decl_sig(ctx: &ExtractCtx<'_>, node: Node<'_>, body: Option<Node<'_>>) -> String {
    let start = header_start(node);
    let end = match body {
        Some(body) if body.start_byte() >= start => body.start_byte(),
        _ => node.end_byte(),
    };
    sig_between(ctx, start, end)
}

/// Kotlin: `class`/`data class`/`sealed class`, `object`, `companion object`, `interface`,
/// `enum class`, `fun`, `typealias`, and properties.
mod kotlin {
    use tree_sitter::Node;

    use super::{child_of_kind, decl_sig, modifier_text};
    use crate::lang::ExtractCtx;
    use crate::model::{NodeKind, OutlineNode};

    pub(super) fn extract(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        walk(root, ctx, false, &mut out);
        out
    }

    /// `in_type` marks a class/object body, where `fun` declares a method.
    fn walk(container: Node<'_>, ctx: &ExtractCtx<'_>, in_type: bool, out: &mut Vec<OutlineNode>) {
        let mut cursor = container.walk();
        for child in container.children(&mut cursor) {
            let found = match child.kind() {
                "class_declaration" | "object_declaration" | "companion_object" => {
                    type_declaration(child, ctx)
                }
                "function_declaration" => function(child, ctx, in_type),
                "property_declaration" => property(child, ctx),
                "type_alias" => type_alias(child, ctx),
                "enum_entry" => enum_entry(child, ctx),
                _ => None,
            };
            if let Some(node) = found {
                out.push(node);
            }
        }
    }

    /// Annotations sit inside `modifiers`, so the declaration span starts on them by itself.
    fn type_declaration(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let (kind, name) = if matches!(node.kind(), "object_declaration" | "companion_object") {
            (NodeKind::Module, companion_name(node, ctx))
        } else {
            let name = child_of_kind(node, "type_identifier").map(|id| ctx.node_text(id).trim().to_string())?;
            (class_kind(node, ctx), name)
        };
        let body = child_of_kind(node, "class_body").or_else(|| child_of_kind(node, "enum_class_body"));
        let mut children = Vec::new();
        if let Some(body) = body {
            walk(body, ctx, true, &mut children);
        }
        let (start, end) = ctx.decl_span(node, &[], false);
        Some(
            OutlineNode::new(kind, name, decl_sig(ctx, node, body), is_public(node, ctx), start, end)
                .with_children(children),
        )
    }

    /// `data class` is a value carrier like a struct; `object`/`companion object` are namespaces.
    fn class_kind(node: Node<'_>, ctx: &ExtractCtx<'_>) -> NodeKind {
        if child_of_kind(node, "interface").is_some() {
            return NodeKind::Interface;
        }
        if child_of_kind(node, "enum").is_some() {
            return NodeKind::Enum;
        }
        if modifier_text(node, ctx, "class_modifier").is_some_and(|text| text.contains("data")) {
            return NodeKind::Struct;
        }
        NodeKind::Class
    }

    fn companion_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
        child_of_kind(node, "type_identifier")
            .map_or_else(|| "Companion".to_string(), |id| ctx.node_text(id).trim().to_string())
    }

    fn function(node: Node<'_>, ctx: &ExtractCtx<'_>, in_type: bool) -> Option<OutlineNode> {
        let name = child_of_kind(node, "simple_identifier").map(|id| ctx.node_text(id).trim().to_string())?;
        let body = child_of_kind(node, "function_body");
        let kind = if in_type { NodeKind::Method } else { NodeKind::Fn };
        let (start, end) = ctx.decl_span(node, &[], false);
        Some(OutlineNode::new(kind, name, decl_sig(ctx, node, body), is_public(node, ctx), start, end))
    }

    /// `const val` is a compile-time constant and is always worth listing; other properties are
    /// fields and follow `include_fields`.
    fn property(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let is_const = modifier_text(node, ctx, "property_modifier").is_some();
        if !is_const && !ctx.include_fields {
            return None;
        }
        let declaration = child_of_kind(node, "variable_declaration")?;
        let name = child_of_kind(declaration, "simple_identifier").map(|id| ctx.node_text(id).trim().to_string())?;
        let kind = if is_const { NodeKind::Const } else { NodeKind::Field };
        let (start, end) = ctx.decl_span(node, &[], false);
        Some(OutlineNode::new(kind, name, decl_sig(ctx, node, None), is_public(node, ctx), start, end))
    }

    fn type_alias(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = child_of_kind(node, "type_identifier").map(|id| ctx.node_text(id).trim().to_string())?;
        let (start, end) = ctx.decl_span(node, &[], false);
        Some(OutlineNode::new(NodeKind::Type, name, decl_sig(ctx, node, None), true, start, end))
    }

    fn enum_entry(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        if !ctx.include_fields {
            return None;
        }
        let name = child_of_kind(node, "simple_identifier").map(|id| ctx.node_text(id).trim().to_string())?;
        let (start, end) = ctx.decl_span(node, &[], false);
        Some(OutlineNode::new(NodeKind::Field, name, decl_sig(ctx, node, None), true, start, end))
    }

    fn is_public(node: Node<'_>, ctx: &ExtractCtx<'_>) -> bool {
        !matches!(
            modifier_text(node, ctx, "visibility_modifier").as_deref(),
            Some("private" | "internal" | "protected")
        )
    }
}

/// Scala: `package`, `object`, `class`/`case class`, `trait`, `enum`, `def`, `type`, and
/// top-level `val`/`var` bindings.
mod scala {
    use tree_sitter::Node;

    use super::{decl_sig, modifier_text};
    use crate::lang::ExtractCtx;
    use crate::model::{NodeKind, OutlineNode};

    pub(super) fn extract(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        walk(root, ctx, false, &mut out);
        out
    }

    fn walk(container: Node<'_>, ctx: &ExtractCtx<'_>, in_type: bool, out: &mut Vec<OutlineNode>) {
        let mut cursor = container.walk();
        for child in container.children(&mut cursor) {
            let found = match child.kind() {
                "package_clause" => package(child, ctx),
                "object_definition" | "class_definition" | "trait_definition" | "enum_definition" => {
                    type_declaration(child, ctx)
                }
                "function_definition" | "function_declaration" => callable(child, ctx, in_type),
                "val_definition" | "var_definition" => binding(child, ctx, in_type),
                "type_definition" => type_definition(child, ctx),
                "simple_enum_case" => enum_case(child, ctx),
                "enum_case_definitions" => {
                    walk(child, ctx, true, out);
                    None
                }
                _ => None,
            };
            if let Some(node) = found {
                out.push(node);
            }
        }
    }

    /// Indentation-based bodies can end on the blank line below the last member.
    fn decl_lines(node: Node<'_>, ctx: &ExtractCtx<'_>) -> (usize, usize) {
        let (start, mut end) = ctx.decl_span(node, &[], false);
        while end > start && ctx.lines.get(end - 1).is_some_and(|line| line.trim().is_empty()) {
            end -= 1;
        }
        (start, end)
    }

    /// A file-scoped `package com.shop` clause has no body in the grammar, so it stays a leaf and
    /// the declarations after it remain top-level; a `package ... { }` block owns its members.
    fn package(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let body = node.child_by_field_name("body");
        let mut children = Vec::new();
        if let Some(body) = body {
            walk(body, ctx, false, &mut children);
        }
        let (start, end) = decl_lines(node, ctx);
        Some(
            OutlineNode::new(NodeKind::Module, name, decl_sig(ctx, node, body), true, start, end)
                .with_children(children),
        )
    }

    fn type_declaration(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let kind = match node.kind() {
            "object_definition" => NodeKind::Module,
            "trait_definition" => NodeKind::Trait,
            "enum_definition" => NodeKind::Enum,
            _ => NodeKind::Class,
        };
        let body = node.child_by_field_name("body");
        let mut children = Vec::new();
        if let Some(body) = body {
            walk(body, ctx, true, &mut children);
        }
        let (start, end) = decl_lines(node, ctx);
        Some(
            OutlineNode::new(kind, name, decl_sig(ctx, node, body), is_public(node, ctx), start, end)
                .with_children(children),
        )
    }

    fn callable(node: Node<'_>, ctx: &ExtractCtx<'_>, in_type: bool) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let body = node.child_by_field_name("body");
        let kind = if in_type { NodeKind::Method } else { NodeKind::Fn };
        let (start, end) = decl_lines(node, ctx);
        Some(OutlineNode::new(kind, name, decl_sig(ctx, node, body), is_public(node, ctx), start, end))
    }

    /// Top-level `val` is a constant binding and `var` a mutable one; members are fields either way.
    fn binding(node: Node<'_>, ctx: &ExtractCtx<'_>, in_type: bool) -> Option<OutlineNode> {
        if in_type && !ctx.include_fields {
            return None;
        }
        let pattern = node.child_by_field_name("pattern")?;
        if pattern.kind() != "identifier" {
            return None;
        }
        let name = ctx.node_text(pattern).trim().to_string();
        let kind = if in_type || node.kind() == "var_definition" {
            NodeKind::Field
        } else {
            NodeKind::Const
        };
        let (start, end) = decl_lines(node, ctx);
        Some(OutlineNode::new(kind, name, decl_sig(ctx, node, None), is_public(node, ctx), start, end))
    }

    fn type_definition(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let (start, end) = decl_lines(node, ctx);
        Some(OutlineNode::new(NodeKind::Type, name, decl_sig(ctx, node, None), true, start, end))
    }

    fn enum_case(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        if !ctx.include_fields {
            return None;
        }
        let name = ctx.field_text(node, "name")?.trim().to_string();
        // The grammar leaves `case` outside the case node, so the wrapper carries the full line.
        let anchor = node.parent().filter(|parent| parent.kind() == "enum_case_definitions").unwrap_or(node);
        let (start, end) = decl_lines(anchor, ctx);
        Some(OutlineNode::new(NodeKind::Field, name, decl_sig(ctx, anchor, None), true, start, end))
    }

    fn is_public(node: Node<'_>, ctx: &ExtractCtx<'_>) -> bool {
        modifier_text(node, ctx, "access_modifier")
            .is_none_or(|text| !text.starts_with("private") && !text.starts_with("protected"))
    }
}

/// Ruby: `module`, `class`, `def`/`def self.foo`, constants, and Rake/Gemfile DSL blocks.
mod ruby {
    use tree_sitter::Node;

    use super::decl_sig;
    use crate::lang::ExtractCtx;
    use crate::model::{NodeKind, OutlineNode};

    pub(super) fn extract(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        walk(root, ctx, false, &mut out);
        out
    }

    /// Walk a statement list, tracking `private`/`protected`/`public` sections and a pending
    /// `desc` string that documents the `task` below it.
    fn walk(container: Node<'_>, ctx: &ExtractCtx<'_>, in_type: bool, out: &mut Vec<OutlineNode>) {
        let mut public = true;
        let mut desc_start = None;
        let mut cursor = container.walk();
        for child in container.children(&mut cursor) {
            match child.kind() {
                "identifier" => {
                    public = match ctx.node_text(child).trim() {
                        "public" => true,
                        "private" | "protected" => false,
                        _ => public,
                    };
                    continue;
                }
                "call" if ctx.field_text(child, "method") == Some("desc") => {
                    desc_start = Some(ctx.line_span(child).0);
                    continue;
                }
                _ => {}
            }
            if let Some(node) = declaration(child, ctx, in_type, public, desc_start) {
                desc_start = None;
                out.push(node);
            }
        }
    }

    fn declaration(
        node: Node<'_>,
        ctx: &ExtractCtx<'_>,
        in_type: bool,
        public: bool,
        desc_start: Option<usize>,
    ) -> Option<OutlineNode> {
        match node.kind() {
            "module" => container(node, ctx, NodeKind::Module),
            "class" => container(node, ctx, NodeKind::Class),
            "method" if in_type => callable(node, ctx, NodeKind::Method, public, desc_start),
            // `def self.foo` is a module-level function rather than an instance method.
            "method" | "singleton_method" => callable(node, ctx, NodeKind::Fn, public, desc_start),
            "assignment" => constant(node, ctx),
            "call" => dsl_call(node, ctx, desc_start),
            _ => None,
        }
    }

    /// A bodyless `class Foo`/`module Foo` still ends on an `end` keyword outside its header.
    fn closing_end(node: Node<'_>) -> Option<Node<'_>> {
        let mut last = None;
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            last = Some(child);
        }
        last.filter(|last| last.kind() == "end")
    }

    /// RDoc convention: a contiguous `#` comment block directly above a declaration documents it.
    fn decl_lines(node: Node<'_>, ctx: &ExtractCtx<'_>) -> (usize, usize) {
        let (mut start, end) = ctx.line_span(node);
        let mut current = node;
        while let Some(sibling) = current.prev_sibling() {
            if sibling.kind() != "comment" {
                break;
            }
            let (sibling_start, sibling_end) = ctx.line_span(sibling);
            if sibling_end + 1 < start {
                break;
            }
            start = sibling_start;
            current = sibling;
        }
        (start, end)
    }

    fn container(node: Node<'_>, ctx: &ExtractCtx<'_>, kind: NodeKind) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let body = node.child_by_field_name("body");
        let mut children = Vec::new();
        if let Some(body) = body {
            walk(body, ctx, true, &mut children);
        }
        let (start, end) = decl_lines(node, ctx);
        let signature = decl_sig(ctx, node, body.or_else(|| closing_end(node)));
        Some(OutlineNode::new(kind, name, signature, true, start, end).with_children(children))
    }

    fn callable(
        node: Node<'_>,
        ctx: &ExtractCtx<'_>,
        kind: NodeKind,
        public: bool,
        desc_start: Option<usize>,
    ) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let body = node.child_by_field_name("body");
        let (start, end) = decl_lines(node, ctx);
        let start = desc_start.map_or(start, |desc| start.min(desc));
        let signature = decl_sig(ctx, node, body.or_else(|| closing_end(node)));
        Some(OutlineNode::new(kind, name, signature, public, start, end))
    }

    fn constant(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let target = node.child_by_field_name("left")?;
        if target.kind() != "constant" {
            return None;
        }
        let name = ctx.node_text(target).trim().to_string();
        let (start, end) = decl_lines(node, ctx);
        Some(OutlineNode::new(NodeKind::Const, name, decl_sig(ctx, node, None), true, start, end))
    }

    /// Rake/Gemfile DSL: `namespace :db do ... end` declares a namespace, `task :migrate do ... end`
    /// a runnable task. Only block forms are real definitions.
    fn dsl_call(node: Node<'_>, ctx: &ExtractCtx<'_>, desc_start: Option<usize>) -> Option<OutlineNode> {
        let kind = match ctx.field_text(node, "method")? {
            "namespace" => NodeKind::Module,
            "task" => NodeKind::Fn,
            _ => return None,
        };
        let block = node.child_by_field_name("block")?;
        let name = symbol_name(node, ctx)?;
        let mut children = Vec::new();
        if let Some(body) = block.child_by_field_name("body") {
            walk(body, ctx, true, &mut children);
        }
        let (start, end) = decl_lines(node, ctx);
        let start = desc_start.map_or(start, |desc| start.min(desc));
        Some(
            OutlineNode::new(kind, name, decl_sig(ctx, node, Some(block)), true, start, end)
                .with_children(children),
        )
    }

    /// Leading argument when it is a bare symbol (`task :migrate`).
    fn symbol_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
        let arguments = node.child_by_field_name("arguments")?;
        let mut cursor = arguments.walk();
        let first = arguments.children(&mut cursor).find(|child| child.is_named())?;
        if first.kind() != "simple_symbol" {
            return None;
        }
        Some(ctx.node_text(first).trim().trim_start_matches(':').to_string())
    }
}

/// PHP: `namespace`, `class`, `interface`, `trait`, `enum`, functions/methods, `const`, and
/// properties.
mod php {
    use tree_sitter::Node;

    use super::{child_of_kind, decl_sig};
    use crate::lang::ExtractCtx;
    use crate::model::{NodeKind, OutlineNode};

    pub(super) fn extract(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        walk(root, ctx, &mut out);
        out
    }

    fn walk(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let mut cursor = container.walk();
        for child in container.children(&mut cursor) {
            let found = match child.kind() {
                "namespace_definition" => namespace(child, ctx),
                "class_declaration" | "interface_declaration" | "trait_declaration" | "enum_declaration" => {
                    type_declaration(child, ctx)
                }
                "method_declaration" => callable(child, ctx, NodeKind::Method),
                "function_definition" => callable(child, ctx, NodeKind::Fn),
                "enum_case" => enum_case(child, ctx),
                "const_declaration" => {
                    constants(child, ctx, out);
                    None
                }
                "property_declaration" => {
                    fields(child, ctx, out);
                    None
                }
                _ => None,
            };
            if let Some(node) = found {
                out.push(node);
            }
        }
    }

    /// A semicolon-form `namespace Shop\Core;` has no body in the grammar, so it stays a leaf and
    /// the declarations after it remain top-level; a braced namespace owns its members.
    fn namespace(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let body = node.child_by_field_name("body");
        let mut children = Vec::new();
        if let Some(body) = body {
            walk(body, ctx, &mut children);
        }
        let (start, end) = ctx.decl_span(node, &[], false);
        Some(
            OutlineNode::new(NodeKind::Module, name, decl_sig(ctx, node, body), true, start, end)
                .with_children(children),
        )
    }

    fn type_declaration(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let kind = match node.kind() {
            "interface_declaration" => NodeKind::Interface,
            "trait_declaration" => NodeKind::Trait,
            "enum_declaration" => NodeKind::Enum,
            _ => NodeKind::Class,
        };
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let body = node.child_by_field_name("body");
        let mut children = Vec::new();
        if let Some(body) = body {
            walk(body, ctx, &mut children);
        }
        let (start, end) = ctx.decl_span(node, &[], false);
        Some(
            OutlineNode::new(kind, name, decl_sig(ctx, node, body), is_public(node, ctx), start, end)
                .with_children(children),
        )
    }

    fn callable(node: Node<'_>, ctx: &ExtractCtx<'_>, kind: NodeKind) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let body = node.child_by_field_name("body");
        let (start, end) = ctx.decl_span(node, &[], false);
        Some(OutlineNode::new(kind, name, decl_sig(ctx, node, body), is_public(node, ctx), start, end))
    }

    /// One `Const` per element: `const A = 1, B = 2;` declares two symbols on one statement.
    fn constants(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let public = is_public(node, ctx);
        let signature = decl_sig(ctx, node, None);
        let mut cursor = node.walk();
        for element in node.children(&mut cursor).filter(|child| child.kind() == "const_element") {
            let Some(name) = child_of_kind(element, "name") else {
                continue;
            };
            let (start, end) = ctx.line_span(element);
            out.push(OutlineNode::new(
                NodeKind::Const,
                ctx.node_text(name).trim(),
                signature.clone(),
                public,
                start,
                end,
            ));
        }
    }

    fn fields(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        if !ctx.include_fields {
            return;
        }
        let public = is_public(node, ctx);
        let signature = decl_sig(ctx, node, None);
        let mut cursor = node.walk();
        for element in node.children(&mut cursor).filter(|child| child.kind() == "property_element") {
            let Some(variable) = child_of_kind(element, "variable_name") else {
                continue;
            };
            let (start, end) = ctx.line_span(element);
            out.push(OutlineNode::new(
                NodeKind::Field,
                ctx.node_text(variable).trim().trim_start_matches('$'),
                signature.clone(),
                public,
                start,
                end,
            ));
        }
    }

    fn enum_case(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        if !ctx.include_fields {
            return None;
        }
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let (start, end) = ctx.decl_span(node, &[], false);
        Some(OutlineNode::new(NodeKind::Field, name, decl_sig(ctx, node, None), true, start, end))
    }

    fn is_public(node: Node<'_>, ctx: &ExtractCtx<'_>) -> bool {
        let Some(modifier) = child_of_kind(node, "visibility_modifier") else {
            return true;
        };
        !matches!(ctx.node_text(modifier).trim(), "private" | "protected")
    }
}

/// Lua: `function name(...)`, `local function name(...)`, `function M.foo(...)`,
/// `function M:bar(...)`, `M.fn = function(...)`, and module-level table/value assignments.
mod lua {
    use tree_sitter::Node;

    use super::{child_of_kind, decl_sig, named_children};
    use crate::lang::ExtractCtx;
    use crate::model::{NodeKind, OutlineNode};

    pub(super) fn extract(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        walk(root, ctx, &mut out);
        out
    }

    fn walk(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let mut cursor = container.walk();
        for child in container.children(&mut cursor) {
            match child.kind() {
                "function_declaration" => {
                    if let Some(node) = function(child, ctx) {
                        out.push(node);
                    }
                }
                "variable_declaration" => {
                    // `local x = ...` wraps the assignment together with the `local` keyword.
                    if let Some(assignment) = child_of_kind(child, "assignment_statement") {
                        binding(assignment, child, ctx, false, out);
                    }
                }
                "assignment_statement" => binding(child, child, ctx, true, out),
                _ => {}
            }
        }
    }

    fn function(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name_node = node.child_by_field_name("name")?;
        let name = ctx.node_text(name_node).trim().to_string();
        // The grammar surfaces `local` as a plain keyword child rather than a field.
        let local = child_of_kind(node, "local").is_some();
        // `function M:bar(...)` binds `self`, so it is a method; every other form is a function.
        let kind = if name_node.kind() == "method_index_expression" {
            NodeKind::Method
        } else {
            NodeKind::Fn
        };
        let body = node.child_by_field_name("body");
        let (start, end) = ctx.line_span(node);
        Some(OutlineNode::new(kind, name, decl_sig(ctx, node, body), !local, start, end))
    }

    /// `M.fn = function(...)` declares a function, `local M = {}` a module table, and anything else
    /// a module-level constant.
    fn binding(
        statement: Node<'_>,
        header: Node<'_>,
        ctx: &ExtractCtx<'_>,
        public: bool,
        out: &mut Vec<OutlineNode>,
    ) {
        let Some(targets) = child_of_kind(statement, "variable_list") else {
            return;
        };
        let Some(values) = child_of_kind(statement, "expression_list") else {
            return;
        };
        let values = named_children(values);
        let (start, _) = ctx.line_span(header);
        let (_, end) = ctx.line_span(statement);
        for (index, target) in named_children(targets).into_iter().enumerate() {
            let Some(value) = values.get(index).or_else(|| values.first()).copied() else {
                continue;
            };
            let kind = match value.kind() {
                "function_definition" => NodeKind::Fn,
                "table_constructor" if target.kind() == "identifier" => NodeKind::Module,
                _ => NodeKind::Const,
            };
            let body = if kind == NodeKind::Fn {
                value.child_by_field_name("body")
            } else {
                None
            };
            let name = ctx.node_text(target).trim().to_string();
            out.push(OutlineNode::new(kind, name, decl_sig(ctx, header, body), public, start, end));
        }
    }
}

/// Dart: `class`, `mixin`, `extension`, `enum`, `typedef`, functions/methods/constructors/
/// getters/setters, and top-level `const`/`final` bindings.
mod dart {
    use tree_sitter::Node;

    use super::{child_of_kind, decl_sig, field_children, named_children, sig_between};
    use crate::lang::ExtractCtx;
    use crate::model::{NodeKind, OutlineNode};

    /// `///` docs and `@override` markers are siblings of the declaration they document.
    const ATTRS: &[&str] = &["documentation_comment", "marker_annotation", "annotation"];

    pub(super) fn extract(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        walk(root, ctx, &mut out);
        out
    }

    fn walk(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let mut cursor = container.walk();
        for child in container.children(&mut cursor) {
            let found = match child.kind() {
                "class_definition" => type_declaration(child, ctx, NodeKind::Class),
                "mixin_declaration" => type_declaration(child, ctx, NodeKind::Trait),
                "extension_declaration" => type_declaration(child, ctx, NodeKind::Impl),
                "enum_declaration" => type_declaration(child, ctx, NodeKind::Enum),
                "type_alias" => type_declaration(child, ctx, NodeKind::Type),
                "method_signature" => method(child, ctx),
                "function_signature" => callable(child, ctx, NodeKind::Fn),
                "enum_constant" => enum_constant(child, ctx),
                "declaration" => {
                    declaration(child, ctx, out);
                    None
                }
                "const_builtin" | "final_builtin" => {
                    top_bindings(child, ctx, out);
                    None
                }
                _ => None,
            };
            if let Some(node) = found {
                out.push(node);
            }
        }
    }

    fn type_declaration(node: Node<'_>, ctx: &ExtractCtx<'_>, kind: NodeKind) -> Option<OutlineNode> {
        let name = type_name(node, ctx)?;
        let body = child_of_kind(node, "class_body").or_else(|| node.child_by_field_name("body"));
        let mut children = Vec::new();
        if let Some(body) = body {
            walk(body, ctx, &mut children);
        }
        let (start, end) = ctx.decl_span(node, ATTRS, false);
        let signature = decl_sig(ctx, node, body);
        Some(
            OutlineNode::new(kind, name.clone(), signature, is_public(&name), start, end)
                .with_children(children),
        )
    }

    fn type_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
        let name = match node.kind() {
            // The mixin keyword and name carry no field in the Dart grammar.
            "mixin_declaration" => child_of_kind(node, "identifier"),
            "type_alias" => child_of_kind(node, "type_identifier"),
            _ => node.child_by_field_name("name"),
        }?;
        Some(ctx.node_text(name).trim().to_string())
    }

    /// A `method_signature` wraps the concrete `function_signature`/`getter_signature`/
    /// `setter_signature`, and the body is a following sibling.
    fn method(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let signature = child_of_kind(node, "function_signature")
            .or_else(|| child_of_kind(node, "getter_signature"))
            .or_else(|| child_of_kind(node, "setter_signature"))
            .unwrap_or(node);
        let name = ctx.field_text(signature, "name")?.trim().to_string();
        let body = body_after(node);
        let (start, end) = member_span(node, body, ctx);
        Some(
            OutlineNode::new(
                NodeKind::Method,
                name.clone(),
                decl_sig(ctx, signature, None),
                is_public(&name),
                start,
                end,
            ),
        )
    }

    fn callable(node: Node<'_>, ctx: &ExtractCtx<'_>, kind: NodeKind) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let body = body_after(node);
        let (start, end) = member_span(node, body, ctx);
        Some(OutlineNode::new(kind, name.clone(), decl_sig(ctx, node, None), is_public(&name), start, end))
    }

    /// The grammar puts `function_body` in a node following the signature, not inside it.
    fn body_after(node: Node<'_>) -> Option<Node<'_>> {
        node.next_sibling().filter(|next| next.kind() == "function_body")
    }

    fn member_span(node: Node<'_>, body: Option<Node<'_>>, ctx: &ExtractCtx<'_>) -> (usize, usize) {
        let (start, _) = ctx.decl_span(node, ATTRS, false);
        let end = body.map_or_else(|| ctx.line_span(node).1, |body| ctx.line_span(body).1);
        (start, end)
    }

    /// Class members arrive either as constructor/field statements or as abstract signatures.
    fn declaration(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        if let Some(signature) = child_of_kind(node, "constructor_signature") {
            if let Some(name) = constructor_name(signature, ctx) {
                push_member(node, ctx, name, decl_sig(ctx, node, None), out);
            }
            return;
        }
        if let Some(signature) = child_of_kind(node, "function_signature") {
            if let Some(name) = ctx.field_text(signature, "name").map(|name| name.trim().to_string()) {
                push_member(node, ctx, name, decl_sig(ctx, signature, None), out);
            }
            return;
        }
        if ctx.include_fields {
            fields(node, ctx, out);
        }
    }

    /// A constructor or abstract method is wrapped in a declaration node that carries the full span.
    fn push_member(
        node: Node<'_>,
        ctx: &ExtractCtx<'_>,
        name: String,
        signature: String,
        out: &mut Vec<OutlineNode>,
    ) {
        let (start, end) = member_span(node, None, ctx);
        let public = is_public(&name);
        out.push(OutlineNode::new(NodeKind::Method, name, signature, public, start, end));
    }

    /// `Order(this.id)` stays `Order`; a named constructor such as `Order.empty()` is `empty`.
    fn constructor_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
        let parts = field_children(node, "name");
        let last = parts.last()?;
        Some(ctx.node_text(*last).trim().to_string())
    }

    fn fields(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let signature = decl_sig(ctx, node, None);
        for child in named_children(node) {
            // A shared declaration groups its declarators in a `..._list` node.
            let elements = match child.kind() {
                "static_final_declaration_list" | "initialized_identifier_list" => named_children(child),
                "static_final_declaration" | "initialized_identifier" => vec![child],
                _ => continue,
            };
            for element in elements {
                let Some(name) = child_of_kind(element, "identifier") else {
                    continue;
                };
                let name = ctx.node_text(name).trim().to_string();
                let (start, end) = ctx.line_span(element);
                out.push(OutlineNode::new(
                    NodeKind::Field,
                    name.clone(),
                    signature.clone(),
                    is_public(&name),
                    start,
                    end,
                ));
            }
        }
    }

    /// `const int maxItems = 100;` is a flat sibling run - keyword, type, declaration list, `;` -
    /// so the list is found by scanning forward and the signature spans the whole statement.
    fn top_bindings(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let mut current = node.next_sibling();
        while let Some(sibling) = current {
            if sibling.kind() == ";" {
                break;
            }
            if sibling.kind() == "static_final_declaration_list" {
                let signature = sig_between(ctx, node.start_byte(), sibling.end_byte());
                for element in named_children(sibling) {
                    let Some(name) = child_of_kind(element, "identifier") else {
                        continue;
                    };
                    let name = ctx.node_text(name).trim().to_string();
                    let (start, end) = ctx.line_span(element);
                    out.push(OutlineNode::new(
                        NodeKind::Const,
                        name.clone(),
                        signature.clone(),
                        is_public(&name),
                        start,
                        end,
                    ));
                }
                return;
            }
            current = sibling.next_sibling();
        }
    }

    fn enum_constant(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        if !ctx.include_fields {
            return None;
        }
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let (start, end) = ctx.decl_span(node, ATTRS, false);
        Some(OutlineNode::new(NodeKind::Field, name, decl_sig(ctx, node, None), true, start, end))
    }

    /// Dart marks library-private declarations with a leading underscore.
    fn is_public(name: &str) -> bool {
        !name.starts_with('_')
    }
}
