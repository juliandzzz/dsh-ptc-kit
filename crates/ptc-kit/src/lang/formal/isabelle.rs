//! Isabelle/HOL structural extractor (bounded line scanner).
//!
//! Isabelle outer syntax is newline-delimited rather than period-terminated, and
//! its cartouches and nested comments hide syntax that must not open declarations.
//! This scanner masks comments, strings, and cartouches, then treats a keyword at
//! column zero as an outer command. A declaration owns every following line until
//! the next outer command, so `proof ... qed`, `by`, and `apply ... done` are part
//! of the declaration span. `theory`/`locale`/`context`/`class`/`instantiation`
//! blocks nest their declarations until the matching `end`.

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

const BOUNDARY_WORDS: &[&str] = &[
    "theory",
    "section",
    "subsection",
    "subsubsection",
    "paragraph",
    "chapter",
    "text",
    "text_raw",
    "locale",
    "context",
    "experiment",
    "instantiation",
    "overloading",
    "class",
    "definition",
    "abbreviation",
    "fun",
    "function",
    "primrec",
    "inductive",
    "coinductive",
    "datatype",
    "record",
    "type_synonym",
    "typedecl",
    "axiomatization",
    "axiom",
    "theorem",
    "lemma",
    "corollary",
    "proposition",
    "schematic_goal",
    "interpretation",
    "global_interpretation",
    "sublocale",
    "method_setup",
    "attribute_setup",
    "declaration",
    "setup",
    "ML",
    "ML_file",
    "ML_export",
    "local_setup",
    "oracle",
    "simproc_setup",
    "bundle",
    "named_theorems",
    "notation",
    "translations",
    "no_notation",
    "unbundle",
    "declare",
    "lemmas",
    "datatype_compat",
    "primcorec",
    "corec",
    "codatatype",
    "bnf",
    "lift_bnf",
    "free_constructors",
    "old_rep_datatype",
    "rep_datatype",
    "typedef",
    "setup_lifting",
    "lift_definition",
    "quotient_type",
    "quotient_definition",
    "derive",
    "values",
    "value",
    "term",
    "prop",
    "thm",
    "syntax",
    "no_syntax",
    "consts",
    "print_translation",
    "parse_translation",
    "typed_print_translation",
    "syntax_declaration",
    "print_theorems",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Plain,
    Datatype,
    Record,
    Scope,
}

struct Pending {
    keyword: &'static str,
    kind: NodeKind,
    shape: Shape,
    start_line: usize,
}

struct Scope {
    name: String,
    kind: NodeKind,
    signature: String,
    start_line: usize,
    children: Vec<OutlineNode>,
}

#[derive(Default)]
struct LexState {
    comment_depth: usize,
    in_string: bool,
    cartouche_depth: usize,
}

pub fn extract(ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let mut state = LexState::default();
    let mut code_lines = Vec::with_capacity(ctx.lines.len());
    let mut scopes: Vec<Scope> = Vec::new();
    let mut root_nodes = Vec::new();
    let mut pending: Option<Pending> = None;
    let mut previous_significant = 0;
    for (index, raw) in ctx.lines.iter().enumerate() {
        let line_no = index + 1;
        let masked = mask_line(raw, &mut state);
        let trimmed = masked.trim_start();
        let indented = masked.len() > trimmed.len();
        code_lines.push(masked.clone());
        if trimmed.is_empty() {
            continue;
        }
        if indented {
            previous_significant = line_no;
            continue;
        }
        let Some((word, rest)) = leading_word(trimmed) else {
            previous_significant = line_no;
            continue;
        };
        if word == "begin" {
            if pending
                .as_ref()
                .is_some_and(|pending| pending.shape == Shape::Scope)
            {
                let pending = pending.take().expect("pending scope");
                open_scope(pending, line_no, &code_lines, &mut scopes);
            }
            previous_significant = line_no;
            continue;
        }
        if word == "end" {
            finish_pending(
                &mut pending,
                previous_significant,
                &code_lines,
                ctx.include_fields,
                &mut scopes,
                &mut root_nodes,
            );
            close_scope(&mut scopes, &mut root_nodes, line_no);
            previous_significant = line_no;
            continue;
        }
        if !BOUNDARY_WORDS.contains(&word) {
            previous_significant = line_no;
            continue;
        }
        finish_pending(
            &mut pending,
            previous_significant,
            &code_lines,
            ctx.include_fields,
            &mut scopes,
            &mut root_nodes,
        );
        previous_significant = line_no;
        if is_heading(word) {
            let node = heading_node(raw, line_no, word);
            push_node(&mut scopes, &mut root_nodes, node);
            continue;
        }
        if matches!(word, "text" | "text_raw") {
            continue;
        }
        let Some((kind, shape)) = declaration_meta(word) else {
            continue;
        };
        let pending_next = Pending {
            keyword: word_static(word),
            kind,
            shape,
            start_line: line_no,
        };
        if shape == Shape::Scope && contains_word(rest, "begin") {
            open_scope(pending_next, line_no, &code_lines, &mut scopes);
        } else {
            pending = Some(pending_next);
        }
    }
    finish_pending(
        &mut pending,
        previous_significant,
        &code_lines,
        ctx.include_fields,
        &mut scopes,
        &mut root_nodes,
    );
    while let Some(scope) = scopes.pop() {
        let end_line = trim_trailing_blank_lines(&code_lines, scope.start_line, code_lines.len());
        let node = OutlineNode::new(
            scope.kind,
            scope.name,
            scope.signature,
            true,
            scope.start_line,
            end_line.max(scope.start_line),
        )
        .with_children(scope.children);
        push_node(&mut scopes, &mut root_nodes, node);
    }
    root_nodes
}

fn mask_line(raw: &str, state: &mut LexState) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut index = 0;
    let mut mask_string = state.in_string;
    while index < raw.len() {
        let rest = &raw[index..];
        if state.comment_depth > 0 {
            if rest.starts_with("(*") {
                state.comment_depth += 1;
                out.push_str("  ");
                index += 2;
            } else if rest.starts_with("*)") {
                state.comment_depth -= 1;
                out.push_str("  ");
                index += 2;
            } else {
                out.push(' ');
                index += char_len(rest);
            }
            continue;
        }
        if state.cartouche_depth > 0 {
            if rest.starts_with("\\<open>") {
                state.cartouche_depth += 1;
                out.push_str("       ");
                index += 7;
            } else if rest.starts_with("\\<close>") {
                state.cartouche_depth -= 1;
                out.push_str("        ");
                index += 8;
            } else if rest.starts_with("{*") {
                state.cartouche_depth += 1;
                out.push_str("  ");
                index += 2;
            } else if rest.starts_with("*}") {
                state.cartouche_depth -= 1;
                out.push_str("  ");
                index += 2;
            } else if rest.starts_with('‹') {
                state.cartouche_depth += 1;
                out.push(' ');
                index += '‹'.len_utf8();
            } else if rest.starts_with('›') {
                state.cartouche_depth -= 1;
                out.push(' ');
                index += '›'.len_utf8();
            } else {
                out.push(' ');
                index += char_len(rest);
            }
            continue;
        }
        if state.in_string {
            if mask_string {
                if rest.starts_with('"') {
                    state.in_string = false;
                    mask_string = false;
                    out.push(' ');
                    index += 1;
                } else {
                    out.push(' ');
                    index += char_len(rest);
                }
                continue;
            }
            if rest.starts_with('\\') {
                out.push('\\');
                if let Some(next) = rest['\\'.len_utf8()..].chars().next() {
                    out.push(next);
                    index += 1 + next.len_utf8();
                } else {
                    index += 1;
                }
                continue;
            }
            if rest.starts_with('"') {
                state.in_string = false;
                out.push('"');
                index += 1;
                continue;
            }
            let ch = rest.chars().next().expect("non-empty rest");
            out.push(ch);
            index += ch.len_utf8();
            continue;
        }
        if rest.starts_with("(*") {
            state.comment_depth = 1;
            out.push_str("  ");
            index += 2;
            continue;
        }
        if rest.starts_with("{*") {
            state.cartouche_depth = 1;
            out.push_str("  ");
            index += 2;
            continue;
        }
        if rest.starts_with("\\<open>") {
            state.cartouche_depth = 1;
            out.push_str("       ");
            index += 7;
            continue;
        }
        if rest.starts_with('‹') {
            state.cartouche_depth = 1;
            out.push(' ');
            index += '‹'.len_utf8();
            continue;
        }
        if rest.starts_with('"') {
            state.in_string = true;
            mask_string = false;
            out.push('"');
            index += 1;
            continue;
        }
        let ch = rest.chars().next().expect("non-empty rest");
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

fn char_len(text: &str) -> usize {
    text.chars().next().map_or(0, char::len_utf8)
}

fn leading_word(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    (end > 0).then(|| (&trimmed[..end], &trimmed[end..]))
}

fn is_heading(word: &str) -> bool {
    matches!(
        word,
        "section" | "subsection" | "subsubsection" | "paragraph" | "chapter"
    )
}

fn declaration_meta(word: &str) -> Option<(NodeKind, Shape)> {
    match word {
        "theory" | "locale" | "context" | "experiment" => Some((NodeKind::Module, Shape::Scope)),
        "class" => Some((NodeKind::Trait, Shape::Scope)),
        "instantiation" | "overloading" => Some((NodeKind::Impl, Shape::Scope)),
        "datatype" => Some((NodeKind::Enum, Shape::Datatype)),
        "record" => Some((NodeKind::Struct, Shape::Record)),
        "inductive" | "coinductive" => Some((NodeKind::Fn, Shape::Plain)),
        "definition" | "abbreviation" | "fun" | "function" | "primrec" => {
            Some((NodeKind::Fn, Shape::Plain))
        }
        "type_synonym" | "typedecl" => Some((NodeKind::Type, Shape::Plain)),
        "axiom" | "axiomatization" | "theorem" | "lemma" | "corollary" | "proposition"
        | "schematic_goal" => Some((NodeKind::Theorem, Shape::Plain)),
        "interpretation" | "global_interpretation" | "sublocale" => {
            Some((NodeKind::Impl, Shape::Plain))
        }
        "method_setup" | "attribute_setup" | "declaration" | "setup" | "ML" | "ML_file"
        | "ML_export" | "local_setup" | "oracle" | "simproc_setup" | "bundle"
        | "named_theorems" => Some((NodeKind::Macro, Shape::Plain)),
        _ => None,
    }
}

fn word_static(word: &str) -> &'static str {
    BOUNDARY_WORDS
        .iter()
        .copied()
        .find(|candidate| *candidate == word)
        .unwrap_or("")
}

fn contains_word(text: &str, word: &str) -> bool {
    text.split(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '_' | '\'')))
        .any(|token| token == word)
}

fn open_scope(pending: Pending, begin_line: usize, code_lines: &[String], scopes: &mut Vec<Scope>) {
    let header = header_text(code_lines, pending.start_line, begin_line);
    let signature = build_signature(&header, pending.keyword, Shape::Scope);
    let name = pending_name(&header, pending.keyword);
    scopes.push(Scope {
        name,
        kind: pending.kind,
        signature,
        start_line: pending.start_line,
        children: Vec::new(),
    });
}

fn finish_pending(
    pending: &mut Option<Pending>,
    end_line: usize,
    code_lines: &[String],
    include_fields: bool,
    scopes: &mut [Scope],
    root_nodes: &mut Vec<OutlineNode>,
) {
    let Some(pending) = pending.take() else {
        return;
    };
    let end_line = trim_trailing_blank_lines(
        code_lines,
        pending.start_line,
        end_line.max(pending.start_line),
    );
    let header_end = end_line.min(pending.start_line + 24);
    let header = header_text(code_lines, pending.start_line, header_end);
    let signature = build_signature(&header, pending.keyword, pending.shape);
    let name = pending_name(&header, pending.keyword);
    let children = match pending.shape {
        Shape::Datatype if include_fields => {
            datatype_fields(code_lines, pending.start_line, end_line)
        }
        Shape::Record if include_fields => record_fields(code_lines, pending.start_line, end_line),
        _ => Vec::new(),
    };
    let node = OutlineNode::new(
        pending.kind,
        name,
        signature,
        true,
        pending.start_line,
        end_line.max(pending.start_line),
    )
    .with_children(children);
    push_node(scopes, root_nodes, node);
}

fn close_scope(scopes: &mut Vec<Scope>, root_nodes: &mut Vec<OutlineNode>, end_line: usize) {
    let Some(scope) = scopes.pop() else {
        return;
    };
    let node = OutlineNode::new(
        scope.kind,
        scope.name,
        scope.signature,
        true,
        scope.start_line,
        end_line.max(scope.start_line),
    )
    .with_children(scope.children);
    push_node(scopes, root_nodes, node);
}

fn push_node(scopes: &mut [Scope], root_nodes: &mut Vec<OutlineNode>, node: OutlineNode) {
    if let Some(scope) = scopes.last_mut() {
        scope.children.push(node);
    } else {
        root_nodes.push(node);
    }
}

fn heading_node(raw: &str, line_no: usize, keyword: &str) -> OutlineNode {
    let rest = raw.trim_start().strip_prefix(keyword).unwrap_or(raw);
    let title = cartouche_title(rest)
        .or_else(|| first_name(rest))
        .unwrap_or_else(|| keyword.to_string());
    OutlineNode::new(
        NodeKind::Heading,
        title,
        ExtractCtx::normalize_sig(raw.trim()),
        true,
        line_no,
        line_no,
    )
}

fn cartouche_title(text: &str) -> Option<String> {
    if let Some(rest) = text.split_once('‹').map(|(_, rest)| rest)
        && let Some((title, _)) = rest.split_once('›')
    {
        return Some(ExtractCtx::normalize_sig(title.trim()));
    }
    let rest = text.split_once("\\<open>").map(|(_, rest)| rest)?;
    let (title, _) = rest.split_once("\\<close>")?;
    Some(ExtractCtx::normalize_sig(title.trim()))
}

fn header_text(code_lines: &[String], start_line: usize, end_line: usize) -> String {
    let start = start_line.saturating_sub(1).min(code_lines.len());
    let end = end_line.min(code_lines.len());
    code_lines[start..end].join(" ")
}

fn build_signature(header: &str, keyword: &str, shape: Shape) -> String {
    let (words, symbols): (&[&str], &[char]) = match shape {
        Shape::Scope => (&["begin"], &['=']),
        Shape::Datatype | Shape::Record => (&[], &['=']),
        Shape::Plain => (
            &[
                "where", "proof", "by", "apply", "sorry", "oops", "done", "using",
            ],
            &['='],
        ),
    };
    let trimmed = header.trim_start();
    let start = trimmed.find(keyword).unwrap_or(0);
    let text = &trimmed[start..];
    let cut = signature_cut(text, words, symbols).unwrap_or(text.len());
    ExtractCtx::normalize_sig(text[..cut].trim_end_matches('.').trim())
}

fn signature_cut(text: &str, words: &[&str], symbols: &[char]) -> Option<usize> {
    let mut index = 0;
    let mut in_string = false;
    while index < text.len() {
        let rest = &text[index..];
        let ch = rest.chars().next().expect("non-empty rest");
        if in_string {
            if ch == '\\' {
                index += 1 + rest['\\'.len_utf8()..]
                    .chars()
                    .next()
                    .map_or(0, char::len_utf8);
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            index += ch.len_utf8();
            continue;
        }
        if ch == '"' {
            in_string = true;
            index += 1;
            continue;
        }
        if ch.is_alphabetic() || ch == '_' {
            let tail = &rest[ch.len_utf8()..];
            let end = tail
                .char_indices()
                .find(|&(_, c)| !(c.is_alphanumeric() || matches!(c, '_' | '\'' | '.')))
                .map_or(text.len(), |(offset, _)| index + ch.len_utf8() + offset);
            if words.contains(&&text[index..end]) {
                return Some(index);
            }
            index = end;
            continue;
        }
        if symbols.contains(&ch) {
            return Some(index);
        }
        index += ch.len_utf8();
    }
    None
}

fn pending_name(header: &str, keyword: &str) -> String {
    let trimmed = header.trim_start();
    let rest = trimmed
        .strip_prefix(keyword)
        .unwrap_or(trimmed)
        .trim_start();
    match keyword {
        "instantiation" => {
            let name = ExtractCtx::normalize_sig(rest.trim_end_matches("begin").trim());
            if name.is_empty() {
                keyword.to_string()
            } else {
                name
            }
        }
        "context" => {
            let name = ExtractCtx::normalize_sig(rest.trim_end_matches("begin").trim());
            if name.is_empty() {
                keyword.to_string()
            } else {
                name
            }
        }
        "ML_file" | "ML_export" => quoted_or_identifier(rest),
        _ => first_name(rest).unwrap_or_else(|| keyword.to_string()),
    }
}

fn first_name(text: &str) -> Option<String> {
    let mut rest = text.trim_start();
    loop {
        if let Some(after_quote) = rest.strip_prefix('\'') {
            let end = after_quote
                .char_indices()
                .find(|&(_, ch)| !(ch.is_alphanumeric() || matches!(ch, '_' | '\'')))
                .map_or(after_quote.len(), |(index, _)| index);
            rest = after_quote[end..].trim_start();
            continue;
        }
        if rest.starts_with('(') {
            let Some(close) = matching_paren(rest) else {
                break;
            };
            if rest[..close].contains('\'') {
                rest = rest[close + 1..].trim_start();
                continue;
            }
            break;
        }
        break;
    }
    let start = rest
        .char_indices()
        .find(|&(_, ch)| ch.is_alphabetic() || ch == '_')?
        .0;
    let tail = &rest[start..];
    let end = tail
        .char_indices()
        .find(|&(_, ch)| !(ch.is_alphanumeric() || matches!(ch, '_' | '\'' | '.')))
        .map_or(tail.len(), |(index, _)| index);
    let name = &tail[..end];
    if matches!(
        name,
        "where" | "begin" | "end" | "fixes" | "assumes" | "defines" | "shows" | "imports"
    ) {
        None
    } else {
        Some(name.to_string())
    }
}

fn matching_paren(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (index, ch) in text.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn quoted_or_identifier(text: &str) -> String {
    let trimmed = text.trim_start();
    if let Some(rest) = trimmed.strip_prefix('"')
        && let Some(end) = rest.find('"')
    {
        return rest[..end].to_string();
    }
    first_name(trimmed).unwrap_or_else(|| "command".to_string())
}

fn datatype_fields(code_lines: &[String], start_line: usize, end_line: usize) -> Vec<OutlineNode> {
    let mut fields = Vec::new();
    let mut body_started = false;
    for line_no in start_line..=end_line.min(code_lines.len()) {
        let mut text = code_lines[line_no - 1].trim();
        if !body_started {
            let Some(equals) = text.find('=') else {
                continue;
            };
            text = text[equals + 1..].trim();
            body_started = true;
        }
        for segment in text.split('|') {
            let segment = segment.trim();
            let Some(name) = first_name(segment) else {
                continue;
            };
            if matches!(name.as_str(), "where" | "begin" | "end" | "and") {
                continue;
            }
            fields.push(OutlineNode::new(
                NodeKind::Field,
                name,
                ExtractCtx::normalize_sig(segment),
                true,
                line_no,
                line_no,
            ));
        }
    }
    fields
}

fn record_fields(code_lines: &[String], start_line: usize, end_line: usize) -> Vec<OutlineNode> {
    let mut fields = Vec::new();
    let mut body_started = false;
    for line_no in start_line..=end_line.min(code_lines.len()) {
        let mut text = code_lines[line_no - 1].trim();
        if !body_started {
            let Some(equals) = text.find('=') else {
                continue;
            };
            text = text[equals + 1..].trim();
            body_started = true;
        }
        if text.is_empty() || matches!(text, "where" | "and") {
            continue;
        }
        let Some(separator) = text.find("::") else {
            continue;
        };
        let Some(name) = last_identifier(&text[..separator]) else {
            continue;
        };
        fields.push(OutlineNode::new(
            NodeKind::Field,
            name,
            ExtractCtx::normalize_sig(text),
            true,
            line_no,
            line_no,
        ));
    }
    fields
}

fn last_identifier(text: &str) -> Option<String> {
    text.split(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '_' | '\'' | '.')))
        .rfind(|token| !token.is_empty())
        .map(ToString::to_string)
}

fn trim_trailing_blank_lines(code_lines: &[String], start_line: usize, end_line: usize) -> usize {
    let mut end_line = end_line.min(code_lines.len()).max(start_line);
    while end_line > start_line && code_lines[end_line - 1].trim().is_empty() {
        end_line -= 1;
    }
    end_line
}
