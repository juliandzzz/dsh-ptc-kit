//! Build, task runner, and shell extractors: Bash, Just, Make, Dockerfile, CMake.
//!
//! These grammars are line oriented: declarations carry no visibility markers (Just excepted)
//! and `#` comments parse as ordinary siblings, often trailing the previous declaration. Leading
//! comment blocks are therefore attached with [`attached_span`], which only accepts comment lines
//! that are the first content on their own line, rather than [`ExtractCtx::decl_span`].
//!
//! Kind mapping kept across the five languages:
//! - functions, rules, recipes, and build targets are `Fn`; Just `mod` and CMake `project` are `Module`
//! - variables, aliases, settings, `option`, and `define` are `Const`
//! - Dockerfile `FROM` stages are `Heading`; their run configuration is `Key`
//! - CMake `macro` is `Macro`

use tree_sitter::{Node, Tree};

use crate::lang::{ExtractCtx, Language};
use crate::model::{NodeKind, OutlineNode};

/// Comment node kinds across the build/shell grammars handled here.
const COMMENT_KINDS: &[&str] = &["comment", "line_comment", "bracket_comment"];

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let root = tree.root_node();
    match ctx.language {
        Language::Bash => extract_bash(root, ctx),
        Language::Just => extract_just(root, ctx),
        Language::Make => extract_make(root, ctx),
        Language::Dockerfile => extract_dockerfile(root, ctx),
        Language::CMake => extract_cmake(root, ctx),
        _ => Vec::new(),
    }
}

/// 1-based `(start, end)` for `node`, extended over directly attached leading `#` comment lines.
///
/// Only comment lines that are the first content on their own line document the declaration below:
/// a trailing comment on the previous declaration (`FOO=1 # note`) stays out, and shebangs never
/// attach. A blank line breaks the run, so file banners do not leak into the first declaration.
fn attached_span(ctx: &ExtractCtx<'_>, node: Node<'_>) -> (usize, usize) {
    let (mut start, end) = ctx.line_span(node);
    let mut current = node;
    while let Some(prev) = current.prev_sibling() {
        if !COMMENT_KINDS.contains(&prev.kind()) {
            break;
        }
        let (prev_start, prev_end) = ctx.line_span(prev);
        if prev_end + 1 < start || prev_start >= start {
            break;
        }
        let Some(line) = ctx.lines.get(prev_start - 1) else {
            break;
        };
        let trimmed = line.trim_start();
        if !trimmed.starts_with('#') || trimmed.starts_with("#!") {
            break;
        }
        start = prev_start;
        current = prev;
    }
    (start, end)
}

/// Drop trailing blank lines that line-oriented grammars absorb into a declaration span.
fn trim_blank_end(ctx: &ExtractCtx<'_>, start: usize, end: usize) -> usize {
    let mut end = end.min(ctx.lines.len()).max(start);
    while end > start
        && ctx
            .lines
            .get(end - 1)
            .is_some_and(|line| line.trim().is_empty())
    {
        end -= 1;
    }
    end
}

fn child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| child.kind() == kind)
}

// ---------------------------------------------------------------------------------------------
// Bash
// ---------------------------------------------------------------------------------------------

fn extract_bash(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "function_definition" => out.extend(bash_function(child, ctx)),
            "declaration_command" => {
                // `export` / `readonly` / `declare` / `typeset` are explicit module-level declarations.
                if let Some(assignment) = child_of_kind(child, "variable_assignment")
                    && let Some(name) = ctx.field_text(assignment, "name")
                    && !name.is_empty()
                {
                    let (start, end) = attached_span(ctx, child);
                    let sig = ctx.first_line(child);
                    out.push(OutlineNode::new(
                        NodeKind::Const,
                        name,
                        sig,
                        true,
                        start,
                        end,
                    ));
                }
            }
            "variable_assignment" => {
                // Plain assignments only count when they follow the shell constant convention.
                if let Some(name) = ctx.field_text(child, "name")
                    && is_upper_snake_case(name)
                {
                    let (start, end) = attached_span(ctx, child);
                    let sig = ctx.first_line(child);
                    out.push(OutlineNode::new(
                        NodeKind::Const,
                        name,
                        sig,
                        true,
                        start,
                        end,
                    ));
                }
            }
            _ => {}
        }
    }
    out
}

/// Shell constant convention: `[A-Z][A-Z0-9_]*`. Mixed/lowercase names are local state or config
/// overrides and are skipped to keep the outline free of `local`/`for` noise.
fn is_upper_snake_case(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_uppercase() => {
            chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        }
        _ => false,
    }
}

fn bash_function(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = ctx.field_text(node, "name")?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let (start, end) = attached_span(ctx, node);
    let body = node.child_by_field_name("body");
    let sig = ctx.header_before(node, body);
    let children = body
        .map(|body| bash_nested_functions(body, ctx))
        .unwrap_or_default();
    Some(OutlineNode::new(NodeKind::Fn, name, sig, true, start, end).with_children(children))
}

/// Functions defined inside another function body nest under it.
fn bash_nested_functions(container: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let mut cursor = container.walk();
    for child in container.children(&mut cursor) {
        if child.kind() == "function_definition" {
            out.extend(bash_function(child, ctx));
        } else if child.is_named() {
            out.extend(bash_nested_functions(child, ctx));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Just
// ---------------------------------------------------------------------------------------------

fn extract_just(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "recipe" => out.extend(just_recipe(child, ctx)),
            "alias" | "assignment" | "setting" => {
                if let Some(name) = ctx.field_text(child, "name") {
                    let (start, end) = attached_span(ctx, child);
                    let sig = ctx.first_line(child);
                    out.push(OutlineNode::new(
                        NodeKind::Const,
                        name,
                        sig,
                        true,
                        start,
                        end,
                    ));
                }
            }
            "mod" => {
                if let Some(name) = ctx.field_text(child, "name") {
                    let (start, end) = attached_span(ctx, child);
                    let sig = ctx.first_line(child);
                    out.push(OutlineNode::new(
                        NodeKind::Module,
                        name,
                        sig,
                        true,
                        start,
                        end,
                    ));
                }
            }
            _ => {}
        }
    }
    out
}

/// A Just recipe. `[private]` and a leading `_` both hide a recipe from `just --list`.
fn just_recipe(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name_node = node.child_by_field_name("name")?;
    let name = ctx.node_text(name_node).trim().to_string();
    if name.is_empty() {
        return None;
    }
    let public = !name.starts_with('_') && !just_has_attribute(node, "private", ctx);
    let body = child_of_kind(node, "recipe_body");
    let (start, end) = attached_span(ctx, node);
    let sig = just_signature(ctx, name_node, node, body);
    Some(OutlineNode::new(
        NodeKind::Fn,
        name,
        sig,
        public,
        start,
        end,
    ))
}

fn just_has_attribute(node: Node<'_>, attribute: &str, ctx: &ExtractCtx<'_>) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .filter(|child| child.kind() == "attribute")
        .any(|child| ctx.field_text(child, "name") == Some(attribute))
}

/// Recipe header from the name through params and `:` dependencies, skipping leading attributes.
fn just_signature(
    ctx: &ExtractCtx<'_>,
    name: Node<'_>,
    recipe: Node<'_>,
    body: Option<Node<'_>>,
) -> String {
    let end = body.map_or(recipe.end_byte(), |body| body.start_byte());
    let raw = ctx.source.get(name.start_byte()..end).unwrap_or("");
    ExtractCtx::normalize_sig(raw.trim().trim_end_matches(':').trim())
}

// ---------------------------------------------------------------------------------------------
// Make
// ---------------------------------------------------------------------------------------------

fn extract_make(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    make_container(root, ctx, &mut out);
    out
}

fn make_container(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    for child in container.children(&mut cursor) {
        match child.kind() {
            "rule" => out.extend(make_rule(child, ctx)),
            "variable_assignment" => {
                // `target: VAR = value` is scoped to that target, not a module-level variable.
                if child.child_by_field_name("target_or_pattern").is_none()
                    && let Some(node) = make_const(child, child, ctx)
                {
                    out.push(node);
                }
            }
            "export_directive" | "override_directive" => {
                if let Some(assignment) = child_of_kind(child, "variable_assignment")
                    && let Some(node) = make_const(assignment, child, ctx)
                {
                    out.push(node);
                }
            }
            "define_directive" => {
                if let Some(node) = make_define(child, ctx) {
                    out.push(node);
                }
            }
            // Conditionals keep their assignments on `consequence` branches and inside `else_directive`.
            "conditional" | "else_directive" => make_container(child, ctx, out),
            _ => {}
        }
    }
}

/// Every word in a rule's `targets` list is invocable; `.PHONY` only marks other targets as phony.
fn make_rule(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let Some(targets) = child_of_kind(node, "targets") else {
        return Vec::new();
    };
    let (start, raw_end) = attached_span(ctx, node);
    let end = trim_blank_end(ctx, start, raw_end);
    let sig = ctx.first_line(node);
    let mut out = Vec::new();
    let mut cursor = targets.walk();
    for target in targets.children(&mut cursor) {
        if target.kind() != "word" {
            continue;
        }
        let name = ctx.node_text(target).trim();
        if name.is_empty() || name == ".PHONY" {
            continue;
        }
        out.push(OutlineNode::new(
            NodeKind::Fn,
            name,
            sig.clone(),
            true,
            start,
            end,
        ));
    }
    out
}

/// A variable assignment; `span` is widened to the owning directive so `export FOO := bar`
/// and `override FOO := bar` keep their keyword in the signature.
fn make_const(assignment: Node<'_>, span: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = ctx.field_text(assignment, "name")?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let (start, raw_end) = attached_span(ctx, span);
    let end = trim_blank_end(ctx, start, raw_end);
    Some(OutlineNode::new(
        NodeKind::Const,
        name,
        ctx.first_line(span),
        true,
        start,
        end,
    ))
}

fn make_define(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = ctx.field_text(node, "name")?.trim().to_string();
    if name.is_empty() {
        return None;
    }
    let (start, raw_end) = attached_span(ctx, node);
    let end = trim_blank_end(ctx, start, raw_end);
    Some(OutlineNode::new(
        NodeKind::Const,
        name,
        ctx.first_line(node),
        true,
        start,
        end,
    ))
}

// ---------------------------------------------------------------------------------------------
// Dockerfile
// ---------------------------------------------------------------------------------------------

/// Each `FROM` starts a stage that owns every instruction up to the next `FROM`. Global `ARG`s
/// before the first stage are build-file constants; stage instructions are surfaced as children.
fn extract_dockerfile(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut cursor = root.walk();
    let instructions: Vec<Node<'_>> = root
        .children(&mut cursor)
        .filter(|child| child.is_named())
        .collect();
    let stages: Vec<usize> = instructions
        .iter()
        .enumerate()
        .filter(|(_, child)| child.kind() == "from_instruction")
        .map(|(index, _)| index)
        .collect();

    let mut out = Vec::new();
    let first_stage = stages.first().copied().unwrap_or(instructions.len());
    for child in &instructions[..first_stage] {
        if let Some(node) = docker_node(*child, ctx) {
            out.push(node);
        }
    }

    for (position, &stage) in stages.iter().enumerate() {
        let from = instructions[stage];
        let (start, _) = attached_span(ctx, from);
        // A stage ends before the next stage's comment block, so spans never overlap.
        let raw_end = match stages.get(position + 1) {
            Some(&next) => attached_span(ctx, instructions[next]).0.saturating_sub(1),
            None => ctx.lines.len(),
        };
        let end = trim_blank_end(ctx, start, raw_end).max(start);
        let stop = stages
            .get(position + 1)
            .copied()
            .unwrap_or(instructions.len());
        let children = instructions[stage + 1..stop]
            .iter()
            .filter_map(|child| docker_node(*child, ctx))
            .collect();
        let name = docker_stage_name(from, ctx);
        let sig = ctx.first_line(from);
        out.push(
            OutlineNode::new(NodeKind::Heading, name, sig, true, start, end)
                .with_children(children),
        );
    }
    out
}

/// Stage alias when present, else the image reference of the `FROM` line.
fn docker_stage_name(from: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    if let Some(alias) = ctx.field_text(from, "as") {
        return alias.trim().to_string();
    }
    child_of_kind(from, "image_spec")
        .map(|spec| ExtractCtx::normalize_sig(ctx.node_text(spec)))
        .unwrap_or_else(|| "stage".to_string())
}

/// Instructions worth surfacing: `ARG`/`ENV` declare values, the rest is run configuration.
fn docker_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let (kind, name) = match node.kind() {
        "arg_instruction" => (
            NodeKind::Const,
            ctx.field_text(node, "name")?.trim().to_string(),
        ),
        "env_instruction" => (NodeKind::Const, docker_env_name(node, ctx)?),
        "expose_instruction" => (NodeKind::Key, docker_expose_port(node, ctx)?),
        "entrypoint_instruction" => (NodeKind::Key, "ENTRYPOINT".to_string()),
        "cmd_instruction" => (NodeKind::Key, "CMD".to_string()),
        _ => return None,
    };
    if name.is_empty() {
        return None;
    }
    let (start, end) = attached_span(ctx, node);
    Some(OutlineNode::new(
        kind,
        name,
        ctx.first_line(node),
        true,
        start,
        end,
    ))
}

fn docker_env_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let pair = child_of_kind(node, "env_pair")?;
    Some(ctx.field_text(pair, "name")?.trim().to_string())
}

fn docker_expose_port(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let port = child_of_kind(node, "expose_port")?;
    Some(ExtractCtx::normalize_sig(ctx.node_text(port)))
}

// ---------------------------------------------------------------------------------------------
// CMake
// ---------------------------------------------------------------------------------------------

fn extract_cmake(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    cmake_container(root, ctx, &mut out);
    out
}

fn cmake_container(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    for child in container.children(&mut cursor) {
        match child.kind() {
            "function_def" => {
                if let Some(node) = cmake_definition(child, "function_command", NodeKind::Fn, ctx) {
                    out.push(node);
                }
            }
            "macro_def" => {
                if let Some(node) = cmake_definition(child, "macro_command", NodeKind::Macro, ctx) {
                    out.push(node);
                }
            }
            "normal_command" => {
                if let Some(node) = cmake_command(child, ctx) {
                    out.push(node);
                }
            }
            // Targets are routinely declared inside `if`/`foreach`/`while` blocks.
            "if_condition" | "foreach_loop" | "while_loop" => cmake_container(child, ctx, out),
            _ => {}
        }
    }
}

/// `function(...)` / `macro(...)` definitions; the command node carries the single-line header.
fn cmake_definition(
    node: Node<'_>,
    command_kind: &str,
    kind: NodeKind,
    ctx: &ExtractCtx<'_>,
) -> Option<OutlineNode> {
    let command = child_of_kind(node, command_kind)?;
    let name = cmake_first_argument(command, ctx)?;
    let (start, end) = attached_span(ctx, node);
    let sig = cmake_command_signature(command, ctx);
    Some(OutlineNode::new(kind, name, sig, true, start, end))
}

/// Project, target, and option declarations; every other command is configuration noise.
fn cmake_command(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let identifier = child_of_kind(node, "identifier")?;
    let kind = match ctx
        .node_text(identifier)
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "project" => NodeKind::Module,
        "add_executable" | "add_library" | "add_custom_target" => NodeKind::Fn,
        "option" => NodeKind::Const,
        _ => return None,
    };
    let name = cmake_first_argument(node, ctx)?;
    let (start, end) = attached_span(ctx, node);
    let sig = cmake_command_signature(node, ctx);
    Some(OutlineNode::new(kind, name, sig, true, start, end))
}

/// First command argument, with CMake quoting removed.
fn cmake_first_argument(command: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let argument = child_of_kind(command, "argument")?;
    let raw = ctx.node_text(argument).trim();
    let unquoted = raw
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(raw);
    let name = ExtractCtx::normalize_sig(unquoted);
    (!name.is_empty()).then_some(name)
}

/// One-line command signature with multi-line argument indentation collapsed back into the parens.
fn cmake_command_signature(command: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    let mut signature = ExtractCtx::normalize_sig(ctx.node_text(command));
    let open = signature.find('(').filter(|&open| {
        signature
            .get(open + 1..)
            .is_some_and(|rest| rest.starts_with(' '))
    });
    if let Some(open) = open {
        signature.remove(open + 1);
    }
    let keep = signature.strip_suffix(" )").map(str::len);
    if let Some(keep) = keep {
        signature.truncate(keep);
        signature.push(')');
    }
    signature
}
