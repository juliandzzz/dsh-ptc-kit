//! Frontend markup, stylesheet, and SFC extractors: HTML, XML, CSS, SCSS, Vue, Svelte, Astro.

use tree_sitter::{Node, Tree};

use crate::hash::split_lines;
use crate::lang::{ExtractCtx, Language, ts_js};
use crate::model::{NodeKind, OutlineNode};
use crate::runtime::{self, GrammarId};

/// Landmark/semantic elements that carry document structure.
const SEMANTIC_TAGS: [&str; 14] = [
    "html",
    "head",
    "body",
    "header",
    "nav",
    "main",
    "section",
    "article",
    "aside",
    "footer",
    "form",
    "dialog",
    "template",
    "script",
];

/// Stylesheet at-rules that open a named scope worth outlining.
const AT_RULE_SCOPES: [&str; 10] = [
    "@layer",
    "@container",
    "@scope",
    "@page",
    "@font-face",
    "@property",
    "@starting-style",
    "@counter-style",
    "@viewport",
    "@document",
];

/// Named/token nodes that never contain markup worth descending into.
const MARKUP_LEAVES: [&str; 15] = [
    "start_tag",
    "self_closing_tag",
    "end_tag",
    "tag_name",
    "attribute",
    "attribute_name",
    "attribute_value",
    "quoted_attribute_value",
    "directive_attribute",
    "text",
    "comment",
    "doctype",
    "raw_text",
    "interpolation",
    "raw_text_expr",
];

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    match ctx.language {
        Language::Html | Language::Vue | Language::Svelte | Language::Astro => {
            let mut out = Vec::new();
            collect_markup(tree.root_node(), ctx, &mut out);
            out
        }
        Language::Xml => {
            let mut out = Vec::new();
            collect_xml(tree.root_node(), ctx, &mut out);
            out
        }
        Language::Css | Language::Scss => {
            let mut out = Vec::new();
            collect_styles(tree.root_node(), ctx, &mut out);
            out
        }
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// HTML / Vue / Svelte / Astro markup
// ---------------------------------------------------------------------------

/// Opening-tag facts shared by markup elements and SFC sections.
struct StartTag<'a> {
    tag: &'a str,
    id: Option<&'a str>,
    classes: Vec<&'a str>,
    lang: Option<&'a str>,
    setup: bool,
    context_module: bool,
}

impl<'a> StartTag<'a> {
    fn parse(node: Node<'_>, ctx: &ExtractCtx<'a>) -> Option<Self> {
        let mut tag = None;
        let mut id = None;
        let mut classes = Vec::new();
        let mut lang = None;
        let mut setup = false;
        let mut context_module = false;
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "tag_name" => tag = Some(ctx.node_text(child).trim()),
                "attribute" => {
                    let Some(name_node) = named_child(child, "attribute_name") else {
                        continue;
                    };
                    let name = ctx.node_text(name_node).trim();
                    let value = attribute_value(child, ctx);
                    if name.eq_ignore_ascii_case("id") {
                        id = value;
                    } else if name.eq_ignore_ascii_case("class") {
                        if let Some(value) = value {
                            classes.extend(value.split_whitespace());
                        }
                    } else if name.eq_ignore_ascii_case("lang") {
                        lang = value;
                    } else if name.eq_ignore_ascii_case("setup") {
                        setup = true;
                    } else if name.eq_ignore_ascii_case("context") {
                        context_module = value.is_some_and(|v| v.eq_ignore_ascii_case("module"));
                    }
                }
                _ => {}
            }
        }
        Some(Self {
            tag: tag?,
            id,
            classes,
            lang,
            setup,
            context_module,
        })
    }
}

fn attribute_value<'a>(attr: Node<'_>, ctx: &ExtractCtx<'a>) -> Option<&'a str> {
    let mut cursor = attr.walk();
    for child in attr.named_children(&mut cursor) {
        if matches!(child.kind(), "attribute_value" | "quoted_attribute_value") {
            return Some(unquote(ctx.node_text(child)));
        }
    }
    None
}

fn unquote(raw: &str) -> &str {
    raw.trim().trim_matches(['"', '\''])
}

fn markup_element(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let start = named_child(node, "start_tag").or_else(|| named_child(node, "self_closing_tag"))?;
    let info = StartTag::parse(start, ctx)?;
    let is_heading = is_heading_tag(info.tag);
    let is_semantic = SEMANTIC_TAGS.iter().any(|tag| info.tag.eq_ignore_ascii_case(tag));
    if !is_heading && !is_semantic && info.id.is_none() {
        return None;
    }

    let (start_line, end_line) = ctx.line_span(node);
    let mut children = Vec::new();
    collect_markup(node, ctx, &mut children);

    let (kind, name, signature) = if is_heading {
        let text = inline_text(node, ctx);
        let name = if text.is_empty() { element_name(&info) } else { text.clone() };
        (
            NodeKind::Heading,
            name,
            heading_signature(start, &info, &text, ctx),
        )
    } else {
        (NodeKind::Module, element_name(&info), compact_signature(&info))
    };
    Some(OutlineNode::new(kind, name, signature, true, start_line, end_line).with_children(children))
}

fn is_heading_tag(tag: &str) -> bool {
    let mut chars = tag.chars();
    let heading = chars.next().is_some_and(|first| first.eq_ignore_ascii_case(&'h'));
    let level = chars.next().is_some_and(|second| second.is_ascii_digit() && ('1'..='6').contains(&second));
    heading && level && chars.next().is_none()
}

fn element_name(info: &StartTag<'_>) -> String {
    match info.id {
        Some(id) => format!("{}#{id}", info.tag),
        None => info.tag.to_string(),
    }
}

/// Compact CSS-like open tag: `<section#pricing.grid>`.
fn compact_signature(info: &StartTag<'_>) -> String {
    let mut sig = format!("<{}", info.tag);
    if let Some(id) = info.id {
        sig.push('#');
        sig.push_str(id);
    }
    for class in &info.classes {
        sig.push('.');
        sig.push_str(class);
    }
    sig.push('>');
    ExtractCtx::normalize_sig(&sig)
}

/// Literal opening tag, heading text, and closing tag: `<h2 id="t">Title</h2>`.
fn heading_signature(start: Node<'_>, info: &StartTag<'_>, text: &str, ctx: &ExtractCtx<'_>) -> String {
    let open = ExtractCtx::normalize_sig(ctx.node_text(start));
    ExtractCtx::normalize_sig(&format!("{open}{text}</{}>", info.tag))
}

/// Text content of a heading, including inline elements and interpolations.
fn inline_text(node: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    let mut raw = String::new();
    collect_inline_text(node, ctx, &mut raw);
    ExtractCtx::normalize_sig(&raw)
}

fn collect_inline_text(node: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut String) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "start_tag" | "end_tag" | "self_closing_tag" | "attribute" | "doctype" | "comment" => {}
            "text" | "interpolation" | "expression" | "raw_text_expr" => {
                out.push_str(ctx.node_text(child));
                out.push(' ');
            }
            _ => collect_inline_text(child, ctx, out),
        }
    }
}

fn collect_markup(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    for child in container.named_children(&mut cursor) {
        match child.kind() {
            "element" => {
                if let Some(node) = markup_element(child, ctx) {
                    out.push(node);
                } else {
                    collect_markup(child, ctx, out);
                }
            }
            "script_element" | "style_element" | "template_element" => out.push(section_node(child, ctx)),
            "frontmatter" => out.push(frontmatter_node(child, ctx)),
            kind if MARKUP_LEAVES.contains(&kind) => {}
            _ => collect_markup(child, ctx, out),
        }
    }
}

/// Top-level SFC section (`<script>`, `<template>`, `<style>`) or HTML `<script>`/`<style>`.
fn section_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let start = named_child(node, "start_tag").or_else(|| named_child(node, "self_closing_tag"));
    let info = start.and_then(|start| StartTag::parse(start, ctx));
    let tag = info.as_ref().map_or("", |info| info.tag);
    let mut name = tag.to_string();
    if tag.eq_ignore_ascii_case("script") {
        if info.as_ref().is_some_and(|info| info.setup) {
            name.push_str(" setup");
        } else if info.as_ref().is_some_and(|info| info.context_module) {
            name.push_str(" module");
        }
    }
    let signature = start.map_or_else(
        || ctx.first_line(node),
        |start| ExtractCtx::normalize_sig(ctx.node_text(start)),
    );
    let children = match node.kind() {
        "script_element" => raw_child(node).map_or_else(Vec::new, |raw| {
            let grammar = script_grammar(info.as_ref().and_then(|info| info.lang));
            embedded_nodes(raw, ctx, grammar)
        }),
        "template_element" => {
            let mut children = Vec::new();
            collect_markup(node, ctx, &mut children);
            children
        }
        _ => Vec::new(),
    };
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(NodeKind::Module, name, signature, true, start_line, end_line).with_children(children)
}

/// Astro frontmatter block (`--- ... ---`) with its TypeScript declarations.
fn frontmatter_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let children = raw_child(node)
        .map_or_else(Vec::new, |raw| embedded_nodes(raw, ctx, (GrammarId::TypeScript, Language::TypeScript)));
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(
        NodeKind::Frontmatter,
        "frontmatter",
        ctx.first_line(node),
        true,
        start_line,
        end_line,
    )
    .with_children(children)
}

fn script_grammar(lang: Option<&str>) -> (GrammarId, Language) {
    match lang.map(str::to_ascii_lowercase).as_deref() {
        Some("ts" | "typescript") => (GrammarId::TypeScript, Language::TypeScript),
        Some("tsx") => (GrammarId::Tsx, Language::Tsx),
        _ => (GrammarId::JavaScript, Language::JavaScript),
    }
}

/// Parse an embedded script/frontmatter fragment with the TS/JS extractor.
///
/// The fragment is re-parsed with leading newlines matching its row offset, so every
/// emitted line span already refers to the enclosing SFC file.
fn embedded_nodes(raw: Node<'_>, ctx: &ExtractCtx<'_>, grammar: (GrammarId, Language)) -> Vec<OutlineNode> {
    let text = ctx.node_text(raw);
    if text.trim().is_empty() {
        return Vec::new();
    }
    let Ok(ts_lang) = runtime::get_language(grammar.0) else {
        return Vec::new();
    };
    let mut padded = String::with_capacity(text.len() + raw.start_position().row + 1);
    for _ in 0..raw.start_position().row {
        padded.push('\n');
    }
    padded.push_str(text);
    let lines = split_lines(&padded);
    let mut parser = tree_sitter::Parser::new();
    if parser.set_language(&ts_lang).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(&padded, None) else {
        return Vec::new();
    };
    let sub = ExtractCtx {
        language: grammar.1,
        source: &padded,
        bytes: padded.as_bytes(),
        lines: &lines,
        include_fields: ctx.include_fields,
    };
    ts_js::extract(&tree, &sub)
}

// ---------------------------------------------------------------------------
// XML
// ---------------------------------------------------------------------------

fn collect_xml(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    for child in container.named_children(&mut cursor) {
        if child.kind() == "element" {
            out.push(xml_element(child, ctx));
        }
    }
}

fn xml_element(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let start = named_child(node, "start_tag").or_else(|| named_child(node, "empty_elem_tag"));
    let (tag, key) = start.map_or(("element", None), |start| xml_tag_and_key(start, ctx));
    let (start_line, end_line) = ctx.line_span(node);
    let mut children = Vec::new();
    collect_xml(node, ctx, &mut children);
    let name = match key {
        Some(key) => format!("{tag}#{key}"),
        None => tag.to_string(),
    };
    let signature = xml_signature(node, start, tag, ctx);
    OutlineNode::new(NodeKind::Key, name, signature, true, start_line, end_line).with_children(children)
}

fn xml_tag_and_key<'a>(start: Node<'_>, ctx: &ExtractCtx<'a>) -> (&'a str, Option<&'a str>) {
    let tag = named_child(start, "tag_name").map_or("element", |node| ctx.node_text(node).trim());
    let mut id = None;
    let mut name = None;
    let mut key = None;
    let mut cursor = start.walk();
    for child in start.named_children(&mut cursor) {
        if child.kind() != "attribute" {
            continue;
        }
        let Some(attr_name) = named_child(child, "attribute_name") else {
            continue;
        };
        let attr_name = ctx.node_text(attr_name).trim();
        let value = attribute_value(child, ctx);
        if attr_name.eq_ignore_ascii_case("id") {
            id = value;
        } else if attr_name.eq_ignore_ascii_case("name") {
            name = value;
        } else if attr_name.eq_ignore_ascii_case("key") {
            key = value;
        }
    }
    (tag, id.or(name).or(key))
}

fn xml_signature(node: Node<'_>, start: Option<Node<'_>>, tag: &str, ctx: &ExtractCtx<'_>) -> String {
    let Some(start) = start else {
        return ctx.first_line(node);
    };
    let open = ExtractCtx::normalize_sig(ctx.node_text(start));
    let mut text = String::new();
    let mut has_element = false;
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "element" => has_element = true,
            "text" => text.push_str(ctx.node_text(child)),
            _ => {}
        }
    }
    let text = ExtractCtx::normalize_sig(&text);
    if !has_element && !text.is_empty() && !open.ends_with("/>") {
        return ExtractCtx::normalize_sig(&format!("{open}{text}</{tag}>"));
    }
    open
}

// ---------------------------------------------------------------------------
// CSS / SCSS
// ---------------------------------------------------------------------------

fn collect_styles(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    let mut cursor = container.walk();
    for child in container.named_children(&mut cursor) {
        match child.kind() {
            "rule_set" => out.push(rule_set_node(child, ctx)),
            "media_statement" | "supports_statement" => out.push(scoped_at_rule(child, ctx)),
            "keyframes_statement" => out.push(keyframes_node(child, ctx)),
            "at_rule" => {
                if let Some(node) = plain_at_rule(child, ctx) {
                    out.push(node);
                }
            }
            "mixin_statement" | "function_statement" => out.push(callable_node(child, ctx)),
            "placeholder" => out.push(placeholder_node(child, ctx)),
            "declaration" => {
                if let Some(node) = variable_node(child, ctx) {
                    out.push(node);
                } else if ctx.include_fields
                    && let Some(node) = field_node(child, ctx)
                {
                    out.push(node);
                }
            }
            _ => collect_styles(child, ctx, out),
        }
    }
}

fn rule_set_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let block = named_child(node, "block");
    let signature = ctx.header_before(node, block);
    let name = named_child(node, "selectors")
        .map_or_else(|| signature.clone(), |selectors| ExtractCtx::normalize_sig(ctx.node_text(selectors)));
    let children = block.map_or_else(Vec::new, |block| style_children(block, ctx));
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(NodeKind::Class, name, signature, true, start_line, end_line).with_children(children)
}

/// `@media` / `@supports` block: the full query is the node name and signature.
fn scoped_at_rule(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let block = named_child(node, "block");
    let signature = ctx.header_before(node, block);
    let children = block.map_or_else(Vec::new, |block| style_children(block, ctx));
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(
        NodeKind::Module,
        signature.clone(),
        signature,
        true,
        start_line,
        end_line,
    )
    .with_children(children)
}

fn keyframes_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let list = named_child(node, "keyframe_block_list");
    let name = named_child(node, "keyframes_name")
        .map_or_else(|| ctx.first_line(node), |name| ExtractCtx::normalize_sig(ctx.node_text(name)));
    let signature = ctx.header_before(node, list);
    let children = if ctx.include_fields {
        list.map_or_else(Vec::new, |list| {
            let mut children = Vec::new();
            let mut cursor = list.walk();
            for child in list.named_children(&mut cursor) {
                if child.kind() == "keyframe_block" {
                    children.push(keyframe_step(child, ctx));
                }
            }
            children
        })
    } else {
        Vec::new()
    };
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(NodeKind::Module, name, signature, true, start_line, end_line).with_children(children)
}

fn keyframe_step(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let block = named_child(node, "block");
    let signature = ctx.header_before(node, block);
    let name = node.named_child(0).map_or_else(
        || signature.clone(),
        |first| ExtractCtx::normalize_sig(ctx.node_text(first)),
    );
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(NodeKind::Field, name, signature, true, start_line, end_line)
}

fn plain_at_rule(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let keyword = named_child(node, "at_keyword").map(|node| ctx.node_text(node))?;
    if !AT_RULE_SCOPES.iter().any(|scope| scope.eq_ignore_ascii_case(keyword)) {
        return None;
    }
    let block = named_child(node, "block");
    let signature = ctx.header_before(node, block);
    let name = find_in_header(node, "keyword_query")
        .map_or_else(|| signature.clone(), |query| ExtractCtx::normalize_sig(ctx.node_text(query)));
    let children = block.map_or_else(Vec::new, |block| style_children(block, ctx));
    let (start_line, end_line) = ctx.line_span(node);
    Some(OutlineNode::new(NodeKind::Module, name, signature, true, start_line, end_line).with_children(children))
}

fn callable_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let block = named_child(node, "block");
    let name = named_child(node, "name")
        .map_or_else(|| ctx.first_line(node), |name| ExtractCtx::normalize_sig(ctx.node_text(name)));
    let signature = ctx.header_before(node, block);
    let children = block.map_or_else(Vec::new, |block| style_children(block, ctx));
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(NodeKind::Fn, name, signature, true, start_line, end_line).with_children(children)
}

fn placeholder_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let block = named_child(node, "block");
    let name = named_child(node, "name")
        .map_or_else(|| ctx.first_line(node), |name| format!("%{}", ctx.node_text(name)));
    let signature = ctx.header_before(node, block);
    let children = block.map_or_else(Vec::new, |block| style_children(block, ctx));
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(NodeKind::Class, name, signature, true, start_line, end_line).with_children(children)
}

fn variable_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let variable = named_child(node, "variable_name")?;
    let name = ExtractCtx::normalize_sig(ctx.node_text(variable));
    let signature = declaration_signature(node, ctx);
    let (start_line, end_line) = ctx.line_span(node);
    Some(OutlineNode::new(NodeKind::Const, name, signature, true, start_line, end_line))
}

fn field_node(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let property = named_child(node, "property_name")?;
    let name = ExtractCtx::normalize_sig(ctx.node_text(property));
    let signature = declaration_signature(node, ctx);
    let (start_line, end_line) = ctx.line_span(node);
    Some(OutlineNode::new(NodeKind::Field, name, signature, true, start_line, end_line))
}

fn declaration_signature(node: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    ctx.first_line(node).trim_end_matches(';').trim().to_string()
}

fn style_children(block: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut children = Vec::new();
    collect_styles(block, ctx, &mut children);
    children
}

// ---------------------------------------------------------------------------
// Shared node helpers
// ---------------------------------------------------------------------------

fn named_child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).find(|child| child.kind() == kind)
}

fn raw_child<'t>(node: Node<'t>) -> Option<Node<'t>> {
    named_child(node, "raw_text")
}

/// First descendant of `kind` in a node header, stopping at the body block.
fn find_in_header<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "block" {
            break;
        }
        if child.kind() == kind {
            return Some(child);
        }
        let mut inner = child.walk();
        for grand in child.named_children(&mut inner) {
            if grand.kind() == kind {
                return Some(grand);
            }
        }
    }
    None
}
