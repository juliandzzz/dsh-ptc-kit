//! Lean 4 structural extractor (pure-Rust command scanner).
//!
//! Pure-Rust scanning is deliberate: Lean 4 syntax is extensible (e.g. Mathlib `lemma`,
//! `opaque`, custom `macro`/`syntax`/`elab`, anonymous `instance`), which causes static
//! tree-sitter-lean grammars to emit cascading `ERROR` nodes and swallow `end` boundaries.

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

const DECL_MODIFIERS: &[&str] = &[
    "private",
    "protected",
    "noncomputable",
    "partial",
    "unsafe",
    "scoped",
    "local",
];

const BOUNDARY_ONLY_COMMANDS: &[&str] = &[
    "import",
    "open",
    "variable",
    "variables",
    "universe",
    "universes",
    "set_option",
    "attribute",
    "export",
    "deriving",
    "initialize",
    "builtin_initialize",
    "register_simp_attr",
    "add_decl_doc",
    "#check",
    "#eval",
    "#print",
    "#reduce",
    "#guard",
    "#guard_msgs",
];

enum ScopeKind {
    Namespace { name: String, sig: String, start_line: usize },
    Section { name: Option<String>, sig: String, start_line: usize },
    Mutual,
}

struct ActiveScope {
    kind: ScopeKind,
    children: Vec<OutlineNode>,
}

struct PendingDecl {
    kind: NodeKind,
    name: String,
    keyword: &'static str,
    public: bool,
    start_line: usize,
    decl_line: usize,
    indent: usize,
}

enum LineCommand {
    Namespace { name: String, sig: String },
    Section { name: Option<String>, sig: String },
    Mutual,
    End { name: Option<String> },
    Decl {
        kind: NodeKind,
        keyword: &'static str,
        name: String,
        public: bool,
    },
    BoundaryOnly,
}

pub fn extract(ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let lines = ctx.lines;
    let mut root_nodes: Vec<OutlineNode> = Vec::new();
    let mut scopes: Vec<ActiveScope> = Vec::new();
    let mut pending_decl: Option<PendingDecl> = None;
    // First line of the run of doc comments / `@[...]` lines attached above the next declaration.
    let mut pending_lead_start: Option<usize> = None;
    let mut comment_depth: usize = 0;

    for (idx, &raw_line) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let (code_slice, next_depth) = strip_comments(raw_line, comment_depth);
        let was_in_comment = comment_depth > 0;
        comment_depth = next_depth;

        let indent = leading_spaces(raw_line);
        let in_mutual = matches!(scopes.last().map(|s| &s.kind), Some(ScopeKind::Mutual));
        let max_cmd_indent = if in_mutual { 4 } else { 0 };

        let trimmed = code_slice.trim();
        if trimmed.is_empty() {
            if raw_line.trim().is_empty() {
                // A blank line outside a comment ends any leading attachment (blank lines
                // inside a multi-line doc comment do not).
                if comment_depth == 0 {
                    pending_lead_start = None;
                }
            } else if !was_in_comment
                && indent <= max_cmd_indent
                && raw_line.trim_start().starts_with("/--")
            {
                // `/-- ... -/` documents the declaration (or `@[...]` group) below it.
                pending_lead_start.get_or_insert(line_no);
            }
            continue;
        }

        // Skip continuation lines of a block comment.
        if was_in_comment && raw_line.trim_start().starts_with("-/") {
            continue;
        }

        if indent > max_cmd_indent {
            continue;
        }

        // Track `@[...]` attribute lines attached immediately above a declaration.
        if trimmed.starts_with("@[") && !has_decl_after_attrs(trimmed) {
            let lead_start = pending_lead_start.unwrap_or(line_no);
            finish_pending(&mut pending_decl, lead_start.saturating_sub(1), lines, ctx.include_fields, &mut scopes, &mut root_nodes);
            pending_lead_start.get_or_insert(line_no);
            continue;
        }

        let Some(cmd) = parse_line_command(trimmed) else {
            // An ordinary column-0 non-command line isn't an attribute attachment.
            if pending_decl.is_none() {
                pending_lead_start = None;
            }
            continue;
        };

        let effective_start = pending_lead_start.take().unwrap_or(line_no);
        finish_pending(
            &mut pending_decl,
            effective_start.saturating_sub(1),
            lines,
            ctx.include_fields,
            &mut scopes,
            &mut root_nodes,
        );

        match cmd {
            LineCommand::Namespace { name, sig } => {
                scopes.push(ActiveScope {
                    kind: ScopeKind::Namespace { name, sig, start_line: line_no },
                    children: Vec::new(),
                });
            }
            LineCommand::Section { name, sig } => {
                scopes.push(ActiveScope {
                    kind: ScopeKind::Section { name, sig, start_line: line_no },
                    children: Vec::new(),
                });
            }
            LineCommand::Mutual => {
                scopes.push(ActiveScope {
                    kind: ScopeKind::Mutual,
                    children: Vec::new(),
                });
            }
            LineCommand::End { name } => {
                close_scope(&mut scopes, &mut root_nodes, name.as_deref(), line_no);
            }
            LineCommand::Decl { kind, keyword, name, public } => {
                pending_decl = Some(PendingDecl {
                    kind,
                    name,
                    keyword,
                    public,
                    start_line: effective_start,
                    decl_line: line_no,
                    indent,
                });
            }
            LineCommand::BoundaryOnly => {}
        }
    }

    let last_line = lines.len();
    finish_pending(
        &mut pending_decl,
        last_line,
        lines,
        ctx.include_fields,
        &mut scopes,
        &mut root_nodes,
    );
    while !scopes.is_empty() {
        close_scope(&mut scopes, &mut root_nodes, None, trim_trailing_blanks(lines, 1, last_line));
    }

    root_nodes
}

fn push_node(scopes: &mut [ActiveScope], root_nodes: &mut Vec<OutlineNode>, node: OutlineNode) {
    if let Some(scope) = scopes.last_mut() {
        scope.children.push(node);
    } else {
        root_nodes.push(node);
    }
}

fn close_scope(
    scopes: &mut Vec<ActiveScope>,
    root_nodes: &mut Vec<OutlineNode>,
    end_name: Option<&str>,
    end_line: usize,
) {
    let Some(scope) = scopes.pop() else {
        return;
    };
    match scope.kind {
        ScopeKind::Mutual => {
            for child in scope.children {
                push_node(scopes, root_nodes, child);
            }
        }
        ScopeKind::Namespace { name, sig, start_line } => {
            let node = OutlineNode::new(NodeKind::Module, name, sig, true, start_line, end_line)
                .with_children(scope.children);
            push_node(scopes, root_nodes, node);
        }
        ScopeKind::Section { name, sig, start_line } => {
            if let Some(section_name) = name {
                let node = OutlineNode::new(NodeKind::Module, section_name, sig, true, start_line, end_line)
                    .with_children(scope.children);
                push_node(scopes, root_nodes, node);
            } else {
                // Anonymous `section` / `noncomputable section`: hoist children without adding a synthetic wrapper.
                let _ = end_name;
                for child in scope.children {
                    push_node(scopes, root_nodes, child);
                }
            }
        }
    }
}

fn finish_pending(
    pending: &mut Option<PendingDecl>,
    raw_end: usize,
    lines: &[&str],
    include_fields: bool,
    scopes: &mut [ActiveScope],
    root_nodes: &mut Vec<OutlineNode>,
) {
    let Some(decl) = pending.take() else {
        return;
    };
    let end_line = trim_decl_end(lines, decl.start_line, raw_end.max(decl.start_line));
    let sig = build_signature(lines, decl.decl_line, end_line);
    let children = if include_fields {
        match decl.keyword {
            "structure" | "class" => extract_structure_fields(lines, decl.decl_line, end_line, decl.indent),
            "inductive" | "coinductive" => extract_inductive_ctors(lines, decl.decl_line, end_line, decl.indent),
            _ => Vec::new(),
        }
    } else {
        Vec::new()
    };
    let node = OutlineNode::new(
        decl.kind,
        decl.name,
        sig,
        decl.public,
        decl.start_line,
        end_line,
    )
    .with_children(children);
    push_node(scopes, root_nodes, node);
}

fn trim_decl_end(lines: &[&str], start_line: usize, mut end_line: usize) -> usize {
    end_line = end_line.min(lines.len()).max(start_line);
    while end_line > start_line {
        let t = lines[end_line - 1].trim();
        if t.is_empty() || t.starts_with("--") {
            end_line -= 1;
            continue;
        }
        if (t.starts_with("/--") || t.starts_with("/-")) && t.ends_with("-/") {
            end_line -= 1;
            continue;
        }
        if t.ends_with("-/")
            && !t.starts_with("/-")
            && let Some(open_line) = find_block_comment_start(lines, start_line, end_line)
        {
            end_line = open_line - 1;
            continue;
        }
        break;
    }
    end_line.max(start_line)
}

fn find_block_comment_start(lines: &[&str], min_line: usize, end_line: usize) -> Option<usize> {
    let mut depth = 0usize;
    for line_no in (min_line..=end_line).rev() {
        let t = lines[line_no - 1].trim();
        if t.ends_with("-/") {
            depth += 1;
        }
        if t.starts_with("/-") {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return (line_no > min_line).then_some(line_no);
            }
        }
    }
    None
}

fn trim_trailing_blanks(lines: &[&str], start_line: usize, mut end_line: usize) -> usize {
    end_line = end_line.min(lines.len()).max(start_line);
    while end_line > start_line && lines[end_line - 1].trim().is_empty() {
        end_line -= 1;
    }
    end_line
}

/// Build a single-line declaration header stopping before `:=`, `where`, or `| ` arms.
fn build_signature(lines: &[&str], decl_line: usize, end_line: usize) -> String {
    let mut parts = Vec::new();
    let limit = end_line.min(decl_line + 12);
    for line_no in decl_line..=limit {
        let (code, _) = strip_comments(lines[line_no - 1], 0);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            if !parts.is_empty() {
                break;
            }
            continue;
        }
        // Pattern-matching arm or constructor line starts the body.
        if line_no > decl_line && (trimmed.starts_with("| ") || trimmed == "|") {
            break;
        }
        if let Some(cut) = find_body_delimiter(trimmed) {
            let head = trimmed[..cut].trim();
            if !head.is_empty() {
                parts.push(head.to_string());
            }
            break;
        }
        parts.push(trimmed.to_string());
    }
    ExtractCtx::normalize_sig(&parts.join(" "))
}

/// Find byte offset of `:=`, `=>`, or standalone `where` outside strings/brackets.
fn find_body_delimiter(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut in_str = false;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b':' if paren == 0 && bracket == 0 && brace == 0 && i + 1 < bytes.len() && bytes[i + 1] == b'=' => {
                return Some(i);
            }
            b'=' if paren == 0 && bracket == 0 && brace == 0 && i + 1 < bytes.len() && bytes[i + 1] == b'>' => {
                return Some(i);
            }
            b'w' if paren == 0 && bracket == 0 && brace == 0 && line[i..].starts_with("where") => {
                let before_ok = i == 0 || bytes[i - 1].is_ascii_whitespace();
                let after_idx = i + 5;
                let after_ok = after_idx == bytes.len() || bytes[after_idx].is_ascii_whitespace();
                if before_ok && after_ok {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn extract_structure_fields(lines: &[&str], decl_line: usize, end_line: usize, base_indent: usize) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    let mut after_where = lines[decl_line - 1].contains("where");
    for line_no in (decl_line + 1)..=end_line {
        let raw = lines[line_no - 1];
        let (code, _) = strip_comments(raw, 0);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "where" || trimmed.ends_with(" where") {
            after_where = true;
            continue;
        }
        if trimmed.starts_with("deriving ") || trimmed == "deriving" {
            break;
        }
        if !after_where || leading_spaces(raw) <= base_indent {
            continue;
        }
        // Field line looks like `name : Type` or `name (x : T) : R`.
        let first = first_ident(trimmed);
        if let Some(name) = first && !matches!(name, "private" | "protected" | "where" | "deriving") && trimmed.contains(':') {
            let sig = ExtractCtx::normalize_sig(trimmed.split(":=").next().unwrap_or(trimmed));
            out.push(OutlineNode::new(NodeKind::Field, name, sig, true, line_no, line_no));
        }
    }
    out
}

fn extract_inductive_ctors(lines: &[&str], decl_line: usize, end_line: usize, _base_indent: usize) -> Vec<OutlineNode> {
    let mut out = Vec::new();
    for line_no in (decl_line + 1)..=end_line {
        let (code, _) = strip_comments(lines[line_no - 1], 0);
        let trimmed = code.trim();
        if trimmed.starts_with("deriving ") || trimmed == "deriving" {
            break;
        }
        let Some(rest) = trimmed.strip_prefix('|') else {
            continue;
        };
        let rest = rest.trim();
        if let Some(name) = first_ident(rest) {
            let sig = ExtractCtx::normalize_sig(trimmed);
            out.push(OutlineNode::new(NodeKind::Field, name, sig, true, line_no, line_no));
        }
    }
    out
}

fn has_decl_after_attrs(trimmed: &str) -> bool {
    let rest = skip_leading_attrs(trimmed);
    !rest.is_empty()
}

fn skip_leading_attrs(mut s: &str) -> &str {
    loop {
        let t = s.trim_start();
        let Some(after_at) = t.strip_prefix("@[") else {
            return t;
        };
        let mut depth = 1usize;
        let mut end = None;
        for (i, ch) in after_at.char_indices() {
            match ch {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        match end {
            Some(pos) => s = &after_at[pos..],
            None => return "",
        }
    }
}

fn parse_line_command(trimmed: &str) -> Option<LineCommand> {
    let mut rest = skip_leading_attrs(trimmed);
    let mut public = true;
    loop {
        let (tok, after) = split_first_token(rest)?;
        if DECL_MODIFIERS.contains(&tok) {
            if tok == "private" {
                public = false;
            }
            rest = after;
            continue;
        }
        break;
    }

    let (kw, after) = split_first_token(rest)?;
    if BOUNDARY_ONLY_COMMANDS.contains(&kw) {
        return Some(LineCommand::BoundaryOnly);
    }

    match kw {
        "namespace" => {
            let name = first_ident(after)?.to_string();
            Some(LineCommand::Namespace { sig: format!("namespace {name}"), name })
        }
        "section" => {
            let name = first_ident(after).map(ToString::to_string);
            let sig = match &name {
                Some(n) => format!("section {n}"),
                None => "section".to_string(),
            };
            Some(LineCommand::Section { name, sig })
        }
        "mutual" => Some(LineCommand::Mutual),
        "end" => {
            let name = first_ident(after).map(ToString::to_string);
            Some(LineCommand::End { name })
        }
        "theorem" | "lemma" | "axiom" => {
            let name = first_ident(after)?.to_string();
            let keyword = match kw {
                "theorem" => "theorem",
                "lemma" => "lemma",
                _ => "axiom",
            };
            Some(LineCommand::Decl { kind: NodeKind::Theorem, keyword, name, public })
        }
        "def" | "abbrev" | "opaque" => {
            let name = first_ident(after)?.to_string();
            let (kind, keyword) = match kw {
                "def" => (NodeKind::Fn, "def"),
                "abbrev" => (NodeKind::Type, "abbrev"),
                _ => (NodeKind::Fn, "opaque"),
            };
            Some(LineCommand::Decl { kind, keyword, name, public })
        }
        "structure" => {
            let name = first_ident(after)?.to_string();
            Some(LineCommand::Decl { kind: NodeKind::Struct, keyword: "structure", name, public })
        }
        "class" => {
            let name = first_ident(after)?.to_string();
            Some(LineCommand::Decl { kind: NodeKind::Trait, keyword: "class", name, public })
        }
        "inductive" | "coinductive" => {
            let name = first_ident(after)?.to_string();
            let keyword = if kw == "inductive" { "inductive" } else { "coinductive" };
            Some(LineCommand::Decl { kind: NodeKind::Enum, keyword, name, public })
        }
        "instance" => {
            let name = parse_instance_name(after);
            Some(LineCommand::Decl { kind: NodeKind::Impl, keyword: "instance", name, public })
        }
        "macro" | "macro_rules" | "syntax" | "elab" | "elab_rules" | "notation" | "infixl" | "infixr" | "prefix" | "postfix" | "declare_syntax_cat" => {
            let name = parse_macro_name(kw, after);
            Some(LineCommand::Decl { kind: NodeKind::Macro, keyword: "macro", name, public })
        }
        _ => None,
    }
}

fn parse_instance_name(after: &str) -> String {
    let trimmed = after.trim_start();
    // Named instance: `instance instFoo : Class T where` or `instance instFoo (x : T) : ...`.
    if let Some(ident) = first_ident(trimmed) {
        return ident.to_string();
    }
    // Anonymous instance: `instance : Repr Expr where` or `instance [DecidableEq α] : ...`.
    if let Some(colon) = trimmed.find(':') {
        let rhs = trimmed[colon + 1..].trim();
        let head = rhs
            .split("where")
            .next()
            .unwrap_or(rhs)
            .split(":=")
            .next()
            .unwrap_or(rhs)
            .trim();
        if !head.is_empty() {
            return ExtractCtx::normalize_sig(head);
        }
    }
    "instance".to_string()
}

fn parse_macro_name(kw: &str, after: &str) -> String {
    let trimmed = after.trim();
    if let Some(stripped) = trimmed.strip_prefix('"')
        && let Some(end) = stripped.find('"')
        && end > 0
    {
        return stripped[..end].to_string();
    }
    first_ident(trimmed).unwrap_or(kw).to_string()
}

fn split_first_token(s: &str) -> Option<(&str, &str)> {
    let t = s.trim_start();
    if t.is_empty() {
        return None;
    }
    let end = t.find(char::is_whitespace).unwrap_or(t.len());
    Some((&t[..end], t[end..].trim_start()))
}

fn first_ident(s: &str) -> Option<&str> {
    let t = s.trim_start();
    let first = t.chars().next()?;
    if !(first.is_alphabetic() || first == '_') {
        return None;
    }
    let end = t
        .char_indices()
        .find(|&(_, c)| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '\'' | '!' | '?')))
        .map(|(i, _)| i)
        .unwrap_or(t.len());
    let ident = t[..end].trim_end_matches('.');
    (!ident.is_empty()).then_some(ident)
}

fn leading_spaces(line: &str) -> usize {
    line.bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .map(|b| if b == b'\t' { 2 } else { 1 })
        .sum()
}

/// Strip `--` line comments and nested `/- ... -/` block comments from a single line.
fn strip_comments(line: &str, mut depth: usize) -> (String, usize) {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut in_str = false;
    while i < bytes.len() {
        if depth > 0 {
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'-' {
                depth += 1;
                i += 2;
                continue;
            }
            if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'/' {
                depth -= 1;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_str {
            let ch = line[i..].chars().next().unwrap();
            out.push(ch);
            if ch == '\\' && i + 1 < bytes.len() {
                i += ch.len_utf8();
                let next = line[i..].chars().next().unwrap();
                out.push(next);
                i += next.len_utf8();
                continue;
            }
            if ch == '"' {
                in_str = false;
            }
            i += ch.len_utf8();
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            break;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'-' {
            depth += 1;
            i += 2;
            continue;
        }
        let ch = line[i..].chars().next().unwrap();
        if ch == '"' {
            in_str = true;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    (out, depth)
}
