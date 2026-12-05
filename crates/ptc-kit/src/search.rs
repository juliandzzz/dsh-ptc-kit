//! Stateless `.gitignore`-aware parallel file discovery (`glob`) and ripgrep-backed hashed search (`grep`).
//!
//! Both operations share one consistent contract:
//! - `pattern` / `include` globs are ALWAYS matched relative to `path` (default `.`).
//! - `.gitignore` / `.ignore` / hidden files are respected by default; `ignored: true` opts in
//!   while still pruning VCS metadata directories (`.git`, `.svn`, `.hg`, `.bzr`, `.jj`, `.sl`).
//! - Unreadable subdirectories are skipped instead of aborting the whole walk; only an
//!   inaccessible or missing root `path` returns an error.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};
use ignore::{ParallelVisitor, ParallelVisitorBuilder, WalkBuilder, WalkState};
use serde::{Deserialize, Serialize};

use crate::cancel;
use crate::hash::line_hash;

const DEFAULT_MAX_GLOB_RESULTS: usize = 2000;
const DEFAULT_MAX_GREP_MATCHES: usize = 500;
pub(crate) const DEFAULT_MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const VCS_DIRS: &[&str] = &[".git", ".svn", ".hg", ".bzr", ".jj", ".sl"];
const MAX_WALK_THREADS: usize = 12;

fn default_max_glob_results() -> usize {
    DEFAULT_MAX_GLOB_RESULTS
}

fn default_max_grep_matches() -> usize {
    DEFAULT_MAX_GREP_MATCHES
}

fn default_max_file_bytes() -> u64 {
    DEFAULT_MAX_FILE_BYTES
}

pub(crate) fn walk_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().min(MAX_WALK_THREADS))
        .unwrap_or(4)
}

#[derive(Debug, Clone, Deserialize)]
pub struct GlobRequest {
    pub pattern: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub ignored: bool,
    #[serde(rename = "followLinks", default)]
    pub follow_links: bool,
    #[serde(rename = "maxResults", default = "default_max_glob_results")]
    pub max_results: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlobResponse {
    pub ok: bool,
    pub root: String,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GrepRequest {
    pub pattern: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub include: Option<String>,
    #[serde(default)]
    pub literal: bool,
    #[serde(rename = "ignoreCase", default)]
    pub ignore_case: bool,
    #[serde(default)]
    pub ignored: bool,
    #[serde(rename = "followLinks", default)]
    pub follow_links: bool,
    #[serde(rename = "maxMatches", default = "default_max_grep_matches")]
    pub max_matches: usize,
    #[serde(rename = "maxFileBytes", default = "default_max_file_bytes")]
    pub max_file_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrepMatch {
    pub path: String,
    #[serde(rename = "lineNumber")]
    pub line_number: usize,
    pub line: String,
    #[serde(rename = "ref")]
    pub line_ref: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrepResponse {
    pub ok: bool,
    #[serde(default)]
    pub matches: Vec<GrepMatch>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Build a glob matcher relative to the search root.
/// - Patterns without `/` match the basename at any depth (`pat` and `**/pat`).
/// - Patterns with `/` match the path relative to the search root directly.
pub(crate) fn compile_relative_glob(raw: &str) -> Result<GlobSet, String> {
    let mut pat = raw.trim();
    if pat.is_empty() {
        return Err("glob pattern must be non-empty".to_string());
    }
    while let Some(stripped) = pat.strip_prefix("./") {
        pat = stripped;
    }
    if pat.is_empty() {
        return Err("glob pattern must be non-empty".to_string());
    }
    let mut builder = GlobSetBuilder::new();
    if !pat.contains('/') {
        builder.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map_err(|e| format!("invalid glob pattern \"{raw}\": {e}"))?,
        );
        builder.add(
            GlobBuilder::new(&format!("**/{pat}"))
                .literal_separator(true)
                .build()
                .map_err(|e| format!("invalid glob pattern \"{raw}\": {e}"))?,
        );
    } else {
        builder.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map_err(|e| format!("invalid glob pattern \"{raw}\": {e}"))?,
        );
    }
    builder
        .build()
        .map_err(|e| format!("invalid glob pattern \"{raw}\": {e}"))
}

pub(crate) fn to_display_path(path: &Path, cwd: Option<&Path>) -> String {
    if let Some(base) = cwd
        && let Ok(rel) = path.strip_prefix(base)
    {
        let s = rel.to_string_lossy();
        if s.is_empty() {
            return ".".to_string();
        }
        return s.replace('\\', "/");
    }
    path.to_string_lossy().replace('\\', "/")
}

pub(crate) fn make_walk_builder(root: &Path, ignored: bool, follow_links: bool) -> WalkBuilder {
    let mut wb = WalkBuilder::new(root);
    wb.standard_filters(!ignored);
    wb.follow_links(follow_links);
    wb.threads(walk_threads());
    if ignored {
        wb.hidden(false);
        wb.git_ignore(false);
        wb.git_global(false);
        wb.git_exclude(false);
        wb.ignore(false);
        wb.parents(false);
    }
    wb
}

pub(crate) fn is_vcs_dir(entry: &ignore::DirEntry) -> bool {
    entry.depth() > 0
        && entry.file_type().is_some_and(|ft| ft.is_dir())
        && entry
            .file_name()
            .to_str()
            .is_some_and(|name| VCS_DIRS.contains(&name))
}

pub(crate) fn map_io_error(display: &str, err: std::io::Error) -> (Option<String>, String) {
    match err.kind() {
        ErrorKind::NotFound => (Some("ENOENT".to_string()), format!("ENOENT: path not found: \"{display}\"")),
        ErrorKind::PermissionDenied => (Some("EACCES".to_string()), format!("EACCES: permission denied: \"{display}\"")),
        _ => (None, format!("cannot access \"{display}\": {err}")),
    }
}

struct GlobCollector<'a> {
    cancelled: Option<&'a AtomicBool>,
    abs_root: &'a Path,
    cwd: Option<&'a Path>,
    matcher: &'a GlobSet,
    shared: &'a Mutex<Vec<(SystemTime, String)>>,
}

struct GlobVisitor<'a> {
    cancelled: Option<&'a AtomicBool>,
    abs_root: &'a Path,
    cwd: Option<&'a Path>,
    matcher: &'a GlobSet,
    shared: &'a Mutex<Vec<(SystemTime, String)>>,
    local: Vec<(SystemTime, String)>,
}

impl<'s> ParallelVisitorBuilder<'s> for GlobCollector<'s> {
    fn build(&mut self) -> Box<dyn ParallelVisitor + 's> {
        Box::new(GlobVisitor {
            cancelled: self.cancelled,
            abs_root: self.abs_root,
            cwd: self.cwd,
            matcher: self.matcher,
            shared: self.shared,
            local: Vec::new(),
        })
    }
}

impl ParallelVisitor for GlobVisitor<'_> {
    fn visit(&mut self, entry: Result<ignore::DirEntry, ignore::Error>) -> WalkState {
        if cancel::is_set(self.cancelled) {
            return WalkState::Quit;
        }
        let Ok(entry) = entry else {
            return WalkState::Continue;
        };
        if is_vcs_dir(&entry) {
            return WalkState::Skip;
        }
        if entry.depth() == 0 || !entry.file_type().is_some_and(|ft| ft.is_file()) {
            return WalkState::Continue;
        }
        let Ok(rel) = entry.path().strip_prefix(self.abs_root) else {
            return WalkState::Continue;
        };
        let rel_norm = rel.to_string_lossy().replace('\\', "/");
        if !self.matcher.is_match(rel_norm.as_str()) {
            return WalkState::Continue;
        }
        let mtime = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let disp = to_display_path(entry.path(), self.cwd);
        self.local.push((mtime, disp));
        WalkState::Continue
    }
}

impl Drop for GlobVisitor<'_> {
    fn drop(&mut self) {
        if !self.local.is_empty()
            && let Ok(mut guard) = self.shared.lock()
        {
            guard.append(&mut self.local);
        }
    }
}

pub fn glob_files(req: &GlobRequest) -> GlobResponse {
    glob_files_at(req, std::env::current_dir().ok().as_deref())
}

/// Search relative to a caller-supplied working directory, never changing the process cwd.
pub fn glob_files_at(req: &GlobRequest, cwd: Option<&Path>) -> GlobResponse {
    let matcher = match compile_relative_glob(&req.pattern) {
        Ok(m) => m,
        Err(msg) => {
            return GlobResponse {
                ok: false,
                root: req.path.clone().unwrap_or_else(|| ".".to_string()),
                paths: Vec::new(),
                total: 0,
                truncated: false,
                code: Some("INVALID_PATTERN".to_string()),
                error: Some(msg),
            };
        }
    };

    let raw_root = req.path.as_deref().unwrap_or(".");
    let abs_root = cwd.map_or_else(|| Path::new(raw_root).to_owned(), |base| base.join(raw_root));
    let display_root = if req.path.is_none() {
        ".".to_string()
    } else {
        to_display_path(&abs_root, cwd)
    };

    let meta = match std::fs::metadata(&abs_root) {
        Ok(m) => m,
        Err(e) => {
            let (code, error) = map_io_error(raw_root, e);
            return GlobResponse {
                ok: false,
                root: display_root,
                paths: Vec::new(),
                total: 0,
                truncated: false,
                code,
                error: Some(error),
            };
        }
    };
    if !meta.is_dir() {
        return GlobResponse {
            ok: false,
            root: display_root,
            paths: Vec::new(),
            total: 0,
            truncated: false,
            code: Some("ENOTDIR".to_string()),
            error: Some(format!("ENOTDIR: glob path \"{raw_root}\" is not a directory")),
        };
    }

    let shared: Mutex<Vec<(SystemTime, String)>> = Mutex::new(Vec::new());
    let cancelled = cancel::flag();
    let mut collector = GlobCollector {
        cancelled: cancelled.as_deref(),
        abs_root: &abs_root,
        cwd,
        matcher: &matcher,
        shared: &shared,
    };
    make_walk_builder(&abs_root, req.ignored, req.follow_links)
        .build_parallel()
        .visit(&mut collector);

    let mut matched = shared.into_inner().unwrap_or_default();
    matched.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let total = matched.len();
    let truncated = req.max_results > 0 && total > req.max_results;
    let paths: Vec<String> = if truncated {
        matched.into_iter().take(req.max_results).map(|(_, p)| p).collect()
    } else {
        matched.into_iter().map(|(_, p)| p).collect()
    };

    GlobResponse {
        ok: true,
        root: display_root,
        paths,
        total,
        truncated,
        code: None,
        error: None,
    }
}

fn make_searcher() -> Searcher {
    SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(b'\x00'))
        .line_number(true)
        .build()
}

struct HashedSink<'a> {
    cancelled: Option<&'a AtomicBool>,
    display_path: &'a str,
    max_matches: usize,
    total_found: &'a AtomicUsize,
    truncated: &'a AtomicBool,
    out: &'a mut Vec<GrepMatch>,
}

impl Sink for HashedSink<'_> {
    type Error = std::io::Error;

    fn matched(&mut self, _searcher: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        if cancel::is_set(self.cancelled) {
            return Ok(false);
        }
        let raw = mat.bytes();
        let line_bytes = raw.strip_suffix(b"\n").unwrap_or(raw);
        let line_bytes = line_bytes.strip_suffix(b"\r").unwrap_or(line_bytes);
        let Ok(line) = std::str::from_utf8(line_bytes) else {
            return Ok(true);
        };
        if self.max_matches > 0 {
            let prev = self.total_found.fetch_add(1, Ordering::Relaxed);
            if prev >= self.max_matches {
                self.truncated.store(true, Ordering::Relaxed);
                return Ok(false);
            }
        }
        let line_number = mat.line_number().unwrap_or(1) as usize;
        let hash = line_hash(line);
        let line_ref = format!("{line_number}#{hash}");
        self.out.push(GrepMatch {
            path: self.display_path.to_string(),
            line_number,
            line: line.to_string(),
            line_ref,
        });
        Ok(true)
    }
}

struct GrepPlan<'a> {
    cancelled: Option<&'a AtomicBool>,
    matcher: &'a grep_regex::RegexMatcher,
    max_file_bytes: u64,
    max_matches: usize,
    total_found: &'a AtomicUsize,
    truncated: &'a AtomicBool,
}

fn search_single_file(
    plan: &GrepPlan<'_>,
    searcher: &mut Searcher,
    file_path: &Path,
    display_path: &str,
    out: &mut Vec<GrepMatch>,
) {
    let Ok(meta) = std::fs::metadata(file_path) else {
        return;
    };
    if !meta.is_file() || meta.len() > plan.max_file_bytes {
        return;
    }
    let mut sink = HashedSink {
        cancelled: plan.cancelled,
        display_path,
        max_matches: plan.max_matches,
        total_found: plan.total_found,
        truncated: plan.truncated,
        out,
    };
    let _ = searcher.search_path(plan.matcher, file_path, &mut sink);
}

struct GrepCollector<'a> {
    abs_root: &'a Path,
    cwd: Option<&'a Path>,
    include: Option<&'a GlobSet>,
    plan: &'a GrepPlan<'a>,
    shared: &'a Mutex<Vec<GrepMatch>>,
}

struct GrepVisitor<'a> {
    abs_root: &'a Path,
    cwd: Option<&'a Path>,
    include: Option<&'a GlobSet>,
    plan: &'a GrepPlan<'a>,
    shared: &'a Mutex<Vec<GrepMatch>>,
    searcher: Searcher,
    local: Vec<GrepMatch>,
}

impl<'s> ParallelVisitorBuilder<'s> for GrepCollector<'s> {
    fn build(&mut self) -> Box<dyn ParallelVisitor + 's> {
        Box::new(GrepVisitor {
            abs_root: self.abs_root,
            cwd: self.cwd,
            include: self.include,
            plan: self.plan,
            shared: self.shared,
            searcher: make_searcher(),
            local: Vec::new(),
        })
    }
}

impl ParallelVisitor for GrepVisitor<'_> {
    fn visit(&mut self, entry: Result<ignore::DirEntry, ignore::Error>) -> WalkState {
        if self.plan.truncated.load(Ordering::Relaxed) || cancel::is_set(self.plan.cancelled) {
            return WalkState::Quit;
        }
        let Ok(entry) = entry else {
            return WalkState::Continue;
        };
        if is_vcs_dir(&entry) {
            return WalkState::Skip;
        }
        if entry.depth() == 0 || !entry.file_type().is_some_and(|ft| ft.is_file()) {
            return WalkState::Continue;
        }
        if let Some(inc) = self.include {
            let Ok(rel) = entry.path().strip_prefix(self.abs_root) else {
                return WalkState::Continue;
            };
            let rel_norm = rel.to_string_lossy().replace('\\', "/");
            if !inc.is_match(rel_norm.as_str()) {
                return WalkState::Continue;
            }
        }
        let disp = to_display_path(entry.path(), self.cwd);
        search_single_file(self.plan, &mut self.searcher, entry.path(), &disp, &mut self.local);
        if self.plan.truncated.load(Ordering::Relaxed) || cancel::is_set(self.plan.cancelled) {
            WalkState::Quit
        } else {
            WalkState::Continue
        }
    }
}

impl Drop for GrepVisitor<'_> {
    fn drop(&mut self) {
        if !self.local.is_empty()
            && let Ok(mut guard) = self.shared.lock()
        {
            guard.append(&mut self.local);
        }
    }
}

pub fn grep_lines(req: &GrepRequest) -> GrepResponse {
    grep_lines_at(req, std::env::current_dir().ok().as_deref())
}

/// Search relative to a caller-supplied working directory, never changing the process cwd.
pub fn grep_lines_at(req: &GrepRequest, cwd: Option<&Path>) -> GrepResponse {
    if req.pattern.is_empty() {
        return GrepResponse {
            ok: false,
            matches: Vec::new(),
            truncated: false,
            code: Some("INVALID_PATTERN".to_string()),
            error: Some("grep pattern must be non-empty".to_string()),
        };
    }
    let matcher = match RegexMatcherBuilder::new()
        .fixed_strings(req.literal)
        .case_insensitive(req.ignore_case)
        .multi_line(true)
        .crlf(true)
        .line_terminator(Some(b'\n'))
        .build(&req.pattern)
    {
        Ok(m) => m,
        Err(e) => {
            return GrepResponse {
                ok: false,
                matches: Vec::new(),
                truncated: false,
                code: Some("INVALID_PATTERN".to_string()),
                error: Some(format!("invalid grep regex: {e}")),
            };
        }
    };

    let include_matcher = match req.include.as_deref() {
        Some(inc) if !inc.is_empty() => match compile_relative_glob(inc) {
            Ok(m) => Some(m),
            Err(msg) => {
                return GrepResponse {
                    ok: false,
                    matches: Vec::new(),
                    truncated: false,
                    code: Some("INVALID_PATTERN".to_string()),
                    error: Some(msg),
                };
            }
        },
        _ => None,
    };

    let raw_root = req.path.as_deref().unwrap_or(".");
    let abs_root = cwd.map_or_else(|| Path::new(raw_root).to_owned(), |base| base.join(raw_root));
    let meta = match std::fs::metadata(&abs_root) {
        Ok(m) => m,
        Err(e) => {
            let (code, error) = map_io_error(raw_root, e);
            return GrepResponse {
                ok: false,
                matches: Vec::new(),
                truncated: false,
                code,
                error: Some(error),
            };
        }
    };

    let total_found = AtomicUsize::new(0);
    let truncated_flag = AtomicBool::new(false);
    let mut matches = Vec::new();

    let cancelled = cancel::flag();
    let plan = GrepPlan {
        cancelled: cancelled.as_deref(),
        matcher: &matcher,
        max_file_bytes: req.max_file_bytes,
        max_matches: req.max_matches,
        total_found: &total_found,
        truncated: &truncated_flag,
    };

    if meta.is_file() {
        let disp = to_display_path(&abs_root, cwd);
        let mut searcher = make_searcher();
        search_single_file(&plan, &mut searcher, &abs_root, &disp, &mut matches);
    } else if meta.is_dir() {
        let shared: Mutex<Vec<GrepMatch>> = Mutex::new(Vec::new());
        let mut collector = GrepCollector {
            abs_root: &abs_root,
            cwd,
            include: include_matcher.as_ref(),
            plan: &plan,
            shared: &shared,
        };
        make_walk_builder(&abs_root, req.ignored, req.follow_links)
            .build_parallel()
            .visit(&mut collector);
        matches = shared.into_inner().unwrap_or_default();
        matches.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.line_number.cmp(&b.line_number)));
    } else {
        return GrepResponse {
            ok: false,
            matches: Vec::new(),
            truncated: false,
            code: None,
            error: Some(format!("grep path \"{raw_root}\" is neither a file nor a directory")),
        };
    }

    let mut truncated = truncated_flag.load(Ordering::Relaxed);
    if req.max_matches > 0 && matches.len() > req.max_matches {
        matches.truncate(req.max_matches);
        truncated = true;
    }

    GrepResponse {
        ok: true,
        matches,
        truncated,
        code: None,
        error: None,
    }
}
