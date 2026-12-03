//! Coq/Rocq structural extractor (bounded lexical scanner).
//!
//! Coq's surface syntax is extensible through notations, tactics, and plugins, so
//! static tree-sitter grammars do not cover real developments reliably. This
//! scanner splits top-level sentences on terminating periods while skipping
//! nested comments and strings, then tracks `Section`/`Module` blocks and proof
//! terminators to produce whole-declaration spans.

use crate::lang::ExtractCtx;
use crate::model::{NodeKind, OutlineNode};

const PROOF_ENDERS: [&str; 5] = ["Qed", "Defined", "Admitted", "Abort", "Save"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Word,
    Dot,
    Symbol,
    String,
}

#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    kind: TokenKind,
    text: &'a str,
    start: usize,
    end: usize,
}

struct Lexer<'a> {
    source: &'a str,
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str) -> Self {
        Self { source, pos: 0 }
    }

    fn skip_trivia(&mut self) {
        loop {
            while self
                .source
                .as_bytes()
                .get(self.pos)
                .is_some_and(u8::is_ascii_whitespace)
            {
                self.pos += 1;
            }
            if self.source[self.pos..].starts_with("(*") {
                self.skip_block_comment();
                continue;
            }
            break;
        }
    }

    fn skip_block_comment(&mut self) {
        let mut depth = 1usize;
        self.pos += 2;
        while self.pos < self.source.len() {
            if self.source[self.pos..].starts_with("(*") {
                depth += 1;
                self.pos += 2;
            } else if self.source[self.pos..].starts_with("*)") {
                depth -= 1;
                self.pos += 2;
                if depth == 0 {
                    return;
                }
            } else {
                self.advance_char();
            }
        }
    }

    fn skip_string(&mut self) {
        self.pos += 1;
        while self.pos < self.source.len() {
            let rest = &self.source[self.pos..];
            if rest.starts_with('\\') {
                self.pos += 1;
                if self.pos < self.source.len() {
                    self.advance_char();
                }
            } else if rest.starts_with("\"\"") {
                self.pos += 2;
            } else if rest.starts_with('"') {
                self.pos += 1;
                return;
            } else {
                self.advance_char();
            }
        }
    }

    fn advance_char(&mut self) {
        if let Some(ch) = self.source[self.pos..].chars().next() {
            self.pos += ch.len_utf8();
        }
    }

    fn next_token(&mut self) -> Option<Token<'a>> {
        self.skip_trivia();
        if self.pos >= self.source.len() {
            return None;
        }
        let start = self.pos;
        let byte = self.source.as_bytes()[self.pos];
        if byte == b'"' {
            self.skip_string();
            return Some(Token {
                kind: TokenKind::String,
                text: &self.source[start..self.pos],
                start,
                end: self.pos,
            });
        }
        if is_word_byte(byte) {
            self.pos += 1;
            while self
                .source
                .as_bytes()
                .get(self.pos)
                .is_some_and(|&b| is_word_byte(b))
            {
                self.pos += 1;
            }
            return Some(Token {
                kind: TokenKind::Word,
                text: &self.source[start..self.pos],
                start,
                end: self.pos,
            });
        }
        if byte == b'.' {
            self.pos += 1;
            return Some(Token {
                kind: TokenKind::Dot,
                text: ".",
                start,
                end: self.pos,
            });
        }
        for operator in [":=", "=>", "->", "<-", "<:", ".."] {
            if self.source[self.pos..].starts_with(operator) {
                self.pos += operator.len();
                return Some(Token {
                    kind: TokenKind::Symbol,
                    text: operator,
                    start,
                    end: self.pos,
                });
            }
        }
        self.advance_char();
        Some(Token {
            kind: TokenKind::Symbol,
            text: &self.source[start..self.pos],
            start,
            end: self.pos,
        })
    }
}

/// A complete top-level sentence including its terminating period when present.
struct Command<'a> {
    text: &'a str,
    tokens: Vec<Token<'a>>,
    start: usize,
    end: usize,
}

struct LineMap {
    starts: Vec<usize>,
}

impl LineMap {
    fn new(source: &str) -> Self {
        let mut starts = vec![0];
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                starts.push(index + 1);
            }
        }
        Self { starts }
    }

    fn line(&self, offset: usize) -> usize {
        self.starts.partition_point(|&start| start <= offset)
    }
}

struct Scope {
    name: String,
    signature: String,
    start_line: usize,
    children: Vec<OutlineNode>,
}

struct Head<'a> {
    keyword: &'a str,
    keyword_start: usize,
    after_keyword: usize,
    local: bool,
    private: bool,
    program: bool,
}

pub fn extract(ctx: &ExtractCtx<'_>) -> Vec<OutlineNode> {
    let commands = split_commands(ctx.source);
    let lines_len = ctx.lines.len();
    let line_map = LineMap::new(ctx.source);
    let mut root_nodes = Vec::new();
    let mut scopes: Vec<Scope> = Vec::new();
    let mut index = 0;
    while index < commands.len() {
        let command = &commands[index];
        let Some(head) = parse_head(command.text) else {
            index += 1;
            continue;
        };
        match head.keyword {
            "Section" => {
                let name = declaration_name(&head, command);
                scopes.push(Scope {
                    name,
                    signature: declaration_signature(ctx, &head, command),
                    start_line: command_start_line(&line_map, lines_len, command),
                    children: Vec::new(),
                });
                index += 1;
            }
            "Module" | "Module Type" => {
                let leaf = head.keyword.starts_with("Module") && is_module_alias(command);
                if leaf {
                    let name = declaration_name(&head, command);
                    let node = OutlineNode::new(
                        NodeKind::Module,
                        name,
                        declaration_signature(ctx, &head, command),
                        true,
                        command_start_line(&line_map, lines_len, command),
                        command_end_line(&line_map, lines_len, command),
                    );
                    push_node(&mut scopes, &mut root_nodes, node);
                } else {
                    let name = declaration_name(&head, command);
                    scopes.push(Scope {
                        name,
                        signature: declaration_signature(ctx, &head, command),
                        start_line: command_start_line(&line_map, lines_len, command),
                        children: Vec::new(),
                    });
                }
                index += 1;
            }
            "Declare Module" => {
                let name = declaration_name(&head, command);
                let node = OutlineNode::new(
                    NodeKind::Module,
                    name,
                    declaration_signature(ctx, &head, command),
                    true,
                    command_start_line(&line_map, lines_len, command),
                    command_end_line(&line_map, lines_len, command),
                );
                push_node(&mut scopes, &mut root_nodes, node);
                index += 1;
            }
            "End" => {
                let end_line = command_end_line(&line_map, lines_len, command);
                close_scope(&mut scopes, &mut root_nodes, end_line);
                index += 1;
            }
            _ => {
                let Some(kind) = declaration_kind(head.keyword) else {
                    index += 1;
                    continue;
                };
                let last_index = declaration_end(&commands, index);
                let start_line = command_start_line(&line_map, lines_len, command);
                let end_line = command_end_line(&line_map, lines_len, &commands[last_index]);
                let children = match kind {
                    NodeKind::Struct | NodeKind::Trait if ctx.include_fields => {
                        record_fields(ctx, command, &line_map, lines_len)
                    }
                    NodeKind::Enum if ctx.include_fields => {
                        constructor_fields(ctx, command, &line_map, lines_len)
                    }
                    _ => Vec::new(),
                };
                let node = OutlineNode::new(
                    kind,
                    declaration_name(&head, command),
                    declaration_signature(ctx, &head, command),
                    !head.local && !head.private,
                    start_line,
                    end_line,
                )
                .with_children(children);
                push_node(&mut scopes, &mut root_nodes, node);
                index = last_index + 1;
            }
        }
    }
    while let Some(scope) = scopes.pop() {
        let end_line = trim_trailing_blank_lines(ctx.lines, scope.start_line, lines_len);
        let node = OutlineNode::new(
            NodeKind::Module,
            scope.name,
            scope.signature,
            true,
            scope.start_line,
            end_line,
        )
        .with_children(scope.children);
        push_node(&mut scopes, &mut root_nodes, node);
    }
    root_nodes
}

fn split_commands(source: &str) -> Vec<Command<'_>> {
    let mut lexer = Lexer::new(source);
    let mut commands = Vec::new();
    let mut tokens = Vec::new();
    let mut command_start: Option<usize> = None;
    let mut depth = 0i32;
    while let Some(token) = lexer.next_token() {
        command_start.get_or_insert(token.start);
        if token.kind == TokenKind::Symbol && matches!(token.text, "(" | "[") {
            depth += 1;
        } else if token.kind == TokenKind::Symbol && matches!(token.text, ")" | "]") {
            depth = (depth - 1).max(0);
        } else if token.kind == TokenKind::Dot && depth == 0 && is_terminator(source, token.start) {
            let start = command_start.take().unwrap_or(token.start);
            commands.push(Command {
                text: &source[start..token.end],
                tokens: std::mem::take(&mut tokens),
                start,
                end: token.end,
            });
            continue;
        }
        tokens.push(token);
    }
    if let Some(start) = command_start {
        commands.push(Command {
            text: &source[start..],
            tokens,
            start,
            end: source.len(),
        });
    }
    commands
}

fn is_terminator(source: &str, dot: usize) -> bool {
    if source[..dot].ends_with('.') {
        return false;
    }
    let after = dot + 1;
    let Some(next) = source[after..].chars().next() else {
        return true;
    };
    if next.is_alphanumeric() || matches!(next, '_' | '\'') {
        return false;
    }
    next.is_whitespace() || source[after..].starts_with("(*")
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'\'') || byte >= 0x80
}

fn parse_head(text: &str) -> Option<Head<'_>> {
    let mut cursor = 0;
    let mut local = false;
    let mut private = false;
    let mut program = false;
    loop {
        cursor = skip_whitespace(text, cursor);
        if text[cursor..].starts_with("#[") {
            let end = skip_attribute(text, cursor)?;
            if text[cursor..end].contains("local") {
                local = true;
            }
            cursor = end;
            continue;
        }
        let byte = *text.as_bytes().get(cursor)?;
        if is_word_byte(byte) {
            let (word, end) = read_word(text, cursor);
            match word {
                "Local" => {
                    local = true;
                    cursor = end;
                    continue;
                }
                "Private" => {
                    private = true;
                    cursor = end;
                    continue;
                }
                "Global" => {
                    cursor = end;
                    continue;
                }
                "Program" => {
                    program = true;
                    cursor = end;
                    continue;
                }
                "Time" | "Polymorphic" | "Monomorphic" | "Cumulative" | "NonCumulative" => {
                    cursor = end;
                    continue;
                }
                _ => {
                    let (keyword, after_keyword) = multiword_keyword(text, word, end);
                    return Some(Head {
                        keyword,
                        keyword_start: cursor,
                        after_keyword,
                        local,
                        private,
                        program,
                    });
                }
            }
        }
        cursor += text[cursor..].chars().next()?.len_utf8();
    }
}

fn multiword_keyword<'a>(text: &'a str, first: &'a str, end: usize) -> (&'a str, usize) {
    let (second, second_end) = next_word(text, end).unwrap_or(("", end));
    match (first, second) {
        ("Module", "Type") => ("Module Type", second_end),
        ("Declare", "Module") => ("Declare Module", second_end),
        ("Reserved", "Notation") => ("Reserved Notation", second_end),
        ("Tactic", "Notation") => ("Tactic Notation", second_end),
        ("Combined", "Scheme") => ("Combined Scheme", second_end),
        ("Functional", "Scheme") => ("Functional Scheme", second_end),
        ("Next", "Obligation") => ("Next Obligation", second_end),
        _ => (first, end),
    }
}

fn declaration_kind(keyword: &str) -> Option<NodeKind> {
    match keyword {
        "Theorem" | "Lemma" | "Corollary" | "Proposition" | "Fact" | "Remark" | "Axiom"
        | "Conjecture" => Some(NodeKind::Theorem),
        "Hypothesis" | "Variable" | "Variables" | "Parameter" | "Parameters" | "Context" => {
            Some(NodeKind::Const)
        }
        "Definition" | "Example" | "Let" | "Fixpoint" | "CoFixpoint" | "Function" | "Equations"
        | "Abbreviation" => Some(NodeKind::Fn),
        "Inductive" | "CoInductive" | "Variant" => Some(NodeKind::Enum),
        "Record" | "Structure" => Some(NodeKind::Struct),
        "Class" => Some(NodeKind::Trait),
        "Instance" => Some(NodeKind::Impl),
        "Notation"
        | "Reserved Notation"
        | "Tactic Notation"
        | "Ltac"
        | "Ltac2"
        | "Syntax"
        | "Declare Custom Entry"
        | "Scheme"
        | "Combined Scheme"
        | "Functional Scheme" => Some(NodeKind::Macro),
        _ => None,
    }
}

fn declaration_name(head: &Head<'_>, command: &Command<'_>) -> String {
    let rest = &command.text[head.after_keyword..];
    match head.keyword {
        "Notation" | "Reserved Notation" | "Tactic Notation" => quoted_or_identifier(rest),
        "Instance" => {
            let trimmed = rest.trim_start();
            if trimmed.starts_with([':', '[', '(', '{']) {
                let signature = declaration_signature_for(command, head);
                signature
                    .strip_prefix("Instance")
                    .unwrap_or(&signature)
                    .trim()
                    .to_string()
            } else {
                first_ident(rest).unwrap_or("instance").to_string()
            }
        }
        "Module" | "Module Type" | "Declare Module" => {
            let trimmed = rest.trim_start();
            let trimmed = trimmed
                .strip_prefix("Import")
                .or_else(|| trimmed.strip_prefix("Export"))
                .unwrap_or(trimmed);
            first_ident(trimmed)
                .map(ToString::to_string)
                .unwrap_or_else(|| head.keyword.to_string())
        }
        _ => first_ident(rest)
            .map(ToString::to_string)
            .unwrap_or_else(|| head.keyword.to_string()),
    }
}

fn declaration_signature(ctx: &ExtractCtx<'_>, head: &Head<'_>, command: &Command<'_>) -> String {
    let start = command.start + head.keyword_start;
    let end = command
        .tokens
        .iter()
        .find(|token| token.text == ":=" && token.start >= start)
        .map_or(command.end, |token| token.start);
    let raw = ctx.source.get(start..end).unwrap_or("").trim();
    ExtractCtx::normalize_sig(raw.trim_end_matches('.').trim())
}

fn declaration_signature_for(command: &Command<'_>, head: &Head<'_>) -> String {
    let start = head.keyword_start.min(command.text.len());
    let end = command
        .tokens
        .iter()
        .find(|token| token.text == ":=" && token.start >= command.start + start)
        .map_or(command.end, |token| token.start);
    let raw = command
        .text
        .get(start..end.saturating_sub(command.start))
        .unwrap_or("");
    ExtractCtx::normalize_sig(raw.trim().trim_end_matches('.').trim())
}

fn declaration_end(commands: &[Command<'_>], index: usize) -> usize {
    let mut last = index;
    let program = parse_head(commands[index].text).is_some_and(|head| head.program);
    let mut next = index + 1;
    if next < commands.len() {
        if parse_head(commands[next].text).is_some_and(|head| head.keyword == "Proof") {
            return scan_proof_end(commands, next);
        }
        if is_proof_ender(&commands[next]) {
            return next;
        }
    }
    if program {
        while next < commands.len() {
            let Some(head) = parse_head(commands[next].text) else {
                break;
            };
            if !is_obligation(head.keyword) {
                break;
            }
            last = scan_proof_end(commands, next);
            next = last + 1;
        }
    }
    last
}

fn scan_proof_end(commands: &[Command<'_>], start: usize) -> usize {
    let mut last = start;
    for (offset, command) in commands.iter().enumerate().skip(start + 1) {
        let Some(head) = parse_head(command.text) else {
            last = offset;
            continue;
        };
        if is_proof_ender_keyword(head.keyword) {
            return offset;
        }
        if starts_clear_declaration(head.keyword) {
            return last;
        }
        last = offset;
    }
    last
}

fn is_proof_ender(command: &Command<'_>) -> bool {
    parse_head(command.text).is_some_and(|head| is_proof_ender_keyword(head.keyword))
}

fn is_proof_ender_keyword(keyword: &str) -> bool {
    PROOF_ENDERS.contains(&keyword)
}

fn is_obligation(keyword: &str) -> bool {
    matches!(keyword, "Next Obligation" | "Obligation")
}

fn starts_clear_declaration(keyword: &str) -> bool {
    declaration_kind(keyword).is_some()
        || matches!(
            keyword,
            "Section" | "Module" | "Module Type" | "Declare Module" | "End"
        )
}

fn record_fields(
    ctx: &ExtractCtx<'_>,
    command: &Command<'_>,
    line_map: &LineMap,
    lines_len: usize,
) -> Vec<OutlineNode> {
    let tokens = &command.tokens;
    let Some(equals) = tokens.iter().position(|token| token.text == ":=") else {
        return Vec::new();
    };
    let Some(open_offset) = tokens[equals + 1..]
        .iter()
        .position(|token| token.text == "{")
    else {
        return Vec::new();
    };
    let open = equals + 1 + open_offset;
    let Some(close) = matching_close(tokens, open) else {
        return Vec::new();
    };
    let mut fields = Vec::new();
    let mut segment_start = open + 1;
    let mut depth = 0i32;
    for index in open + 1..close {
        match tokens[index].text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            ";" if depth == 0 => {
                add_field_segment(
                    &mut fields,
                    ctx,
                    tokens,
                    segment_start,
                    index,
                    line_map,
                    lines_len,
                );
                segment_start = index + 1;
            }
            _ => {}
        }
    }
    add_field_segment(
        &mut fields,
        ctx,
        tokens,
        segment_start,
        close,
        line_map,
        lines_len,
    );
    fields
}

fn add_field_segment(
    fields: &mut Vec<OutlineNode>,
    ctx: &ExtractCtx<'_>,
    tokens: &[Token<'_>],
    start: usize,
    end: usize,
    line_map: &LineMap,
    lines_len: usize,
) {
    if start >= end {
        return;
    }
    let Some(first) = tokens[start..end]
        .iter()
        .find(|token| token.kind == TokenKind::Word)
    else {
        return;
    };
    let last = &tokens[end - 1];
    let raw = &ctx.source[first.start..last.end];
    let cut = raw.find(":=").unwrap_or(raw.len());
    let signature = ExtractCtx::normalize_sig(raw[..cut].trim());
    fields.push(OutlineNode::new(
        NodeKind::Field,
        first.text,
        signature,
        true,
        line_map.line(first.start).min(lines_len).max(1),
        line_map
            .line(last.end.saturating_sub(1))
            .min(lines_len)
            .max(1),
    ));
}

fn constructor_fields(
    ctx: &ExtractCtx<'_>,
    command: &Command<'_>,
    line_map: &LineMap,
    lines_len: usize,
) -> Vec<OutlineNode> {
    let tokens = &command.tokens;
    let Some(equals) = tokens.iter().position(|token| token.text == ":=") else {
        return Vec::new();
    };
    let mut segments = Vec::new();
    let mut start = equals + 1;
    let mut depth = 0i32;
    let mut index = equals + 1;
    while index < tokens.len() {
        if depth == 0 && tokens[index].kind == TokenKind::Word && tokens[index].text == "with" {
            segments.push((start, index));
            break;
        }
        match tokens[index].text {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            "|" if depth == 0 => {
                segments.push((start, index));
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    if start <= tokens.len() {
        segments.push((start, tokens.len()));
    }
    let mut fields = Vec::new();
    for (start, end) in segments {
        if start >= end {
            continue;
        }
        let Some(first) = tokens[start..end]
            .iter()
            .find(|token| token.kind == TokenKind::Word)
        else {
            continue;
        };
        if matches!(first.text, "where" | "with" | "forall") {
            continue;
        }
        let last = &tokens[end - 1];
        let raw = &ctx.source[first.start..last.end];
        let cut = raw.find(":=").unwrap_or(raw.len());
        let signature = ExtractCtx::normalize_sig(raw[..cut].trim());
        fields.push(OutlineNode::new(
            NodeKind::Field,
            first.text,
            signature,
            true,
            line_map.line(first.start).min(lines_len).max(1),
            line_map
                .line(last.end.saturating_sub(1))
                .min(lines_len)
                .max(1),
        ));
    }
    fields
}

fn matching_close(tokens: &[Token<'_>], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.text {
            "{" | "(" | "[" => depth += 1,
            "}" | ")" | "]" => {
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

fn is_module_alias(command: &Command<'_>) -> bool {
    command.tokens.iter().any(|token| token.text == ":=")
}

fn push_node(scopes: &mut [Scope], root_nodes: &mut Vec<OutlineNode>, node: OutlineNode) {
    if let Some(scope) = scopes.last_mut() {
        scope.children.push(node);
    } else {
        root_nodes.push(node);
    }
}

fn close_scope(scopes: &mut Vec<Scope>, root_nodes: &mut Vec<OutlineNode>, end_line: usize) {
    let Some(scope) = scopes.pop() else {
        return;
    };
    let node = OutlineNode::new(
        NodeKind::Module,
        scope.name,
        scope.signature,
        true,
        scope.start_line,
        end_line.max(scope.start_line),
    )
    .with_children(scope.children);
    push_node(scopes, root_nodes, node);
}

fn command_start_line(line_map: &LineMap, lines_len: usize, command: &Command<'_>) -> usize {
    line_map.line(command.start).min(lines_len).max(1)
}

fn command_end_line(line_map: &LineMap, lines_len: usize, command: &Command<'_>) -> usize {
    line_map
        .line(command.end.saturating_sub(1))
        .min(lines_len)
        .max(1)
}

fn trim_trailing_blank_lines(lines: &[&str], start_line: usize, mut end_line: usize) -> usize {
    end_line = end_line.min(lines.len()).max(start_line);
    while end_line > start_line && lines[end_line - 1].trim().is_empty() {
        end_line -= 1;
    }
    end_line
}

fn skip_whitespace(text: &str, mut cursor: usize) -> usize {
    while text
        .as_bytes()
        .get(cursor)
        .is_some_and(u8::is_ascii_whitespace)
    {
        cursor += 1;
    }
    cursor
}

fn read_word(text: &str, start: usize) -> (&str, usize) {
    let mut end = start;
    while text
        .as_bytes()
        .get(end)
        .is_some_and(|&byte| is_word_byte(byte))
    {
        end += 1;
    }
    (&text[start..end], end)
}

fn next_word(text: &str, start: usize) -> Option<(&str, usize)> {
    let start = skip_whitespace(text, start);
    if !text
        .as_bytes()
        .get(start)
        .is_some_and(|&byte| is_word_byte(byte))
    {
        return None;
    }
    Some(read_word(text, start))
}

fn skip_attribute(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut cursor = start;
    while cursor < text.len() {
        let ch = text[cursor..].chars().next()?;
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(cursor + ch.len_utf8());
                }
            }
            _ => {}
        }
        cursor += ch.len_utf8();
    }
    None
}

fn first_ident(text: &str) -> Option<&str> {
    let trimmed = text.trim_start();
    let start = trimmed
        .char_indices()
        .find(|&(_, ch)| ch.is_alphabetic() || ch == '_')?
        .0;
    let rest = &trimmed[start..];
    let end = rest
        .char_indices()
        .find(|&(_, ch)| !(ch.is_alphanumeric() || matches!(ch, '_' | '\'')))
        .map_or(rest.len(), |(index, _)| index);
    (end > 0).then(|| &rest[..end])
}

fn quoted_or_identifier(text: &str) -> String {
    let trimmed = text.trim_start();
    if let Some(rest) = trimmed.strip_prefix('"')
        && let Some(end) = rest.find('"')
    {
        return rest[..end].to_string();
    }
    first_ident(trimmed).unwrap_or("notation").to_string()
}
