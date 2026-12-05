//! Structural AST pattern search and metavariable rewriting backed by `ast-grep-core`
//! and `ptc-kit`'s statically linked tree-sitter grammars.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use ast_grep_core::language::Language as SgLanguage;
use ast_grep_core::matcher::{PatternBuilder, PatternNode};
use ast_grep_core::meta_var::MetaVariable;
use ast_grep_core::tree_sitter::{LanguageExt, StrDoc, TSLanguage};
use ast_grep_core::{MatchStrictness, NodeMatch, Pattern};
use globset::GlobSet;
use ignore::{ParallelVisitor, ParallelVisitorBuilder, WalkState};
use serde::{Deserialize, Serialize};

use crate::cancel;
use crate::hash::{line_hash, split_lines};
use crate::lang::Language;
use crate::model::{OutlineItem, OutlineOptions};
use crate::outline_source;
use crate::runtime::{self, GrammarId};
use crate::search::{
    compile_relative_glob, is_vcs_dir, make_walk_builder, map_io_error, to_display_path,
    DEFAULT_MAX_FILE_BYTES,
};

const DEFAULT_MAX_AST_MATCHES: usize = 200;

fn default_path() -> String {
    ".".to_string()
}

fn default_max_matches() -> usize {
    DEFAULT_MAX_AST_MATCHES
}

fn default_max_file_bytes() -> u64 {
    DEFAULT_MAX_FILE_BYTES
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AstGrepRequest {
    pub pattern: String,
    #[serde(default = "default_path")]
    pub path: String,
    #[serde(default)]
    pub lang: Option<String>,
    #[serde(default)]
    pub include: Option<String>,
    #[serde(default)]
    pub selector: Option<String>,
    #[serde(default)]
    pub strictness: Option<String>,
    #[serde(default)]
    pub ignored: bool,
    #[serde(default)]
    pub follow_links: bool,
    #[serde(default = "default_max_matches")]
    pub max_matches: usize,
    #[serde(default = "default_max_file_bytes")]
    pub max_file_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AstGrepMatch {
    pub path: String,
    pub language: String,
    pub start_line: usize,
    pub end_line: usize,
    pub start_ref: String,
    pub end_ref: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub captures: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enclosing: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AstGrepResponse {
    pub ok: bool,
    pub matches: Vec<AstGrepMatch>,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Adapter exposing any tree-sitter-backed `ptc-kit` `Language` to `ast-grep-core`
/// without bundling duplicate grammars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AstLang {
    pub language: Language,
    grammar: GrammarId,
}

impl AstLang {
    pub fn new(language: Language) -> Option<Self> {
        let grammar = language.grammar_id()?;
        Some(Self { language, grammar })
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        Self::new(Language::from_path(path)?)
    }

    /// Character substituted for `$` when parsing patterns in grammars where `$` is not a valid
    /// identifier character. Verified by tests across our statically linked grammars.
    const fn expando(self) -> char {
        match self.language {
            // Grammars where `$` is already accepted in identifiers / variable syntax.
            Language::JavaScript
            | Language::Dart
            | Language::TypeScript
            | Language::Tsx
            | Language::Java
            | Language::Scala
            | Language::Bash
            | Language::Php => '$',
            // R identifiers may start with `.` (not `_` or non-ASCII `µ`).
            Language::R => '.',
            // Grammars with ASCII-only identifier lexers where non-ASCII `µ` causes parse errors.
            Language::C
            | Language::Cpp
            | Language::Lua
            | Language::Haskell
            | Language::Ocaml
            | Language::OcamlInterface
            | Language::Zig
            | Language::Glsl
            | Language::Wgsl
            | Language::Sql
            | Language::Proto
            | Language::Graphql
            | Language::Hcl
            | Language::Nix
            | Language::Css
            | Language::Scss => '_',
            // Grammars accepting Unicode identifiers (`µ` never collides with `_UPPER`).
            _ => 'µ',
        }
    }
}

impl SgLanguage for AstLang {
    fn pre_process_pattern<'q>(&self, query: &'q str) -> Cow<'q, str> {
        replace_meta_var_dollars(query, self.expando_char())
    }

    #[inline]
    fn expando_char(&self) -> char {
        self.expando()
    }

    fn kind_to_id(&self, kind: &str) -> u16 {
        self.get_ts_language().id_for_node_kind(kind, true)
    }

    fn field_to_id(&self, field: &str) -> Option<u16> {
        self.get_ts_language()
            .field_id_for_name(field)
            .map(|id| id.get())
    }

    fn build_pattern(&self, builder: &PatternBuilder) -> Result<Pattern, ast_grep_core::PatternError> {
        builder.build(|src| StrDoc::try_new(src, *self))
    }
}

impl LanguageExt for AstLang {
    fn get_ts_language(&self) -> TSLanguage {
        runtime::get_language(self.grammar)
            .unwrap_or_else(|err| panic!("ptc-kit grammar {:?}: {err}", self.grammar))
    }
}

/// Replace leading `$` tokens that introduce ast-grep metavariables (`$A`, `$_`, `$$A`, `$$$`,
/// `$$$A`) with `expando` so grammars that disallow `$` in identifiers parse cleanly.
fn replace_meta_var_dollars<'q>(query: &'q str, expando: char) -> Cow<'q, str> {
    if expando == '$' || !query.contains('$') {
        return Cow::Borrowed(query);
    }
    let bytes = query.as_bytes();
    let mut out = String::with_capacity(query.len() + 8);
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let mut count = 0;
            while i + count < bytes.len() && bytes[i + count] == b'$' {
                count += 1;
            }
            let next = bytes.get(i + count).copied();
            let valid_var_start = next.is_some_and(|b| b.is_ascii_uppercase() || b == b'_');
            let bare_ellipsis = count == 3
                && next.is_none_or(|b| !(b.is_ascii_alphanumeric() || b == b'_'));
            if (count <= 3 && valid_var_start) || bare_ellipsis {
                for _ in 0..count {
                    out.push(expando);
                }
                i += count;
                continue;
            }
            out.push_str(&query[i..i + count]);
            i += count;
            continue;
        }
        let ch = query[i..].chars().next().expect("valid utf8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    Cow::Owned(out)
}

pub fn parse_strictness(raw: Option<&str>) -> Result<MatchStrictness, String> {
    let Some(raw) = raw else {
        return Ok(MatchStrictness::Smart);
    };
    MatchStrictness::from_str(raw.trim()).map_err(|_| {
        format!("invalid strictness \"{raw}\" (expected one of: cst, smart, ast, relaxed, signature, template)")
    })
}

struct CompiledPattern {
    pattern: Pattern,
    prefilter: Option<String>,
}

fn compile_pattern(
    lang: AstLang,
    pattern_src: &str,
    selector: Option<&str>,
    strictness: MatchStrictness,
) -> Result<CompiledPattern, String> {
    let trimmed = pattern_src.trim();
    if trimmed.is_empty() {
        return Err("AST pattern must be non-empty".to_string());
    }
    let built = match selector.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sel) => Pattern::contextual(pattern_src, sel, lang)
            .map_err(|e| format!("invalid AST pattern for {}: {e}", lang.language.code()))?,
        None => Pattern::try_new(pattern_src, lang)
            .map_err(|e| format!("invalid AST pattern for {}: {e}", lang.language.code()))?,
    };
    if built.has_error() {
        return Err(format!(
            "AST pattern failed to parse cleanly as {}: {:?} (pass `selector` if matching a non-statement fragment)",
            lang.language.code(),
            pattern_src
        ));
    }
    let prefilter = if matches!(strictness, MatchStrictness::Signature) {
        None
    } else {
        longest_named_terminal(&built.node)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Ok(CompiledPattern {
        pattern: built.with_strictness(strictness),
        prefilter,
    })
}

/// Extract the longest named terminal literal from `node` for sound prefiltering
/// across all strictness modes except `Signature`.
fn longest_named_terminal(node: &PatternNode) -> Option<&str> {
    match node {
        PatternNode::Terminal { text, is_named, .. } => is_named.then_some(text.as_str()),
        PatternNode::MetaVar { .. } => None,
        PatternNode::Internal { children, .. } => children
            .iter()
            .filter_map(longest_named_terminal)
            .max_by_key(|s| s.len()),
    }
}

fn extract_captures(nm: &NodeMatch<'_, StrDoc<AstLang>>) -> BTreeMap<String, String> {
    let env = nm.get_env();
    let mut captures = BTreeMap::new();
    for var in env.get_matched_variables() {
        match &var {
            MetaVariable::Capture(name, _) => {
                if let Some(node) = env.get_match(name) {
                    captures.insert(name.clone(), node.text().into_owned());
                }
            }
            MetaVariable::MultiCapture(name) => {
                let text = env
                    .get_var_bytes(&var)
                    .and_then(|bytes| std::str::from_utf8(bytes).ok())
                    .unwrap_or("")
                    .to_string();
                captures.insert(name.clone(), text);
            }
            _ => {}
        }
    }
    captures
}

fn match_line_span(nm: &NodeMatch<'_, StrDoc<AstLang>>, total_lines: usize) -> (usize, usize) {
    let start_row = nm.start_pos().line();
    let end_pos = nm.end_pos();
    let mut end_row = end_pos.line();
    if end_pos.column(nm.get_node()) == 0 && end_row > start_row {
        end_row -= 1;
    }
    let start_line = (start_row + 1).min(total_lines.max(1));
    let end_line = (end_row + 1).clamp(start_line, total_lines.max(1));
    (start_line, end_line)
}

/// Collect non-overlapping byte-range AST rewrites `(start_byte, end_byte, replacement)`
/// for a single file, optionally restricted to `scope_bytes` (`start..end`).
pub fn collect_file_rewrites(
    path: &str,
    source: &str,
    pattern_src: &str,
    rewrite: &str,
    selector: Option<&str>,
    strictness: Option<&str>,
    scope_bytes: Option<(usize, usize)>,
) -> Result<Vec<(usize, usize, String)>, String> {
    let Some(language) = Language::from_path(Path::new(path)) else {
        return Err(format!("AST rewrite is unsupported for file type: {path}"));
    };
    let Some(ast_lang) = AstLang::new(language) else {
        return Err(format!(
            "AST rewrite is unsupported for {} ({path}): no tree-sitter grammar",
            language.code()
        ));
    };
    let strict = parse_strictness(strictness)?;
    let compiled = compile_pattern(ast_lang, pattern_src, selector, strict)?;
    if let Some(needle) = &compiled.prefilter
        && !source.contains(needle.as_str())
    {
        return Ok(Vec::new());
    }
    let root = ast_lang.ast_grep(source);
    let mut rewrites: Vec<(usize, usize, String)> = Vec::new();
    let mut prev_end = 0usize;
    for nm in root.root().find_all(&compiled.pattern) {
        let edit = nm.make_edit(&compiled.pattern, &rewrite);
        let start = edit.position;
        let end = start + edit.deleted_length;
        if let Some((scope_start, scope_end)) = scope_bytes
            && (start < scope_start || end > scope_end)
        {
            continue;
        }
        // Skip nested matches whose span overlaps an already-selected outer rewrite.
        if !rewrites.is_empty() && start < prev_end {
            continue;
        }
        let inserted = String::from_utf8(edit.inserted_text)
            .map_err(|e| format!("AST rewrite produced invalid UTF-8: {e}"))?;
        rewrites.push((start, end, inserted));
        prev_end = end;
    }
    Ok(rewrites)
}

struct AstGrepPlan<'a> {
    root: &'a Path,
    display_base: Option<&'a Path>,
    include: Option<&'a GlobSet>,
    explicit_lang: Option<(AstLang, CompiledPattern)>,
    pattern_src: &'a str,
    selector: Option<&'a str>,
    strictness: MatchStrictness,
    pattern_cache: Mutex<HashMap<AstLang, Option<CompiledPattern>>>,
    max_matches: usize,
    max_file_bytes: u64,
    cancelled: Option<&'a AtomicBool>,
    total_matches: AtomicUsize,
    truncated: AtomicBool,
}

impl AstGrepPlan<'_> {
    fn is_cancelled(&self) -> bool {
        self.cancelled
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    fn limit_reached(&self) -> bool {
        self.max_matches > 0 && self.total_matches.load(Ordering::Relaxed) >= self.max_matches
    }

    fn search_file(
        &self,
        file_path: &Path,
        display_path: &str,
        out: &mut Vec<AstGrepMatch>,
    ) -> Result<(), String> {
        if self.is_cancelled() || self.limit_reached() {
            return Ok(());
        }
        let Some(ast_lang) = AstLang::from_path(file_path) else {
            return Ok(());
        };
        if let Some((explicit, compiled)) = &self.explicit_lang {
            if *explicit != ast_lang {
                return Ok(());
            }
            return self.search_file_with_pattern(file_path, display_path, ast_lang, compiled, out);
        }
        // Cache compiled pattern per discovered language; skip languages where the pattern
        // does not parse cleanly (e.g. Rust syntax encountered in a JSON file).
        let compiled_opt = {
            let mut cache = self.pattern_cache.lock().expect("pattern cache lock");
            if let Some(entry) = cache.get(&ast_lang) {
                entry.as_ref().map(|c| (c.pattern.clone(), c.prefilter.clone()))
            } else {
                let built = compile_pattern(ast_lang, self.pattern_src, self.selector, self.strictness.clone()).ok();
                let cloned = built.as_ref().map(|c| (c.pattern.clone(), c.prefilter.clone()));
                cache.insert(ast_lang, built);
                cloned
            }
        };
        let Some((pattern, prefilter)) = compiled_opt else {
            return Ok(());
        };
        let compiled = CompiledPattern { pattern, prefilter };
        self.search_file_with_pattern(file_path, display_path, ast_lang, &compiled, out)
    }

    fn search_file_with_pattern(
        &self,
        file_path: &Path,
        display_path: &str,
        ast_lang: AstLang,
        compiled: &CompiledPattern,
        out: &mut Vec<AstGrepMatch>,
    ) -> Result<(), String> {
        let Ok(meta) = std::fs::metadata(file_path) else {
            return Ok(());
        };
        if !meta.is_file() || meta.len() > self.max_file_bytes {
            return Ok(());
        }
        let Ok(bytes) = std::fs::read(file_path) else {
            return Ok(());
        };
        if bytes.contains(&0) {
            return Ok(());
        }
        let Ok(source) = String::from_utf8(bytes) else {
            return Ok(());
        };
        if let Some(needle) = &compiled.prefilter
            && !source.contains(needle.as_str())
        {
            return Ok(());
        }
        if self.is_cancelled() {
            return Ok(());
        }
        let root = ast_lang.ast_grep(&source);
        let raw_matches: Vec<_> = root.root().find_all(&compiled.pattern).collect();
        if raw_matches.is_empty() {
            return Ok(());
        }
        let lines = split_lines(&source);
        let outline = outline_source(
            display_path,
            ast_lang.language,
            &source,
            &OutlineOptions::default(),
        )
        .ok();
        let lang_code = ast_lang.language.code();
        for nm in raw_matches {
            if self.is_cancelled() {
                break;
            }
            if self.max_matches > 0 {
                let prev = self.total_matches.fetch_add(1, Ordering::Relaxed);
                if prev >= self.max_matches {
                    self.truncated.store(true, Ordering::Relaxed);
                    break;
                }
            }
            let (start_line, end_line) = match_line_span(&nm, lines.len());
            let start_ref = format!("{start_line}#{}", line_hash(lines[start_line - 1]));
            let end_ref = format!("{end_line}#{}", line_hash(lines[end_line - 1]));
            let enclosing = outline
                .as_ref()
                .and_then(|o| find_enclosing_item(&o.items, start_line))
                .map(|item| item.qualified_name.clone());
            out.push(AstGrepMatch {
                path: display_path.to_string(),
                language: lang_code.to_string(),
                start_line,
                end_line,
                start_ref,
                end_ref,
                text: nm.text().into_owned(),
                captures: extract_captures(&nm),
                enclosing,
            });
        }
        Ok(())
    }
}

struct AstGrepCollector<'a> {
    plan: &'a AstGrepPlan<'a>,
    out: &'a Mutex<Vec<AstGrepMatch>>,
}

struct AstGrepVisitor<'a> {
    plan: &'a AstGrepPlan<'a>,
    out: &'a Mutex<Vec<AstGrepMatch>>,
    local: Vec<AstGrepMatch>,
}

impl<'s> ParallelVisitorBuilder<'s> for AstGrepCollector<'s> {
    fn build(&mut self) -> Box<dyn ParallelVisitor + 's> {
        Box::new(AstGrepVisitor {
            plan: self.plan,
            out: self.out,
            local: Vec::new(),
        })
    }
}

impl ParallelVisitor for AstGrepVisitor<'_> {
    fn visit(&mut self, entry: Result<ignore::DirEntry, ignore::Error>) -> WalkState {
        if self.plan.is_cancelled() || self.plan.limit_reached() {
            return WalkState::Quit;
        }
        let Ok(entry) = entry else {
            return WalkState::Continue;
        };
        if is_vcs_dir(&entry) {
            return WalkState::Skip;
        }
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            return WalkState::Continue;
        }
        let path = entry.path();
        if let Some(inc) = self.plan.include {
            let rel = path.strip_prefix(self.plan.root).unwrap_or(path);
            if !inc.is_match(rel) {
                return WalkState::Continue;
            }
        }
        let display = to_display_path(path, self.plan.display_base);
        let _ = self.plan.search_file(path, &display, &mut self.local);
        if self.plan.limit_reached() || self.plan.is_cancelled() {
            WalkState::Quit
        } else {
            WalkState::Continue
        }
    }
}

impl Drop for AstGrepVisitor<'_> {
    fn drop(&mut self) {
        if !self.local.is_empty() {
            let mut guard = self.out.lock().expect("ast_grep collector lock");
            guard.append(&mut self.local);
        }
    }
}

fn err_response(code: Option<String>, error: String) -> AstGrepResponse {
    AstGrepResponse {
        ok: false,
        matches: Vec::new(),
        truncated: false,
        code,
        error: Some(error),
    }
}

fn find_enclosing_item(items: &[OutlineItem], line: usize) -> Option<&OutlineItem> {
    items
        .iter()
        .filter(|item| item.start <= line && line <= item.end)
        .min_by_key(|item| (item.end - item.start, std::cmp::Reverse(item.depth)))
}

pub fn ast_grep(req: &AstGrepRequest) -> AstGrepResponse {
    ast_grep_at(req, None)
}

pub fn ast_grep_at(req: &AstGrepRequest, cwd: Option<&Path>) -> AstGrepResponse {
    let cancelled = cancel::flag();
    if req.pattern.trim().is_empty() {
        return err_response(None, "AST pattern must be non-empty".to_string());
    }
    let strictness = match parse_strictness(req.strictness.as_deref()) {
        Ok(s) => s,
        Err(msg) => return err_response(None, msg),
    };
    let include = match req.include.as_deref() {
        Some(pat) if !pat.trim().is_empty() => match compile_relative_glob(pat) {
            Ok(g) => Some(g),
            Err(msg) => return err_response(None, msg),
        },
        _ => None,
    };
    let raw_root = Path::new(&req.path);
    let root: PathBuf = if raw_root.is_absolute() {
        raw_root.to_path_buf()
    } else if let Some(base) = cwd {
        base.join(raw_root)
    } else {
        raw_root.to_path_buf()
    };
    let meta = match std::fs::metadata(&root) {
        Ok(m) => m,
        Err(e) => {
            let (code, msg) = map_io_error(&req.path, e);
            return err_response(code, msg);
        }
    };
    let explicit_lang = if let Some(raw_lang) = req.lang.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Some(language) = Language::from_name(raw_lang) else {
            return err_response(None, format!("unknown AST language: \"{raw_lang}\""));
        };
        let Some(ast_lang) = AstLang::new(language) else {
            return err_response(
                None,
                format!("AST search is unsupported for {}: no tree-sitter grammar", language.code()),
            );
        };
        let compiled = match compile_pattern(ast_lang, &req.pattern, req.selector.as_deref(), strictness.clone()) {
            Ok(c) => c,
            Err(msg) => return err_response(None, msg),
        };
        Some((ast_lang, compiled))
    } else {
        None
    };

    let cwd_owned = cwd.map(Path::to_path_buf).or_else(|| std::env::current_dir().ok());
    let display_base = if raw_root.is_absolute() {
        None
    } else {
        cwd_owned.as_deref()
    };

    if meta.is_file() {
        let Some(file_lang) = AstLang::from_path(&root) else {
            return err_response(None, format!("AST search is unsupported for file type: {}", req.path));
        };
        let compiled = if let Some((explicit, compiled)) = explicit_lang {
            if explicit != file_lang {
                return AstGrepResponse {
                    ok: true,
                    matches: Vec::new(),
                    truncated: false,
                    code: None,
                    error: None,
                };
            }
            compiled
        } else {
            match compile_pattern(file_lang, &req.pattern, req.selector.as_deref(), strictness.clone()) {
                Ok(c) => c,
                Err(msg) => return err_response(None, msg),
            }
        };
        let plan = AstGrepPlan {
            root: &root,
            display_base,
            include: include.as_ref(),
            explicit_lang: None,
            pattern_src: &req.pattern,
            selector: req.selector.as_deref(),
            strictness,
            pattern_cache: Mutex::new(HashMap::new()),
            max_matches: req.max_matches,
            max_file_bytes: req.max_file_bytes,
            cancelled: cancelled.as_deref(),
            total_matches: AtomicUsize::new(0),
            truncated: AtomicBool::new(false),
        };
        let mut matches = Vec::new();
        let display = to_display_path(&root, display_base);
        if let Err(msg) = plan.search_file_with_pattern(&root, &display, file_lang, &compiled, &mut matches) {
            return err_response(None, msg);
        }
        return AstGrepResponse {
            ok: true,
            matches,
            truncated: plan.truncated.load(Ordering::Relaxed),
            code: None,
            error: None,
        };
    }

    let plan = AstGrepPlan {
        root: &root,
        display_base,
        include: include.as_ref(),
        explicit_lang,
        pattern_src: &req.pattern,
        selector: req.selector.as_deref(),
        strictness,
        pattern_cache: Mutex::new(HashMap::new()),
        max_matches: req.max_matches,
        max_file_bytes: req.max_file_bytes,
        cancelled: cancelled.as_deref(),
        total_matches: AtomicUsize::new(0),
        truncated: AtomicBool::new(false),
    };
    let collected = Mutex::new(Vec::new());
    let wb = make_walk_builder(&root, req.ignored, req.follow_links);
    let mut collector = AstGrepCollector {
        plan: &plan,
        out: &collected,
    };
    wb.build_parallel().visit(&mut collector);
    let mut matches = collected.into_inner().expect("ast_grep collector mutex");
    matches.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.start_line.cmp(&b.start_line))
            .then_with(|| a.end_line.cmp(&b.end_line))
    });
    if req.max_matches > 0 && matches.len() > req.max_matches {
        matches.truncate(req.max_matches);
        plan.truncated.store(true, Ordering::Relaxed);
    }
    AstGrepResponse {
        ok: true,
        matches,
        truncated: plan.truncated.load(Ordering::Relaxed),
        code: None,
        error: None,
    }
}
