//! Systems, scientific, and GPU shader extractors: Zig, Julia, R, WGSL, GLSL.
//!
//! Node shapes here were verified against the Helix-pinned grammars rather than assumed:
//! Zig wraps container types in a `variable_declaration`, Julia docstrings are
//! `string_literal` siblings (not comments), and GLSL reuses the C grammar, so globals land
//! in `declaration` while uniform/interface blocks carry a bare `identifier` before their
//! `field_declaration_list`.
//!
//! Julia quirk: a docstring written directly after an expression statement can be absorbed
//! into it as a `juxtaposition_expression`, in which case it belongs to that statement and
//! is not attached to the declaration below.
//!
//! Known grammar gaps (not extractor bugs): the bundled WGSL grammar has no `alias` or
//! `const` keyword tokens, so those declarations surface as `ERROR` nodes and are skipped;
//! `override` and `var<...>` globals parse and are extracted as constants.

use tree_sitter::{Node, Tree};

use crate::lang::{ExtractCtx, Language};
use crate::model::{NodeKind, OutlineNode};

/// WGSL keeps `@vertex` / `@group(0)` attributes inside the declaration node; listing the
/// kind keeps `decl_span` correct if the grammar ever moves them to siblings.
const WGSL_ATTR_KINDS: &[&str] = &["attribute"];

/// R6 class member sections, in the order R6Class accepts them.
const R6_SECTIONS: [&str; 3] = ["public", "private", "active"];

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    match ctx.language {
        Language::Zig => zig::extract(tree, ctx),
        Language::Julia => julia::extract(tree, ctx),
        Language::R => r_lang::extract(tree, ctx),
        Language::Wgsl => wgsl::extract(tree, ctx),
        Language::Glsl => glsl::extract(tree, ctx),
        _ => unreachable!("systems_sci_gpu extractor called for {:?}", ctx.language),
    }
}

fn has_child_kind(node: Node<'_>, kind: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| child.kind() == kind)
}

fn named_child_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).find(|child| child.kind() == kind)
}

fn named_child_of_kinds<'a>(node: Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).find(|child| kinds.contains(&child.kind()))
}

fn descendant_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == kind {
            return Some(child);
        }
        if let Some(found) = descendant_of_kind(child, kind) {
            return Some(found);
        }
    }
    None
}

fn descendant_of_kinds<'a>(node: Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if kinds.contains(&child.kind()) {
            return Some(child);
        }
        if let Some(found) = descendant_of_kinds(child, kinds) {
            return Some(found);
        }
    }
    None
}

/// Header text of a container/global declaration: the slice up to the opening brace, or the
/// first line when there is none, without the trailing `{` / `;`.
fn container_header(ctx: &ExtractCtx<'_>, node: Node<'_>) -> String {
    let text = ctx.node_text(node);
    let head = match text.find('{') {
        Some(index) => &text[..index],
        None => text.lines().next().unwrap_or(""),
    };
    ExtractCtx::normalize_sig(head.trim().trim_end_matches(';').trim_end_matches('{').trim())
}

fn normalize_slice(ctx: &ExtractCtx<'_>, start: usize, end: usize) -> String {
    let raw = ctx.source.get(start.min(end)..end).unwrap_or("");
    ExtractCtx::normalize_sig(raw.trim())
}

mod zig {
    use super::*;

    pub(super) fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        let root = tree.root_node();
        let mut cursor = root.walk();
        for child in root.named_children(&mut cursor) {
            let node = match child.kind() {
                "variable_declaration" => extract_binding(child, ctx),
                "function_declaration" => extract_function(child, ctx, NodeKind::Fn),
                "test_declaration" => extract_test(child, ctx),
                _ => None,
            };
            out.extend(node);
        }
        out
    }

    /// `const NAME = <value>` bindings; container types nest their members.
    ///
    /// Zig models these as `variable_declaration` nodes with an anonymous `const` or `var`
    /// token. Only `const` bindings are declarations; `var` globals are mutable state and
    /// are skipped.
    fn extract_binding(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        if !has_child_kind(node, "const") {
            return None;
        }
        let name = ctx.node_text(named_child_of_kind(node, "identifier")?).trim().to_string();
        let (start_line, end_line) = ctx.decl_span(node, &[], false);
        let public = has_child_kind(node, "pub");
        // A plain binding keeps its first line intact (`const Fail = error{OutOfMemory}`);
        // a container binding is cut at the brace so the members stay out of it.
        let Some(container) =
            named_child_of_kinds(node, &["struct_declaration", "enum_declaration", "union_declaration"])
        else {
            let signature = ctx.first_line(node).trim_end_matches(';').trim().to_string();
            return Some(OutlineNode::new(
                NodeKind::Const,
                name,
                signature,
                public,
                start_line,
                end_line,
            ));
        };
        let signature = container_header(ctx, node);
        let kind = match container.kind() {
            "enum_declaration" => NodeKind::Enum,
            // `union(enum)` is a tagged union: an enum whose payload variants carry a type.
            "union_declaration" if has_child_kind(container, "enum") => NodeKind::Enum,
            _ => NodeKind::Struct,
        };
        let children = container_members(container, ctx);
        Some(
            OutlineNode::new(kind, name, signature, public, start_line, end_line)
                .with_children(children),
        )
    }

    /// Struct members: methods always, data fields only under `include_fields`.
    fn container_members(container: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        let mut cursor = container.walk();
        for child in container.named_children(&mut cursor) {
            let node = match child.kind() {
                "function_declaration" => extract_function(child, ctx, NodeKind::Method),
                "container_field" if ctx.include_fields => extract_member(child, ctx),
                _ => None,
            };
            out.extend(node);
        }
        out
    }

    fn extract_member(member: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        // Enum variants (and payload-less union tags) have no `name` field: the grammar
        // stores the variant identifier in `type`.
        let name = ctx
            .field_text(member, "name")
            .or_else(|| ctx.field_text(member, "type"))?
            .trim()
            .to_string();
        let (start_line, end_line) = ctx.line_span(member);
        let signature = ctx.first_line(member).trim_end_matches(',').trim().to_string();
        Some(OutlineNode::new(
            NodeKind::Field,
            name,
            signature,
            true,
            start_line,
            end_line,
        ))
    }

    fn extract_function(
        node: Node<'_>,
        ctx: &ExtractCtx<'_>,
        kind: NodeKind,
    ) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let (start_line, end_line) = ctx.decl_span(node, &[], false);
        let signature = ctx.header_before(node, node.child_by_field_name("body"));
        Some(OutlineNode::new(
            kind,
            name,
            signature,
            has_child_kind(node, "pub"),
            start_line,
            end_line,
        ))
    }

    /// `test "description" { .. }`: the description is the declaration's only name.
    fn extract_test(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let label = named_child_of_kind(node, "string")?;
        let name = match named_child_of_kind(label, "string_content") {
            Some(content) => ctx.node_text(content).to_string(),
            None => ctx.node_text(label).trim_matches('"').to_string(),
        };
        if name.is_empty() {
            return None;
        }
        let (start_line, end_line) = ctx.decl_span(node, &[], false);
        let signature = ctx.first_line(node);
        Some(OutlineNode::new(
            NodeKind::Fn,
            name,
            signature,
            true,
            start_line,
            end_line,
        ))
    }
}

mod julia {
    use super::*;

    pub(super) fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        collect_items(tree.root_node(), ctx, &mut out);
        out
    }

    fn collect_items(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let mut cursor = container.walk();
        for child in container.named_children(&mut cursor) {
            out.extend(extract_item(child, child, ctx));
        }
    }

    /// `span` is the node whose lines the declaration occupies: the definition itself, or
    /// the wrapping `macrocall_expression` for `@inline function ..`.
    fn extract_item(definition: Node<'_>, span: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        match definition.kind() {
            "module_definition" => extract_module(definition, span, ctx),
            "struct_definition" => extract_struct(definition, span, ctx),
            "abstract_definition" | "primitive_definition" => extract_type(definition, span, ctx),
            // Short-form `f(x) = ..` and `function f(x) .. end` share the `name`,
            // `parameters` and `return_type` fields.
            "function_definition" | "short_function_definition" => {
                extract_function(definition, span, ctx)
            }
            "macro_definition" => extract_macro(definition, span, ctx),
            "const_statement" => extract_const(definition, span, ctx),
            "macrocall_expression" => {
                // `@inline function f() ..`: the macro call is the declaration's span so
                // the attribute line travels with the item, as with Python decorators.
                let inner = descendant_of_kinds(
                    definition,
                    &[
                        "function_definition",
                        "short_function_definition",
                        "struct_definition",
                        "macro_definition",
                    ],
                )?;
                extract_item(inner, definition, ctx)
            }
            _ => None,
        }
    }

    fn extract_module(definition: Node<'_>, span: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(definition, "name")?.trim().to_string();
        let (start_line, end_line) = doc_span(ctx, span);
        let keyword = if has_child_kind(definition, "baremodule") {
            "baremodule"
        } else {
            "module"
        };
        let mut children = Vec::new();
        collect_items(definition, ctx, &mut children);
        Some(
            OutlineNode::new(
                NodeKind::Module,
                name.clone(),
                format!("{keyword} {name}"),
                true,
                start_line,
                end_line,
            )
            .with_children(children),
        )
    }

    fn extract_struct(definition: Node<'_>, span: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(definition, "name")?.trim().to_string();
        let (start_line, end_line) = doc_span(ctx, span);
        let signature = struct_header(definition, ctx);
        let mut children = Vec::new();
        if ctx.include_fields {
            struct_fields(definition, ctx, &mut children);
        }
        Some(
            OutlineNode::new(NodeKind::Struct, name, signature, true, start_line, end_line)
                .with_children(children),
        )
    }

    fn extract_type(definition: Node<'_>, span: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(definition, "name")?.trim().to_string();
        let (start_line, end_line) = doc_span(ctx, span);
        let signature = type_header(definition, ctx);
        Some(OutlineNode::new(
            NodeKind::Type,
            name,
            signature,
            true,
            start_line,
            end_line,
        ))
    }

    fn extract_function(definition: Node<'_>, span: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name_node = definition.child_by_field_name("name")?;
        let name = ExtractCtx::normalize_sig(ctx.node_text(name_node));
        if name.is_empty() {
            return None;
        }
        let (start_line, end_line) = doc_span(ctx, span);
        let signature = function_header(definition, ctx);
        Some(OutlineNode::new(
            NodeKind::Fn,
            name,
            signature,
            true,
            start_line,
            end_line,
        ))
    }

    fn extract_macro(definition: Node<'_>, span: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(definition, "name")?.trim().to_string();
        let (start_line, end_line) = doc_span(ctx, span);
        let signature = function_header(definition, ctx);
        Some(OutlineNode::new(
            NodeKind::Macro,
            name,
            signature,
            true,
            start_line,
            end_line,
        ))
    }

    fn extract_const(definition: Node<'_>, span: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let assignment = named_child_of_kind(definition, "assignment")?;
        let target = assignment.named_child(0)?;
        let name = match target.kind() {
            // `const A::Int = 1` annotates the binding: the identifier is nested.
            "identifier" => ctx.node_text(target).trim().to_string(),
            _ => ctx.node_text(descendant_of_kind(target, "identifier")?).trim().to_string(),
        };
        if name.is_empty() {
            return None;
        }
        let (start_line, end_line) = doc_span(ctx, span);
        let signature = ctx.first_line(definition).trim_end_matches(';').trim().to_string();
        Some(OutlineNode::new(
            NodeKind::Const,
            name,
            signature,
            true,
            start_line,
            end_line,
        ))
    }

    /// Struct members are `typed_expression` (`x::T`) or bare `identifier` (`y`).
    fn struct_fields(definition: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let name_id = definition.child_by_field_name("name").map(|node| node.id());
        let mut cursor = definition.walk();
        for child in definition.named_children(&mut cursor) {
            if Some(child.id()) == name_id {
                continue;
            }
            let name = match child.kind() {
                "typed_expression" => child
                    .named_child(0)
                    .map(|inner| ctx.node_text(inner).trim().to_string()),
                "identifier" => Some(ctx.node_text(child).trim().to_string()),
                _ => None,
            };
            let Some(name) = name.filter(|name| !name.is_empty()) else {
                continue;
            };
            let (start_line, end_line) = ctx.line_span(child);
            let signature = ExtractCtx::normalize_sig(ctx.node_text(child));
            out.push(OutlineNode::new(
                NodeKind::Field,
                name,
                signature,
                true,
                start_line,
                end_line,
            ));
        }
    }

    /// `function f(x::T)::R where T` keeps its parameter list, return type and `where`
    /// clause; bodies start after them (multi-line parameter lists stay one line).
    fn function_header(definition: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
        let mut end = definition.start_byte();
        for field in ["parameters", "return_type"] {
            if let Some(node) = definition.child_by_field_name(field) {
                end = end.max(node.end_byte());
            }
        }
        let mut cursor = definition.walk();
        for child in definition.named_children(&mut cursor) {
            if matches!(child.kind(), "where_clause" | "type_parameter_list") {
                end = end.max(child.end_byte());
            }
        }
        normalize_slice(ctx, definition.start_byte(), end)
    }

    /// `struct Point{T} <: AbstractPoint{T}`.
    fn struct_header(definition: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
        let mut end = definition
            .child_by_field_name("name")
            .map_or(definition.start_byte(), |node| node.end_byte());
        let mut cursor = definition.walk();
        for child in definition.named_children(&mut cursor) {
            if matches!(child.kind(), "type_parameter_list" | "type_clause") {
                end = end.max(child.end_byte());
            }
        }
        normalize_slice(ctx, definition.start_byte(), end)
    }

    /// `abstract type Shape` / `primitive type Flag 8`: everything before the trailing `end`.
    fn type_header(definition: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
        let mut end = definition.start_byte();
        let mut cursor = definition.walk();
        for child in definition.named_children(&mut cursor) {
            end = end.max(child.end_byte());
        }
        normalize_slice(ctx, definition.start_byte(), end)
    }

    /// Julia docstrings are `string_literal` siblings, not comments; a contiguous
    /// triple-quoted string directly above a declaration documents it.
    fn doc_span(ctx: &ExtractCtx<'_>, span: Node<'_>) -> (usize, usize) {
        let (mut start_line, end_line) = ctx.line_span(span);
        let mut current = span;
        while let Some(previous) = current.prev_sibling() {
            // Julia inserts anonymous newline tokens between statements.
            if !previous.is_named() {
                current = previous;
                continue;
            }
            let (previous_start, previous_end) = ctx.line_span(previous);
            if previous_end + 1 < start_line || previous.kind() != "string_literal" {
                break;
            }
            start_line = previous_start;
            current = previous;
        }
        (start_line, end_line)
    }
}

mod r_lang {
    use super::*;

    pub(super) fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        let root = tree.root_node();
        let mut cursor = root.walk();
        for child in root.named_children(&mut cursor) {
            let node = match child.kind() {
                "left_assignment" | "equals_assignment" => extract_assignment(child, ctx),
                // S4/R6 classes are usually declared by a bare `setClass(..)` call.
                "call" => extract_bare_call(child, ctx),
                "comment" => extract_section(child, ctx),
                _ => None,
            };
            out.extend(node);
        }
        out
    }

    fn extract_assignment(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name_node = node.child_by_field_name("name")?;
        let value = node.child_by_field_name("value")?;
        let name = binding_name(ctx, name_node)?;
        // The two assignment kinds this extractor accepts map 1:1 to their operator.
        let operator = if node.kind() == "equals_assignment" { "=" } else { "<-" };
        let (start_line, end_line) = roxygen_span(ctx, node);
        match value.kind() {
            "function_definition" | "lambda_function" => {
                let signature = format!("{name} {operator} {}", function_signature(ctx, value));
                Some(OutlineNode::new(
                    NodeKind::Fn,
                    name,
                    signature,
                    true,
                    start_line,
                    end_line,
                ))
            }
            "call" if class_constructor(ctx, value).is_some() => {
                // The match guard above proved the constructor.
                let constructor = class_constructor(ctx, value)?;
                build_class(ctx, &name, Some(operator), constructor, value, start_line, end_line)
            }
            _ => {
                let signature = const_signature(ctx, &name, operator, value);
                Some(OutlineNode::new(
                    NodeKind::Const,
                    name,
                    signature,
                    true,
                    start_line,
                    end_line,
                ))
            }
        }
    }

    /// Bare `setClass("Person", ..)` / `R6Class("Person", ..)` calls.
    fn extract_bare_call(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let constructor = class_constructor(ctx, node)?;
        let name = string_argument(ctx, node)?.trim_matches('"').to_string();
        if name.is_empty() {
            return None;
        }
        let (start_line, end_line) = roxygen_span(ctx, node);
        build_class(ctx, &name, None, constructor, node, start_line, end_line)
    }

    fn build_class(
        ctx: &ExtractCtx<'_>,
        name: &str,
        operator: Option<&str>,
        constructor: ClassConstructor,
        call: Node<'_>,
        start_line: usize,
        end_line: usize,
    ) -> Option<OutlineNode> {
        let label = string_argument(ctx, call);
        let function = ctx.field_text(call, "function")?.trim();
        let signature = match (operator, label) {
            (Some(operator), Some(label)) => format!("{name} {operator} {function}({label})"),
            (Some(operator), None) => format!("{name} {operator} {function}()"),
            (None, Some(label)) => format!("{function}({label})"),
            (None, None) => format!("{function}()"),
        };
        let children = match constructor {
            ClassConstructor::R6 => r6_members(call, ctx),
            ClassConstructor::S4 => s4_fields(call, ctx),
        };
        Some(
            OutlineNode::new(
                NodeKind::Class,
                name.to_string(),
                signature,
                true,
                start_line,
                end_line,
            )
            .with_children(children),
        )
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ClassConstructor {
        R6,
        S4,
    }

    /// `public`/`private`/`active` lists of an `R6Class(..)` call. Methods are always
    /// listed; plain members only under `include_fields`. Private members are not public.
    fn r6_members(call: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        let Some(arguments) = descendant_of_kind(call, "arguments") else {
            return out;
        };
        let mut cursor = arguments.walk();
        for argument in arguments.named_children(&mut cursor) {
            if argument.kind() != "default_argument" {
                continue;
            }
            let Some(section) = ctx.field_text(argument, "name") else {
                continue;
            };
            if !R6_SECTIONS.contains(&section) {
                continue;
            }
            let Some(list) = argument.child_by_field_name("value") else {
                continue;
            };
            if call_name(ctx, list).as_deref() != Some("list") {
                continue;
            }
            collect_list_members(list, section == "public", ctx, &mut out);
        }
        out
    }

    fn collect_list_members(
        list: Node<'_>,
        public: bool,
        ctx: &ExtractCtx<'_>,
        out: &mut Vec<OutlineNode>,
    ) {
        let Some(arguments) = descendant_of_kind(list, "arguments") else {
            return;
        };
        let mut cursor = arguments.walk();
        for member in arguments.named_children(&mut cursor) {
            if member.kind() != "default_argument" {
                continue;
            }
            let Some(name) = ctx.field_text(member, "name") else {
                continue;
            };
            let Some(value) = member.child_by_field_name("value") else {
                continue;
            };
            let kind = match value.kind() {
                "function_definition" | "lambda_function" => NodeKind::Method,
                _ if ctx.include_fields => NodeKind::Field,
                _ => continue,
            };
            let (start_line, end_line) = roxygen_span(ctx, member);
            let signature = format!("{name} = {}", member_value_signature(ctx, value));
            out.push(OutlineNode::new(
                kind,
                name.trim(),
                signature,
                public,
                start_line,
                end_line,
            ));
        }
    }

    /// S4 `setClass("Person", representation(name = "character"))` slots.
    fn s4_fields(call: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        if !ctx.include_fields {
            return out;
        }
        // `representation(name = "character")` and `slots = c(name = "character")`
        // are the two spellings of an S4 slot list.
        let Some(slots) = descendant_with_call_name(call, ctx, "representation")
            .or_else(|| slots_argument(call, ctx))
        else {
            return out;
        };
        let Some(arguments) = descendant_of_kind(slots, "arguments") else {
            return out;
        };
        let mut cursor = arguments.walk();
        for slot in arguments.named_children(&mut cursor) {
            if slot.kind() != "default_argument" {
                continue;
            }
            let Some(name) = ctx.field_text(slot, "name") else {
                continue;
            };
            let (start_line, end_line) = ctx.line_span(slot);
            let signature = ExtractCtx::normalize_sig(ctx.node_text(slot));
            out.push(OutlineNode::new(
                NodeKind::Field,
                name.trim(),
                signature,
                true,
                start_line,
                end_line,
            ));
        }
        out
    }

    fn slots_argument<'a>(call: Node<'a>, ctx: &ExtractCtx<'_>) -> Option<Node<'a>> {
        let arguments = descendant_of_kind(call, "arguments")?;
        let mut cursor = arguments.walk();
        let slot = arguments
            .named_children(&mut cursor)
            .find(|argument| {
                argument.kind() == "default_argument"
                    && ctx.field_text(*argument, "name") == Some("slots")
            })?;
        let value = slot.child_by_field_name("value")?;
        (call_name(ctx, value).as_deref() == Some("c")).then_some(value)
    }

    fn class_constructor(ctx: &ExtractCtx<'_>, call: Node<'_>) -> Option<ClassConstructor> {
        match call_name(ctx, call)?.as_str() {
            "R6Class" => Some(ClassConstructor::R6),
            "setClass" => Some(ClassConstructor::S4),
            _ => None,
        }
    }

    /// Final path segment of the called function: `R6::R6Class` -> `R6Class`.
    fn call_name(ctx: &ExtractCtx<'_>, call: Node<'_>) -> Option<String> {
        let function = ctx.field_text(call, "function")?.trim();
        let tail = function.rsplit("::").next().unwrap_or(function).trim();
        Some(tail.to_string())
    }

    fn descendant_with_call_name<'a>(
        node: Node<'a>,
        ctx: &ExtractCtx<'_>,
        wanted: &str,
    ) -> Option<Node<'a>> {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "call" && call_name(ctx, child).as_deref() == Some(wanted) {
                return Some(child);
            }
            if let Some(found) = descendant_with_call_name(child, ctx, wanted) {
                return Some(found);
            }
        }
        None
    }

    fn string_argument<'a>(ctx: &ExtractCtx<'a>, call: Node<'_>) -> Option<&'a str> {
        let arguments = descendant_of_kind(call, "arguments")?;
        let first = arguments.named_child(0)?;
        (first.kind() == "string").then(|| ctx.node_text(first))
    }

    fn binding_name(ctx: &ExtractCtx<'_>, node: Node<'_>) -> Option<String> {
        // Backtick-quoted and string binding names both carry their own delimiters.
        let raw = ctx.node_text(node).trim();
        let name = raw.trim_matches(|ch| ch == '"' || ch == '`').trim();
        (!name.is_empty()).then(|| name.to_string())
    }

    fn function_signature(ctx: &ExtractCtx<'_>, value: Node<'_>) -> String {
        let parameters = descendant_of_kind(value, "formal_parameters")
            .map_or_else(|| "()".to_string(), |node| ctx.node_text(node).to_string());
        match value.kind() {
            "lambda_function" => format!("\\{}", ExtractCtx::normalize_sig(&parameters)),
            _ => format!("function{}", ExtractCtx::normalize_sig(&parameters)),
        }
    }

    fn member_value_signature(ctx: &ExtractCtx<'_>, value: Node<'_>) -> String {
        match value.kind() {
            "function_definition" | "lambda_function" => function_signature(ctx, value),
            _ => const_value_text(ctx, value),
        }
    }

    fn const_signature(ctx: &ExtractCtx<'_>, name: &str, operator: &str, value: Node<'_>) -> String {
        let text = const_value_text(ctx, value);
        if text.is_empty() {
            return format!("{name} {operator}");
        }
        format!("{name} {operator} {text}")
    }

    /// Inline short single-line values; longer expressions collapse to an ellipsis.
    fn const_value_text(ctx: &ExtractCtx<'_>, value: Node<'_>) -> String {
        let text = ExtractCtx::normalize_sig(ctx.node_text(value));
        let single_line = value.start_position().row == value.end_position().row;
        if single_line && text.chars().count() <= 48 {
            text
        } else {
            "…".to_string()
        }
    }

    /// `# ---- Section ----` and `#### Section` banners become flat section headings.
    fn extract_section(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let text = ctx.node_text(node).trim_end();
        let title = section_title(text)?;
        let (start_line, end_line) = ctx.line_span(node);
        Some(OutlineNode::new(
            NodeKind::Heading,
            title,
            text.trim().to_string(),
            true,
            start_line,
            end_line,
        ))
    }

    fn section_title(text: &str) -> Option<String> {
        let hashes = text.chars().take_while(|ch| *ch == '#').count();
        let body = text.get(hashes..)?.trim();
        if hashes >= 4 {
            let title = body.trim_end_matches('#').trim();
            return (!title.is_empty()).then(|| ExtractCtx::normalize_sig(title));
        }
        if hashes == 1 && body.starts_with("---") && body.ends_with("---") {
            let title = body.trim_matches('-').trim();
            return (!title.is_empty()).then(|| ExtractCtx::normalize_sig(title));
        }
        None
    }

    /// Roxygen (`#'`) blocks document the binding below them.
    fn roxygen_span(ctx: &ExtractCtx<'_>, node: Node<'_>) -> (usize, usize) {
        let (mut start_line, end_line) = ctx.line_span(node);
        let mut current = node;
        while let Some(previous) = current.prev_sibling() {
            // R also places anonymous newline tokens between top-level statements.
            if !previous.is_named() {
                current = previous;
                continue;
            }
            let (previous_start, previous_end) = ctx.line_span(previous);
            let roxygen = previous.kind() == "comment"
                && ctx.node_text(previous).trim_start().starts_with("#'");
            if previous_end + 1 < start_line || !roxygen {
                break;
            }
            start_line = previous_start;
            current = previous;
        }
        (start_line, end_line)
    }
}

mod wgsl {
    use super::*;

    pub(super) fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        let root = tree.root_node();
        let mut cursor = root.walk();
        for child in root.named_children(&mut cursor) {
            let node = match child.kind() {
                "struct_declaration" => extract_struct(child, ctx),
                "function_declaration" => extract_function(child, ctx),
                // `override` enters through the same rule `const` would use.
                "global_constant_declaration" | "global_variable_declaration" => {
                    extract_global(child, ctx)
                }
                _ => None,
            };
            out.extend(node);
        }
        out
    }

    fn extract_struct(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let (start_line, end_line) = ctx.decl_span(node, WGSL_ATTR_KINDS, false);
        let mut children = Vec::new();
        if ctx.include_fields {
            let mut cursor = node.walk();
            for member in node.named_children(&mut cursor) {
                if member.kind() == "struct_member" {
                    children.extend(extract_member(member, ctx));
                }
            }
        }
        Some(
            OutlineNode::new(
                NodeKind::Struct,
                name,
                container_header(ctx, node),
                true,
                start_line,
                end_line,
            )
            .with_children(children),
        )
    }

    /// A struct member is `@location(0) name: type`; the binding lives in the nested
    /// `variable_identifier_declaration`.
    fn extract_member(member: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let declaration = descendant_of_kind(member, "variable_identifier_declaration")?;
        let name = ctx.field_text(declaration, "name")?.trim().to_string();
        let (start_line, end_line) = ctx.line_span(member);
        let signature = ctx.first_line(member).trim_end_matches(',').trim().to_string();
        Some(OutlineNode::new(
            NodeKind::Field,
            name,
            signature,
            true,
            start_line,
            end_line,
        ))
    }

    /// `@vertex fn vs_main(..)` keeps its entry-point attribute in the signature.
    fn extract_function(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let (start_line, end_line) = ctx.decl_span(node, WGSL_ATTR_KINDS, false);
        let signature = ctx.header_before(node, node.child_by_field_name("body"));
        Some(OutlineNode::new(
            NodeKind::Fn,
            name,
            signature,
            true,
            start_line,
            end_line,
        ))
    }

    /// `override scale: f32` and `var<uniform> transform: mat4x4<f32>` module bindings.
    fn extract_global(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let declaration = descendant_of_kind(node, "variable_identifier_declaration")?;
        let name = ctx.field_text(declaration, "name")?.trim().to_string();
        let (start_line, end_line) = ctx.decl_span(node, WGSL_ATTR_KINDS, false);
        Some(OutlineNode::new(
            NodeKind::Const,
            name,
            container_header(ctx, node),
            true,
            start_line,
            end_line,
        ))
    }
}

mod glsl {
    use super::*;

    pub(super) fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
        let mut out = Vec::new();
        let root = tree.root_node();
        let mut cursor = root.walk();
        for child in root.named_children(&mut cursor) {
            let node = match child.kind() {
                "function_definition" => extract_function(child, ctx),
                "struct_specifier" => extract_struct(child, ctx),
                "declaration" => extract_declaration(child, ctx),
                "preproc_def" | "preproc_function_def" => extract_macro(child, ctx),
                _ => None,
            };
            out.extend(node);
        }
        out
    }

    fn extract_function(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let declarator = node.child_by_field_name("declarator")?;
        let name = declarator_name(ctx, declarator)?;
        let (start_line, end_line) = ctx.decl_span(node, &[], false);
        let signature = ctx.header_before(node, node.child_by_field_name("body"));
        Some(OutlineNode::new(
            NodeKind::Fn,
            name,
            signature,
            true,
            start_line,
            end_line,
        ))
    }

    fn extract_struct(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let body = node.child_by_field_name("body");
        let (start_line, end_line) = ctx.decl_span(node, &[], false);
        let signature = ctx.header_before(node, body);
        let mut children = Vec::new();
        if ctx.include_fields && let Some(body) = body {
            field_declarations(body, ctx, &mut children);
        }
        Some(
            OutlineNode::new(NodeKind::Struct, name, signature, true, start_line, end_line)
                .with_children(children),
        )
    }

    /// A `declaration` is either an interface/uniform block (it owns a
    /// `field_declaration_list`) or a plain global binding.
    fn extract_declaration(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let (start_line, end_line) = ctx.decl_span(node, &[], false);
        let Some(body) = named_child_of_kind(node, "field_declaration_list") else {
            let name = declarator_name(ctx, node.child_by_field_name("declarator")?)?;
            let signature = ctx.first_line(node).trim_end_matches(';').trim().to_string();
            return Some(OutlineNode::new(
                NodeKind::Const,
                name,
                signature,
                true,
                start_line,
                end_line,
            ));
        };
        // Interface blocks name themselves with a bare identifier before the list.
        let name = body
            .prev_named_sibling()
            .map(|sibling| ctx.node_text(sibling).trim().to_string())?;
        let signature = ctx.header_before(node, Some(body));
        let mut children = Vec::new();
        if ctx.include_fields {
            field_declarations(body, ctx, &mut children);
        }
        Some(
            OutlineNode::new(NodeKind::Struct, name, signature, true, start_line, end_line)
                .with_children(children),
        )
    }

    fn extract_macro(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
        let name = ctx.field_text(node, "name")?.trim().to_string();
        let (start_line, end_line) = ctx.line_span(node);
        Some(OutlineNode::new(
            NodeKind::Macro,
            name,
            ctx.first_line(node),
            true,
            start_line,
            end_line,
        ))
    }

    fn field_declarations(body: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
        let mut cursor = body.walk();
        for child in body.named_children(&mut cursor) {
            if child.kind() != "field_declaration" {
                continue;
            }
            let Some(declarator) = child.child_by_field_name("declarator") else {
                continue;
            };
            let Some(name) = declarator_name(ctx, declarator) else {
                continue;
            };
            let (start_line, end_line) = ctx.line_span(child);
            let signature = ctx.first_line(child).trim_end_matches(';').trim().to_string();
            out.push(OutlineNode::new(
                NodeKind::Field,
                name,
                signature,
                true,
                start_line,
                end_line,
            ));
        }
    }

    /// Peel pointer/array/function/init declarators down to the declared identifier.
    fn declarator_name(ctx: &ExtractCtx<'_>, mut declarator: Node<'_>) -> Option<String> {
        loop {
            match declarator.kind() {
                "identifier" | "field_identifier" => {
                    return Some(ctx.node_text(declarator).trim().to_string());
                }
                _ => declarator = declarator.child_by_field_name("declarator")?,
            }
        }
    }
}
