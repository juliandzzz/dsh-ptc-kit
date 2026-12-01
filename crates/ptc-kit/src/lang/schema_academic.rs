//! Schema, query, and academic document extractors: SQL, Protobuf, GraphQL, LaTeX, BibTeX.

use tree_sitter::{Node, Tree};

use crate::lang::{ExtractCtx, Language};
use crate::model::{NodeKind, OutlineNode};

pub fn extract(tree: &Tree, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let root = tree.root_node();
    match ctx.language {
        Language::Sql => sql_nodes(root, ctx),
        Language::Proto => proto_nodes(root, ctx),
        Language::Graphql => graphql_nodes(root, ctx),
        Language::Latex => latex_nodes(root, ctx),
        Language::Bibtex => bibtex_nodes(root, ctx),
        _ => Vec::new(),
    }
}

fn named_children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).filter(|child| child.is_named()).collect()
}

fn child_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    node.children(&mut cursor).find(|child| child.kind() == kind)
}

/// Strip a trailing statement terminator from an already-normalized signature.
fn trim_statement(sig: &str) -> String {
    sig.trim().trim_end_matches(';').trim().to_string()
}

fn strip_quotes(raw: &str) -> &str {
    let trimmed = raw.trim();
    let mut chars = trimmed.chars();
    let (Some(first), Some(last)) = (chars.next(), chars.next_back()) else {
        return trimmed;
    };
    let paired = matches!((first, last), ('"', '"') | ('\'', '\'') | ('`', '`') | ('[', ']'));
    if paired && trimmed.len() >= first.len_utf8() + last.len_utf8() {
        &trimmed[first.len_utf8()..trimmed.len() - last.len_utf8()]
    } else {
        trimmed
    }
}

/// Strip one layer of `{...}`/`[...]` and collapse whitespace.
fn strip_group(raw: &str, open: char, close: char) -> String {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix(open)
        .and_then(|rest| rest.strip_suffix(close))
        .unwrap_or(trimmed);
    ExtractCtx::normalize_sig(inner)
}

fn truncate_chars(raw: &str, max: usize) -> String {
    if raw.chars().count() <= max {
        return raw.to_string();
    }
    let mut out: String = raw.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

// ---------------------------------------------------------------------------
// SQL
// ---------------------------------------------------------------------------

fn sql_nodes(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    sql_statements(root, ctx, &mut out);
    sql_procedures(&mut out, ctx);
    out.sort_by_key(|node| node.start_line);
    out
}

fn sql_statements(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for child in named_children(container) {
        match child.kind() {
            "program" => sql_statements(child, ctx, out),
            "statement" => {
                for object in named_children(child) {
                    out.extend(sql_object(object, ctx));
                }
            }
            _ => {}
        }
    }
}

fn sql_object(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let (start_line, end_line) = ctx.line_span(node);
    let build = |kind: NodeKind, name: String, signature: String, children: Vec<OutlineNode>| {
        OutlineNode::new(kind, name, signature, true, start_line, end_line).with_children(children)
    };
    match node.kind() {
        "create_table" => {
            let name = sql_object_name(node, ctx)?;
            let columns = child_of_kind(node, "column_definitions");
            let signature = sql_signature(node, columns, ctx);
            let children = match columns {
                Some(columns) if ctx.include_fields => sql_columns(columns, ctx),
                _ => Vec::new(),
            };
            Some(build(NodeKind::Struct, name, signature, children))
        }
        "create_view" | "create_materialized_view" => {
            let name = sql_object_name(node, ctx)?;
            let query = child_of_kind(node, "create_query");
            Some(build(NodeKind::Type, name, sql_signature(node, query, ctx), Vec::new()))
        }
        "create_type" => {
            let name = sql_object_name(node, ctx)?;
            let variants = child_of_kind(node, "enum_elements");
            let columns = child_of_kind(node, "column_definitions");
            let signature = sql_signature(node, variants.or(columns), ctx);
            if let Some(variants) = variants {
                let children = if ctx.include_fields {
                    sql_enum_variants(variants, ctx)
                } else {
                    Vec::new()
                };
                Some(build(NodeKind::Enum, name, signature, children))
            } else {
                let children = match columns {
                    Some(columns) if ctx.include_fields => sql_columns(columns, ctx),
                    _ => Vec::new(),
                };
                Some(build(NodeKind::Type, name, signature, children))
            }
        }
        "create_function" => {
            let name = sql_object_name(node, ctx)?;
            let body = child_of_kind(node, "function_body");
            Some(build(NodeKind::Fn, name, sql_signature(node, body, ctx), Vec::new()))
        }
        "create_trigger" => {
            let name = sql_object_name(node, ctx)?;
            Some(build(NodeKind::Fn, name, sql_signature(node, None, ctx), Vec::new()))
        }
        "create_index" => {
            // The grammar stores the index name in the `column` field, not a name field.
            let name = node
                .child_by_field_name("column")
                .map(|name| sql_identifier(ctx.node_text(name)))
                .or_else(|| sql_object_name(node, ctx))?;
            Some(build(NodeKind::Type, name, sql_signature(node, None, ctx), Vec::new()))
        }
        "create_schema" => {
            let name = child_of_kind(node, "identifier").map(|name| sql_identifier(ctx.node_text(name)))?;
            Some(build(NodeKind::Module, name, sql_signature(node, None, ctx), Vec::new()))
        }
        _ => None,
    }
}

fn sql_object_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let reference = child_of_kind(node, "object_reference")?;
    Some(sql_identifier(ctx.node_text(reference)))
}

/// Normalize `schema."Table"` into `schema.Table`.
fn sql_identifier(raw: &str) -> String {
    raw.split('.')
        .map(|part| strip_quotes(part.trim()).to_string())
        .collect::<Vec<_>>()
        .join(".")
}

fn sql_signature(node: Node<'_>, body: Option<Node<'_>>, ctx: &ExtractCtx<'_>) -> String {
    let raw = match body {
        Some(body) => ctx.header_before(node, Some(body)),
        None => ctx.first_line(node),
    };
    trim_sql_tail(&raw)
}

/// Drop the dangling `AS`, `(` or `,` left where the statement body begins.
fn trim_sql_tail(raw: &str) -> String {
    let mut sig = raw.trim().to_string();
    loop {
        let before = sig.clone();
        for suffix in ["(", ",", ";", " AS", " as"] {
            if let Some(stripped) = sig.strip_suffix(suffix) {
                sig = stripped.trim_end().to_string();
                break;
            }
        }
        if sig == before {
            return sig;
        }
    }
}

fn sql_columns(columns: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    for column in named_children(columns) {
        if column.kind() != "column_definition" {
            continue;
        }
        let Some(name) = column.child_by_field_name("name") else {
            continue;
        };
        let (start_line, end_line) = ctx.line_span(column);
        let signature = ExtractCtx::normalize_sig(ctx.node_text(column).trim_end_matches(','));
        out.push(OutlineNode::new(
            NodeKind::Field,
            sql_identifier(ctx.node_text(name)),
            signature,
            true,
            start_line,
            end_line,
        ));
    }
    out
}

fn sql_enum_variants(elements: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    for element in named_children(elements) {
        if element.kind() != "literal" {
            continue;
        }
        let raw = ctx.node_text(element);
        let (start_line, end_line) = ctx.line_span(element);
        out.push(OutlineNode::new(
            NodeKind::Field,
            strip_quotes(raw).to_string(),
            ExtractCtx::normalize_sig(raw),
            true,
            start_line,
            end_line,
        ));
    }
    out
}

/// The bundled `sql` grammar has no `create_procedure` production: Postgres
/// `CREATE PROCEDURE` blocks parse into `ERROR` nodes, so scan the source lines
/// directly (bodies are recognized by `$$` dollar-quote delimiters).
fn sql_procedures(out: &mut Vec<OutlineNode>, ctx: &ExtractCtx<'_>) {
    let mut index = 0;
    let mut in_dollar_body = false;
    while index < ctx.lines.len() {
        let line = ctx.lines[index];
        if !in_dollar_body && let Some((name, signature)) = sql_procedure_header(ctx.lines, index) {
            let end_line = sql_statement_end(ctx.lines, index);
            let start_line = index + 1;
            // A future grammar revision that parses procedures itself wins over the scan.
            let already_outlined = out
                .iter()
                .any(|node| node.start_line <= start_line && node.end_line >= start_line);
            if !already_outlined {
                out.push(OutlineNode::new(NodeKind::Fn, name, signature, true, start_line, end_line));
            }
            index = end_line;
            continue;
        }
        if line.match_indices("$$").count() % 2 == 1 {
            in_dollar_body = !in_dollar_body;
        }
        index += 1;
    }
}

fn sql_procedure_header(lines: &[&str], index: usize) -> Option<(String, String)> {
    let header = lines.get(index)?.trim();
    let rest = strip_keyword(header, "create")?;
    let rest = match strip_keyword(rest, "or") {
        Some(after_or) => strip_keyword(after_or, "replace")?,
        None => rest,
    };
    let rest = strip_keyword(rest, "procedure")?;
    let name_end = rest.find(|ch: char| ch.is_whitespace() || ch == '(')?;
    if name_end == 0 {
        return None;
    }
    let raw_name = rest[..name_end].trim();
    let keywords = header[..header.len() - rest.len()].trim();
    let params_start = header.len() - rest.len() + name_end;
    // The parameter list may wrap across lines; collect it until its closing paren.
    let mut params = String::new();
    if let Some(open) = header[params_start..].find('(') {
        let mut depth = 0usize;
        'params: for (offset, line) in lines.iter().enumerate().skip(index) {
            let piece = if offset == index { &header[params_start + open..] } else { *line };
            for ch in piece.chars() {
                params.push(ch);
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            break 'params;
                        }
                    }
                    _ => {}
                }
            }
            params.push(' ');
        }
    }
    let params = ExtractCtx::normalize_sig(&params).replace("( ", "(").replace(" )", ")");
    let signature = ExtractCtx::normalize_sig(&format!("{keywords} {raw_name}{params}"));
    Some((sql_identifier(raw_name), signature))
}

fn strip_keyword<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    if text.len() < keyword.len() || !text[..keyword.len()].eq_ignore_ascii_case(keyword) {
        return None;
    }
    let rest = &text[keyword.len()..];
    if rest.chars().next().is_some_and(|ch| !ch.is_whitespace()) {
        return None;
    }
    Some(rest.trim_start())
}

fn sql_statement_end(lines: &[&str], start_index: usize) -> usize {
    let mut in_dollar_body = false;
    for (index, line) in lines.iter().enumerate().skip(start_index) {
        if line.match_indices("$$").count() % 2 == 1 {
            in_dollar_body = !in_dollar_body;
        }
        if !in_dollar_body && line.trim_end().ends_with(';') {
            return index + 1;
        }
    }
    lines.len().max(start_index + 1)
}

// ---------------------------------------------------------------------------
// Protocol Buffers
// ---------------------------------------------------------------------------

fn proto_nodes(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    for child in named_children(root) {
        let node = match child.kind() {
            "package" => proto_package(child, ctx),
            "message" => proto_message(child, ctx),
            "enum" => proto_enum(child, ctx),
            "service" => proto_service(child, ctx),
            _ => None,
        };
        out.extend(node);
    }
    out
}

fn proto_package(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let ident = child_of_kind(node, "full_ident")?;
    let name = ExtractCtx::normalize_sig(ctx.node_text(ident));
    let (start_line, end_line) = ctx.line_span(node);
    Some(OutlineNode::new(
        NodeKind::Module,
        name,
        trim_statement(&ctx.first_line(node)),
        true,
        start_line,
        end_line,
    ))
}

fn proto_message(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = proto_decl_name(node, "message_name", ctx)?;
    let body = child_of_kind(node, "message_body");
    let (start_line, end_line) = ctx.decl_span(node, &[], true);
    let signature = match body {
        Some(body) => ctx.header_before(node, Some(body)),
        None => ctx.first_line(node),
    };
    let mut children = Vec::new();
    if let Some(body) = body {
        for child in named_children(body) {
            match child.kind() {
                "message" => children.extend(proto_message(child, ctx)),
                "enum" => children.extend(proto_enum(child, ctx)),
                "field" | "map_field" if ctx.include_fields => children.push(proto_field(child, ctx)),
                "oneof" if ctx.include_fields => children.extend(proto_oneof_fields(child, ctx)),
                _ => {}
            }
        }
    }
    Some(OutlineNode::new(NodeKind::Struct, name, signature, true, start_line, end_line).with_children(children))
}

fn proto_enum(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = proto_decl_name(node, "enum_name", ctx)?;
    let body = child_of_kind(node, "enum_body");
    let (start_line, end_line) = ctx.decl_span(node, &[], true);
    let signature = match body {
        Some(body) => ctx.header_before(node, Some(body)),
        None => ctx.first_line(node),
    };
    let mut children = Vec::new();
    if ctx.include_fields && let Some(body) = body {
        for field in named_children(body) {
            if field.kind() != "enum_field" {
                continue;
            }
            let Some(field_name) = child_of_kind(field, "enum_variant_name") else {
                continue;
            };
            let (field_start, field_end) = ctx.line_span(field);
            children.push(OutlineNode::new(
                NodeKind::Field,
                ExtractCtx::normalize_sig(ctx.node_text(field_name)),
                trim_statement(&ctx.first_line(field)),
                true,
                field_start,
                field_end,
            ));
        }
    }
    Some(OutlineNode::new(NodeKind::Enum, name, signature, true, start_line, end_line).with_children(children))
}

fn proto_service(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = proto_decl_name(node, "service_name", ctx)?;
    let body = child_of_kind(node, "service_body");
    let (start_line, end_line) = ctx.decl_span(node, &[], true);
    let signature = match body {
        Some(body) => ctx.header_before(node, Some(body)),
        None => ctx.first_line(node),
    };
    let mut children = Vec::new();
    if let Some(body) = body {
        for child in named_children(body) {
            if child.kind() != "rpc" {
                continue;
            }
            let Some(rpc_name) = child_of_kind(child, "rpc_name") else {
                continue;
            };
            let rpc_body = child_of_kind(child, "rpc_body");
            let rpc_signature = match rpc_body {
                Some(rpc_body) => ctx.header_before(child, Some(rpc_body)),
                None => ctx.first_line(child),
            };
            let (rpc_start, rpc_end) = ctx.line_span(child);
            children.push(OutlineNode::new(
                NodeKind::Method,
                ExtractCtx::normalize_sig(ctx.node_text(rpc_name)),
                rpc_signature,
                true,
                rpc_start,
                rpc_end,
            ));
        }
    }
    Some(OutlineNode::new(NodeKind::Interface, name, signature, true, start_line, end_line).with_children(children))
}

fn proto_field(node: Node<'_>, ctx: &ExtractCtx<'_>) -> OutlineNode {
    let name = child_of_kind(node, "field_name")
        .map(|name| ExtractCtx::normalize_sig(ctx.node_text(name)))
        .unwrap_or_default();
    let (start_line, end_line) = ctx.line_span(node);
    OutlineNode::new(
        NodeKind::Field,
        name,
        trim_statement(&ctx.first_line(node)),
        true,
        start_line,
        end_line,
    )
}

fn proto_oneof_fields(oneof: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let Some(body) = child_of_kind(oneof, "oneof_body") else {
        return out;
    };
    for field in named_children(body) {
        if field.kind() == "oneof_field" {
            out.push(proto_field(field, ctx));
        }
    }
    out
}

fn proto_decl_name(node: Node<'_>, kind: &str, ctx: &ExtractCtx<'_>) -> Option<String> {
    let name = child_of_kind(node, kind)?;
    let name = ExtractCtx::normalize_sig(ctx.node_text(name));
    (!name.is_empty()).then_some(name)
}

// ---------------------------------------------------------------------------
// GraphQL
// ---------------------------------------------------------------------------

fn graphql_nodes(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    for child in named_children(root) {
        if child.kind() == "document" {
            graphql_definitions(child, ctx, &mut out);
        }
    }
    out
}

fn graphql_definitions(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for child in named_children(container) {
        match child.kind() {
            "definition" | "type_system_definition" | "type_definition" | "executable_definition" => {
                graphql_definitions(child, ctx, out);
            }
            "object_type_definition" => out.extend(graphql_struct(
                child,
                "fields_definition",
                "field_definition",
                NodeKind::Struct,
                ctx,
            )),
            "interface_type_definition" => out.extend(graphql_struct(
                child,
                "fields_definition",
                "field_definition",
                NodeKind::Interface,
                ctx,
            )),
            "input_object_type_definition" => out.extend(graphql_struct(
                child,
                "input_fields_definition",
                "input_value_definition",
                NodeKind::Struct,
                ctx,
            )),
            "enum_type_definition" => out.extend(graphql_enum(child, ctx)),
            "union_type_definition" | "scalar_type_definition" => out.extend(graphql_type(child, ctx)),
            "directive_definition" => out.extend(graphql_directive(child, ctx)),
            "operation_definition" => out.extend(graphql_operation(child, ctx)),
            "fragment_definition" => out.extend(graphql_fragment(child, ctx)),
            _ => {}
        }
    }
}

fn graphql_struct(
    node: Node<'_>,
    body_kind: &str,
    field_kind: &str,
    kind: NodeKind,
    ctx: &ExtractCtx<'_>,
) -> Option<OutlineNode> {
    let name = graphql_name(node, ctx)?;
    let body = child_of_kind(node, body_kind);
    let signature = graphql_header(node, body, ctx);
    let children = match body {
        Some(body) if ctx.include_fields => graphql_fields(body, field_kind, ctx),
        _ => Vec::new(),
    };
    let (start_line, end_line) = ctx.line_span(node);
    Some(OutlineNode::new(kind, name, signature, true, start_line, end_line).with_children(children))
}

fn graphql_fields(body: Node<'_>, field_kind: &str, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    for field in named_children(body) {
        if field.kind() != field_kind {
            continue;
        }
        let Some(name) = graphql_name(field, ctx) else {
            continue;
        };
        let (start_line, end_line) = ctx.line_span(field);
        out.push(OutlineNode::new(
            NodeKind::Field,
            name,
            ExtractCtx::normalize_sig(ctx.node_text(field)),
            true,
            start_line,
            end_line,
        ));
    }
    out
}

fn graphql_enum(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = graphql_name(node, ctx)?;
    let body = child_of_kind(node, "enum_values_definition");
    let signature = graphql_header(node, body, ctx);
    let mut children = Vec::new();
    if ctx.include_fields && let Some(body) = body {
        for definition in named_children(body) {
            if definition.kind() != "enum_value_definition" {
                continue;
            }
            let Some(value) = child_of_kind(definition, "enum_value") else {
                continue;
            };
            let Some(value_name) = child_of_kind(value, "name") else {
                continue;
            };
            let (start_line, end_line) = ctx.line_span(definition);
            children.push(OutlineNode::new(
                NodeKind::Field,
                ExtractCtx::normalize_sig(ctx.node_text(value_name)),
                ExtractCtx::normalize_sig(ctx.node_text(definition)),
                true,
                start_line,
                end_line,
            ));
        }
    }
    let (start_line, end_line) = ctx.line_span(node);
    Some(OutlineNode::new(NodeKind::Enum, name, signature, true, start_line, end_line).with_children(children))
}

fn graphql_type(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = graphql_name(node, ctx)?;
    let (start_line, end_line) = ctx.line_span(node);
    Some(OutlineNode::new(
        NodeKind::Type,
        name,
        graphql_header(node, None, ctx),
        true,
        start_line,
        end_line,
    ))
}

fn graphql_directive(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let name = graphql_name(node, ctx)?;
    let (start_line, end_line) = ctx.line_span(node);
    Some(OutlineNode::new(
        NodeKind::Macro,
        name,
        graphql_header(node, None, ctx),
        true,
        start_line,
        end_line,
    ))
}

fn graphql_operation(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    // Anonymous operations have no `name` child and are intentionally skipped.
    let name = graphql_name(node, ctx)?;
    let body = child_of_kind(node, "selection_set");
    let signature = graphql_header(node, body, ctx);
    let (start_line, end_line) = ctx.line_span(node);
    Some(OutlineNode::new(NodeKind::Fn, name, signature, true, start_line, end_line))
}

fn graphql_fragment(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let fragment_name = child_of_kind(node, "fragment_name")?;
    let name = ExtractCtx::normalize_sig(ctx.node_text(fragment_name));
    let body = child_of_kind(node, "selection_set");
    let signature = graphql_header(node, body, ctx);
    let (start_line, end_line) = ctx.line_span(node);
    Some(OutlineNode::new(NodeKind::Fn, name, signature, true, start_line, end_line))
}

fn graphql_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let name = child_of_kind(node, "name")?;
    let name = ExtractCtx::normalize_sig(ctx.node_text(name));
    (!name.is_empty()).then_some(name)
}

/// Header text between an optional leading description and the body.
fn graphql_header(node: Node<'_>, body: Option<Node<'_>>, ctx: &ExtractCtx<'_>) -> String {
    let start = child_of_kind(node, "description").map_or(node.start_byte(), |description| description.end_byte());
    let end = body.map_or(node.end_byte(), |body| body.start_byte());
    ExtractCtx::normalize_sig(ctx.source.get(start..end).unwrap_or(""))
}

// ---------------------------------------------------------------------------
// LaTeX
// ---------------------------------------------------------------------------

const THEOREM_ENVIRONMENTS: [&str; 7] = [
    "theorem",
    "lemma",
    "proposition",
    "corollary",
    "definition",
    "proof",
    "example",
];

fn latex_nodes(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    latex_walk(root, ctx, &mut out);
    out
}

fn latex_walk(container: Node<'_>, ctx: &ExtractCtx<'_>, out: &mut Vec<OutlineNode>) {
    for child in named_children(container) {
        match child.kind() {
            "new_command_definition" => out.extend(latex_macro(child, ctx)),
            "theorem_definition" => out.extend(latex_newtheorem(child, ctx)),
            "part" | "chapter" | "section" | "subsection" | "subsubsection" | "paragraph" => {
                out.extend(latex_heading(child, ctx));
            }
            "generic_environment" => match latex_environment_name(child, ctx) {
                Some(name) if THEOREM_ENVIRONMENTS.contains(&name.as_str()) => {
                    out.extend(latex_theorem(child, ctx, &name));
                }
                // The `document` body (and figures/tables/abstracts) are containers only.
                _ => latex_walk(child, ctx, out),
            },
            _ => {}
        }
    }
}

fn latex_heading(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let title = node.child_by_field_name("text")?;
    let name = latex_group_text(title, ctx);
    if name.is_empty() {
        return None;
    }
    let label = child_of_kind(node, "label_definition");
    let signature = latex_signature(node, title, label, ctx);
    let (start_line, end_line) = ctx.line_span(node);
    let mut children = Vec::new();
    latex_walk(node, ctx, &mut children);
    Some(OutlineNode::new(NodeKind::Heading, name, signature, true, start_line, end_line).with_children(children))
}

fn latex_theorem(node: Node<'_>, ctx: &ExtractCtx<'_>, environment: &str) -> Option<OutlineNode> {
    let begin = node.child_by_field_name("begin")?;
    let title = begin
        .child_by_field_name("options")
        .map(|options| latex_group_text(options, ctx))
        .filter(|title| !title.is_empty());
    let label = child_of_kind(node, "label_definition");
    let label_name = label
        .and_then(|label| label.child_by_field_name("name"))
        .map(|name| latex_group_text(name, ctx))
        .filter(|name| !name.is_empty());
    let name = match (title, label_name) {
        (Some(title), _) => format!("{environment} ({title})"),
        (None, Some(label)) => format!("{environment} ({label})"),
        (None, None) => environment.to_string(),
    };
    let signature = latex_signature(begin, begin, label, ctx);
    let (start_line, end_line) = ctx.line_span(node);
    let mut children = Vec::new();
    latex_walk(node, ctx, &mut children);
    Some(OutlineNode::new(NodeKind::Theorem, name, signature, true, start_line, end_line).with_children(children))
}

fn latex_macro(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let declaration = node.child_by_field_name("declaration")?;
    let command = declaration.child_by_field_name("command")?;
    let name = ExtractCtx::normalize_sig(ctx.node_text(command));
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

fn latex_newtheorem(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let target = node.child_by_field_name("name")?;
    let name = latex_group_text(target, ctx);
    if name.is_empty() {
        return None;
    }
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

/// Environment name of a `\begin{...}` block; trailing `*` variants are folded in.
fn latex_environment_name(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    let begin = node.child_by_field_name("begin")?;
    let name = begin.child_by_field_name("name")?;
    let name = latex_group_text(name, ctx);
    let name = name.trim_end_matches('*');
    (!name.is_empty()).then(|| name.to_string())
}

/// Text of a `{...}`/`[...]` group, preferring the parsed inner `text` node.
fn latex_group_text(node: Node<'_>, ctx: &ExtractCtx<'_>) -> String {
    let inner = match node.child_by_field_name("text") {
        Some(text) => ctx.node_text(text),
        None => ctx.node_text(node),
    };
    if inner.trim_start().starts_with('[') {
        strip_group(inner, '[', ']')
    } else {
        strip_group(inner, '{', '}')
    }
}

/// Signature from the command up to its title group, keeping a nearby `\label{...}`.
fn latex_signature(node: Node<'_>, end: Node<'_>, label: Option<Node<'_>>, ctx: &ExtractCtx<'_>) -> String {
    let end_byte = match label {
        Some(label) if label.start_position().row <= end.end_position().row + 1 => label.end_byte(),
        _ => end.end_byte(),
    };
    ExtractCtx::normalize_sig(ctx.source.get(node.start_byte()..end_byte).unwrap_or(""))
        .replace(" \\label", "\\label")
}

// ---------------------------------------------------------------------------
// BibTeX
// ---------------------------------------------------------------------------

const BIBTEX_TITLE_CHARS: usize = 60;

fn bibtex_nodes(root: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let document = child_of_kind(root, "document").unwrap_or(root);
    for entry in named_children(document) {
        if entry.kind() == "entry" {
            out.extend(bibtex_entry(entry, ctx));
        }
    }
    out
}

fn bibtex_entry(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<OutlineNode> {
    let entry_type = node
        .child_by_field_name("ty")
        .map(|ty| ExtractCtx::normalize_sig(ctx.node_text(ty)))?;
    let key = node
        .child_by_field_name("key")
        .map(|key| ExtractCtx::normalize_sig(ctx.node_text(key)))?;
    if key.is_empty() {
        return None;
    }
    let mut signature = format!("{entry_type}{{{key}}}");
    if let Some(title) = bibtex_title(node, ctx) {
        signature.push_str(" — ");
        signature.push_str(&truncate_chars(&title, BIBTEX_TITLE_CHARS));
    }
    let (start_line, end_line) = ctx.line_span(node);
    let children = if ctx.include_fields {
        bibtex_fields(node, ctx)
    } else {
        Vec::new()
    };
    Some(OutlineNode::new(
        NodeKind::Key,
        key,
        ExtractCtx::normalize_sig(&signature),
        true,
        start_line,
        end_line,
    )
    .with_children(children))
}

fn bibtex_title(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Option<String> {
    for field in named_children(node) {
        if field.kind() != "field" {
            continue;
        }
        let Some(name) = field.child_by_field_name("name") else {
            continue;
        };
        if !ctx.node_text(name).trim().eq_ignore_ascii_case("title") {
            continue;
        }
        let Some(value) = field.child_by_field_name("value") else {
            continue;
        };
        let title = strip_group(strip_quotes(ctx.node_text(value)), '{', '}');
        return (!title.is_empty()).then_some(title);
    }
    None
}

fn bibtex_fields(node: Node<'_>, ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    for field in named_children(node) {
        if field.kind() != "field" {
            continue;
        }
        let Some(name) = field.child_by_field_name("name") else {
            continue;
        };
        let (start_line, end_line) = ctx.line_span(field);
        out.push(OutlineNode::new(
            NodeKind::Field,
            ctx.node_text(name).trim().to_string(),
            ExtractCtx::normalize_sig(ctx.node_text(field)),
            true,
            start_line,
            end_line,
        ));
    }
    out
}
