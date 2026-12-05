//! Language detection, shared extraction context, and per-language extractors.

pub mod build_script;
pub mod c_cpp;
pub mod csharp;
pub mod formal;
pub mod functional;
pub mod go;
pub mod infra_config;
pub mod java;
pub mod jvm_dynamic;
pub mod lean;
pub mod markdown;
pub mod python;
pub mod rust;
pub mod schema_academic;
pub mod structured;
pub mod swift;
pub mod systems_sci_gpu;
pub mod ts_js;
pub mod typst;
pub mod web_markup;
use std::path::Path;

use tree_sitter::Node;

use crate::hash::split_lines;
use crate::model::OutlineNode;
use crate::runtime::{self, GrammarId};

const MAX_SIGNATURE_CHARS: usize = 140;

/// Node kinds used for comments across the supported grammars.
const COMMENT_KINDS: [&str; 4] = ["comment", "line_comment", "block_comment", "multiline_comment"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Markdown,
    Yaml,
    Toml,
    Json,
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    Go,
    C,
    Cpp,
    CSharp,
    Java,
    Swift,
    Lean,
    Typst,
    // Tier 1: Build/Script + Schema/Query + Academic
    Bash,
    Just,
    Make,
    Dockerfile,
    CMake,
    Sql,
    Proto,
    Graphql,
    Latex,
    Bibtex,
    // Tier 2: Web/Markup + Infra/Config
    Html,
    Xml,
    Css,
    Scss,
    Vue,
    Svelte,
    Astro,
    Hcl,
    Nix,
    Ini,
    Kdl,
    Json5,
    Ron,
    // Tier 3: Mainstream + Functional + Scientific/GPU
    Kotlin,
    Scala,
    Ruby,
    Php,
    Lua,
    Dart,
    Elixir,
    Haskell,
    Ocaml,
    OcamlInterface,
    Zig,
    Julia,
    R,
    Wgsl,
    Glsl,
    // Tier 4: Formal
    Coq,
    Isabelle,
    TlaPlus,
    SmtLib2,
}

impl Language {
    pub const ALL: [Language; 59] = [
        Self::Markdown,
        Self::Yaml,
        Self::Toml,
        Self::Json,
        Self::Rust,
        Self::TypeScript,
        Self::Tsx,
        Self::JavaScript,
        Self::Python,
        Self::Go,
        Self::C,
        Self::Cpp,
        Self::CSharp,
        Self::Java,
        Self::Swift,
        Self::Lean,
        Self::Typst,
        Self::Bash,
        Self::Just,
        Self::Make,
        Self::Dockerfile,
        Self::CMake,
        Self::Sql,
        Self::Proto,
        Self::Graphql,
        Self::Latex,
        Self::Bibtex,
        Self::Html,
        Self::Xml,
        Self::Css,
        Self::Scss,
        Self::Vue,
        Self::Svelte,
        Self::Astro,
        Self::Hcl,
        Self::Nix,
        Self::Ini,
        Self::Kdl,
        Self::Json5,
        Self::Ron,
        Self::Kotlin,
        Self::Scala,
        Self::Ruby,
        Self::Php,
        Self::Lua,
        Self::Dart,
        Self::Elixir,
        Self::Haskell,
        Self::Ocaml,
        Self::OcamlInterface,
        Self::Zig,
        Self::Julia,
        Self::R,
        Self::Wgsl,
        Self::Glsl,
        Self::Coq,
        Self::Isabelle,
        Self::TlaPlus,
        Self::SmtLib2,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Yaml => "yaml",
            Self::Toml => "toml",
            Self::Json => "json",
            Self::Rust => "rs",
            Self::TypeScript => "ts",
            Self::Tsx => "tsx",
            Self::JavaScript => "js",
            Self::Python => "py",
            Self::Go => "go",
            Self::C => "c",
            Self::Cpp => "cpp",
            Self::CSharp => "cs",
            Self::Typst => "typst",
            Self::Lean => "lean",
            Self::Java => "java",
            Self::Swift => "swift",
            Self::Bash => "bash",
            Self::Just => "just",
            Self::Make => "make",
            Self::Dockerfile => "dockerfile",
            Self::CMake => "cmake",
            Self::Sql => "sql",
            Self::Proto => "proto",
            Self::Graphql => "graphql",
            Self::Latex => "latex",
            Self::Bibtex => "bibtex",
            Self::Html => "html",
            Self::Xml => "xml",
            Self::Css => "css",
            Self::Scss => "scss",
            Self::Vue => "vue",
            Self::Svelte => "svelte",
            Self::Astro => "astro",
            Self::Hcl => "hcl",
            Self::Nix => "nix",
            Self::Ini => "ini",
            Self::Kdl => "kdl",
            Self::Json5 => "json5",
            Self::Ron => "ron",
            Self::Kotlin => "kt",
            Self::Scala => "scala",
            Self::Ruby => "rb",
            Self::Php => "php",
            Self::Lua => "lua",
            Self::Dart => "dart",
            Self::Elixir => "ex",
            Self::Haskell => "hs",
            Self::Ocaml => "ml",
            Self::OcamlInterface => "mli",
            Self::Zig => "zig",
            Self::Julia => "jl",
            Self::R => "r",
            Self::Wgsl => "wgsl",
            Self::Glsl => "glsl",
            Self::Coq => "coq",
            Self::Isabelle => "isabelle",
            Self::TlaPlus => "tla",
            Self::SmtLib2 => "smt2",
        }
    }

    /// Separator used when building `qualified_name` for nested items.
    pub const fn scope_sep(self) -> &'static str {
        match self {
            Self::Rust | Self::Cpp | Self::C | Self::Ruby | Self::Php => "::",
            Self::Markdown | Self::Typst | Self::Latex | Self::Html | Self::Xml => " > ",
            _ => ".",
        }
    }

    pub const fn grammar_id(self) -> Option<GrammarId> {
        match self {
            Self::Markdown | Self::Lean | Self::Coq | Self::Isabelle => None,
            Self::Yaml => Some(GrammarId::Yaml),
            Self::Toml => Some(GrammarId::Toml),
            Self::Json => Some(GrammarId::Json),
            Self::Rust => Some(GrammarId::Rust),
            Self::TypeScript => Some(GrammarId::TypeScript),
            Self::Tsx => Some(GrammarId::Tsx),
            Self::JavaScript => Some(GrammarId::JavaScript),
            Self::Python => Some(GrammarId::Python),
            Self::Go => Some(GrammarId::Go),
            Self::C => Some(GrammarId::C),
            Self::Cpp => Some(GrammarId::Cpp),
            Self::CSharp => Some(GrammarId::CSharp),
            Self::Java => Some(GrammarId::Java),
            Self::Swift => Some(GrammarId::Swift),
            Self::Typst => Some(GrammarId::Typst),
            Self::Bash => Some(GrammarId::Bash),
            Self::Just => Some(GrammarId::Just),
            Self::Make => Some(GrammarId::Make),
            Self::Dockerfile => Some(GrammarId::Dockerfile),
            Self::CMake => Some(GrammarId::CMake),
            Self::Sql => Some(GrammarId::Sql),
            Self::Proto => Some(GrammarId::Proto),
            Self::Graphql => Some(GrammarId::Graphql),
            Self::Latex => Some(GrammarId::Latex),
            Self::Bibtex => Some(GrammarId::Bibtex),
            Self::Html => Some(GrammarId::Html),
            Self::Xml => Some(GrammarId::Xml),
            Self::Css => Some(GrammarId::Css),
            Self::Scss => Some(GrammarId::Scss),
            Self::Vue => Some(GrammarId::Vue),
            Self::Svelte => Some(GrammarId::Svelte),
            Self::Astro => Some(GrammarId::Astro),
            Self::Hcl => Some(GrammarId::Hcl),
            Self::Nix => Some(GrammarId::Nix),
            Self::Ini => Some(GrammarId::Ini),
            Self::Kdl => Some(GrammarId::Kdl),
            Self::Json5 => Some(GrammarId::Json5),
            Self::Ron => Some(GrammarId::Ron),
            Self::Kotlin => Some(GrammarId::Kotlin),
            Self::Scala => Some(GrammarId::Scala),
            Self::Ruby => Some(GrammarId::Ruby),
            Self::Php => Some(GrammarId::Php),
            Self::Lua => Some(GrammarId::Lua),
            Self::Dart => Some(GrammarId::Dart),
            Self::Elixir => Some(GrammarId::Elixir),
            Self::Haskell => Some(GrammarId::Haskell),
            Self::Ocaml => Some(GrammarId::Ocaml),
            Self::OcamlInterface => Some(GrammarId::OcamlInterface),
            Self::Zig => Some(GrammarId::Zig),
            Self::Julia => Some(GrammarId::Julia),
            Self::R => Some(GrammarId::R),
            Self::Wgsl => Some(GrammarId::Wgsl),
            Self::Glsl => Some(GrammarId::Glsl),
            Self::TlaPlus => Some(GrammarId::TlaPlus),
            Self::SmtLib2 => Some(GrammarId::SmtLib2),
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            let lower = name.to_ascii_lowercase();
            match lower.as_str() {
                "justfile" | ".justfile" => return Some(Self::Just),
                "makefile" | "gnumakefile" | "bsdmakefile" => return Some(Self::Make),
                "dockerfile" | "containerfile" => return Some(Self::Dockerfile),
                "cmakelists.txt" => return Some(Self::CMake),
                "rakefile" | "gemfile" | "fastfile" | "podfile" => return Some(Self::Ruby),
                ".bashrc" | ".bash_profile" | ".zshrc" | ".zprofile" | ".profile" => {
                    return Some(Self::Bash);
                }
                ".gitconfig" => return Some(Self::Ini),
                _ => {}
            }
            if lower.starts_with("dockerfile.") || lower.starts_with("containerfile.") {
                return Some(Self::Dockerfile);
            }
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "md" | "markdown" | "mdx" | "mdown" => Some(Self::Markdown),
            "yaml" | "yml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            "json" | "jsonc" => Some(Self::Json),
            "rs" => Some(Self::Rust),
            "ts" | "mts" | "cts" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            "py" | "pyi" => Some(Self::Python),
            "go" => Some(Self::Go),
            "c" => Some(Self::C),
            // `.h` headers and CUDA `.cu`/`.cuh` files parse cleanly under tree-sitter-cpp.
            "h" | "hpp" | "hh" | "hxx" | "cpp" | "cc" | "cxx" | "cu" | "cuh" => Some(Self::Cpp),
            "cs" => Some(Self::CSharp),
            "typ" => Some(Self::Typst),
            "lean" => Some(Self::Lean),
            "v" => Some(Self::Coq),
            "thy" => Some(Self::Isabelle),
            "tla" => Some(Self::TlaPlus),
            "smt2" => Some(Self::SmtLib2),
            "java" => Some(Self::Java),
            "swift" => Some(Self::Swift),
            "sh" | "bash" | "zsh" => Some(Self::Bash),
            "just" => Some(Self::Just),
            "mk" | "mak" => Some(Self::Make),
            "dockerfile" | "containerfile" => Some(Self::Dockerfile),
            "cmake" => Some(Self::CMake),
            "sql" => Some(Self::Sql),
            "proto" => Some(Self::Proto),
            "graphql" | "gql" => Some(Self::Graphql),
            "tex" | "sty" | "cls" | "ltx" => Some(Self::Latex),
            "bib" => Some(Self::Bibtex),
            "html" | "htm" => Some(Self::Html),
            "xml" | "svg" | "xhtml" | "plist" => Some(Self::Xml),
            "css" => Some(Self::Css),
            "scss" => Some(Self::Scss),
            "vue" => Some(Self::Vue),
            "svelte" => Some(Self::Svelte),
            "astro" => Some(Self::Astro),
            "tf" | "tfvars" | "hcl" => Some(Self::Hcl),
            "nix" => Some(Self::Nix),
            "ini" | "cfg" | "conf" => Some(Self::Ini),
            "kdl" => Some(Self::Kdl),
            "json5" => Some(Self::Json5),
            "ron" => Some(Self::Ron),
            "kt" | "kts" => Some(Self::Kotlin),
            "scala" | "sc" | "sbt" => Some(Self::Scala),
            "rb" | "rake" => Some(Self::Ruby),
            "php" | "phtml" => Some(Self::Php),
            "lua" => Some(Self::Lua),
            "dart" => Some(Self::Dart),
            "ex" | "exs" => Some(Self::Elixir),
            "hs" => Some(Self::Haskell),
            "ml" => Some(Self::Ocaml),
            "mli" => Some(Self::OcamlInterface),
            "zig" => Some(Self::Zig),
            "jl" => Some(Self::Julia),
            "r" => Some(Self::R),
            "wgsl" => Some(Self::Wgsl),
            "glsl" | "vert" | "frag" | "comp" | "geom" | "tesc" | "tese" => Some(Self::Glsl),
            _ => None,
        }
    }

    /// Resolve a language by canonical code (`rs`, `ts`, `py`, ...) or common name/alias.
    pub fn from_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "yaml" | "yml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            "json" | "jsonc" => Some(Self::Json),
            "rs" | "rust" => Some(Self::Rust),
            "ts" | "typescript" => Some(Self::TypeScript),
            "tsx" => Some(Self::Tsx),
            "js" | "javascript" | "jsx" => Some(Self::JavaScript),
            "py" | "python" => Some(Self::Python),
            "go" | "golang" => Some(Self::Go),
            "c" => Some(Self::C),
            "cpp" | "c++" | "cxx" | "cc" => Some(Self::Cpp),
            "cs" | "csharp" | "c#" => Some(Self::CSharp),
            "java" => Some(Self::Java),
            "swift" => Some(Self::Swift),
            "typst" | "typ" => Some(Self::Typst),
            "lean" => Some(Self::Lean),
            "coq" | "rocq" => Some(Self::Coq),
            "isabelle" | "thy" => Some(Self::Isabelle),
            "tla" | "tlaplus" => Some(Self::TlaPlus),
            "smt2" | "smtlib2" => Some(Self::SmtLib2),
            "sh" | "bash" | "zsh" | "shell" => Some(Self::Bash),
            "just" => Some(Self::Just),
            "make" | "makefile" => Some(Self::Make),
            "dockerfile" | "docker" => Some(Self::Dockerfile),
            "cmake" => Some(Self::CMake),
            "sql" => Some(Self::Sql),
            "proto" | "protobuf" => Some(Self::Proto),
            "graphql" | "gql" => Some(Self::Graphql),
            "latex" | "tex" => Some(Self::Latex),
            "bibtex" | "bib" => Some(Self::Bibtex),
            "html" => Some(Self::Html),
            "xml" => Some(Self::Xml),
            "css" => Some(Self::Css),
            "scss" => Some(Self::Scss),
            "vue" => Some(Self::Vue),
            "svelte" => Some(Self::Svelte),
            "astro" => Some(Self::Astro),
            "hcl" | "tf" | "terraform" => Some(Self::Hcl),
            "nix" => Some(Self::Nix),
            "ini" => Some(Self::Ini),
            "kdl" => Some(Self::Kdl),
            "json5" => Some(Self::Json5),
            "ron" => Some(Self::Ron),
            "kt" | "kotlin" => Some(Self::Kotlin),
            "scala" => Some(Self::Scala),
            "rb" | "ruby" => Some(Self::Ruby),
            "php" => Some(Self::Php),
            "lua" => Some(Self::Lua),
            "dart" => Some(Self::Dart),
            "ex" | "elixir" => Some(Self::Elixir),
            "hs" | "haskell" => Some(Self::Haskell),
            "ml" | "ocaml" => Some(Self::Ocaml),
            "mli" => Some(Self::OcamlInterface),
            "zig" => Some(Self::Zig),
            "jl" | "julia" => Some(Self::Julia),
            "r" => Some(Self::R),
            "wgsl" => Some(Self::Wgsl),
            "glsl" => Some(Self::Glsl),
            _ => None,
        }
    }
}

/// Shared read-only context passed to every language extractor.
pub struct ExtractCtx<'a> {
    pub language: Language,
    pub source: &'a str,
    pub bytes: &'a [u8],
    pub lines: &'a [&'a str],
    pub include_fields: bool,
}

impl<'a> ExtractCtx<'a> {
    pub fn new(language: Language, source: &'a str, lines: &'a [&'a str], include_fields: bool) -> Self {
        Self {
            language,
            source,
            bytes: source.as_bytes(),
            lines,
            include_fields,
        }
    }

    /// UTF-8 slice for `node`.
    pub fn node_text(&self, node: Node<'_>) -> &'a str {
        let start = node.start_byte().min(self.bytes.len());
        let end = node.end_byte().min(self.bytes.len()).max(start);
        self.source.get(start..end).unwrap_or("")
    }

    /// Named field text helper.
    pub fn field_text(&self, node: Node<'_>, field: &str) -> Option<&'a str> {
        node.child_by_field_name(field).map(|n| self.node_text(n))
    }

    /// 1-based inclusive `(start_line, end_line)` for `node`.
    ///
    /// Clamps a trailing newline boundary (`end_position.column == 0`) back to the prior line.
    pub fn line_span(&self, node: Node<'_>) -> (usize, usize) {
        let start_row = node.start_position().row;
        let end_pos = node.end_position();
        let end_row = if end_pos.column == 0 && end_pos.row > start_row {
            end_pos.row - 1
        } else {
            end_pos.row
        };
        (start_row + 1, end_row + 1)
    }

    /// 1-based `(start_line, end_line)` for a declaration, extended over directly
    /// attached leading attributes and outer doc comments.
    ///
    /// Walks `node.prev_sibling()` backwards while the sibling is contiguous (no blank
    /// line in between) and is either an attribute/decorator of `attr_kinds` or a doc
    /// comment owned by the declaration below it. A blank line breaks the run, so module
    /// banners and unrelated comments stay out of the slice.
    pub fn decl_span(
        &self,
        node: Node<'_>,
        attr_kinds: &[&str],
        line_comment_is_doc: bool,
    ) -> (usize, usize) {
        let (mut start_line, end_line) = self.line_span(node);
        let mut current = node;
        while let Some(sibling) = current.prev_sibling() {
            let (sibling_start, sibling_end) = self.line_span(sibling);
            if sibling_end + 1 < start_line {
                break;
            }
            let attached = attr_kinds.contains(&sibling.kind())
                || self.is_outer_doc_comment(sibling, line_comment_is_doc);
            if !attached {
                break;
            }
            start_line = sibling_start;
            current = sibling;
        }
        (start_line, end_line)
    }

    /// Doc comment that documents the declaration below it.
    ///
    /// `///` and `/** */` qualify everywhere; `line_comment_is_doc` extends that to plain
    /// `//` lines (Go). Inner docs (`//!`, `/*! */`), banners (`////`), empty `/**/`, and
    /// ordinary comments never do.
    fn is_outer_doc_comment(&self, node: Node<'_>, line_comment_is_doc: bool) -> bool {
        if !COMMENT_KINDS.contains(&node.kind()) {
            return false;
        }
        if self.language == Language::Rust {
            // The Rust grammar marks doc comments structurally and leaves banners unmarked.
            let mut cursor = node.walk();
            return node
                .children(&mut cursor)
                .any(|child| child.kind() == "outer_doc_comment_marker");
        }
        let text = self.node_text(node).trim_start();
        if text.starts_with("//") {
            return line_comment_is_doc || (text.starts_with("///") && !text.starts_with("////"));
        }
        text.starts_with("/**") && !text.starts_with("/**/")
    }

    /// Build a clean single-line header signature from `node.start_byte()` up to `body`.
    ///
    /// When `body` is `None`, uses the node text up to the first `{` or newline.
    pub fn header_before(&self, node: Node<'_>, body: Option<Node<'_>>) -> String {
        let start = node.start_byte().min(self.bytes.len());
        let end = match body {
            Some(b) if b.start_byte() >= start => b.start_byte().min(self.bytes.len()),
            _ => node.end_byte().min(self.bytes.len()),
        };
        let raw = self.source.get(start..end).unwrap_or("");
        let trimmed = raw
            .trim()
            .trim_end_matches('{')
            .trim_end_matches(':')
            .trim_end_matches(';')
            .trim();
        Self::normalize_sig(trimmed)
    }

    /// Normalized single-line text of a node's first line.
    pub fn first_line(&self, node: Node<'_>) -> String {
        let raw = self.node_text(node).lines().next().unwrap_or("");
        Self::normalize_sig(raw.trim().trim_end_matches('{').trim())
    }

    /// Collapse internal whitespace/newlines and bound signature length.
    pub fn normalize_sig(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len().min(MAX_SIGNATURE_CHARS));
        let mut prev_ws = false;
        for ch in raw.chars() {
            if ch.is_whitespace() {
                if !out.is_empty() && !prev_ws {
                    out.push(' ');
                }
                prev_ws = true;
            } else {
                out.push(ch);
                prev_ws = false;
            }
        }
        let trimmed = out.trim();
        if trimmed.chars().count() <= MAX_SIGNATURE_CHARS {
            return trimmed.to_string();
        }
        let mut cut: String = trimmed.chars().take(MAX_SIGNATURE_CHARS - 1).collect();
        cut.push('…');
        cut
    }
}

/// Result of extracting structural nodes from a single source string.
pub struct ExtractedSource {
    pub nodes: Vec<OutlineNode>,
    pub error_count: usize,
}

/// Parse (if tree-sitter backed) and extract `OutlineNode`s from UTF-8 source text.
pub fn extract_source(
    language: Language,
    source: &str,
    lines: &[&str],
    include_fields: bool,
) -> Result<ExtractedSource, String> {
    let ctx = ExtractCtx::new(language, source, lines, include_fields);
    let Some(grammar_id) = language.grammar_id() else {
        let nodes = match language {
            Language::Markdown => markdown::extract(&ctx),
            Language::Lean => lean::extract(&ctx),
            Language::Coq => formal::coq::extract(&ctx),
            Language::Isabelle => formal::isabelle::extract(&ctx),
            _ => unreachable!(),
        };
        return Ok(ExtractedSource {
            nodes,
            error_count: 0,
        });
    };

    let ts_lang = runtime::get_language(grammar_id)?;
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&ts_lang)
        .map_err(|e| format!("failed to set tree-sitter language {:?}: {e}", language))?;
    let tree = crate::cancel::parse(&mut parser, source)
        .ok_or_else(|| format!("tree-sitter returned no parse tree for {:?}", language))?;

    let error_count = count_errors(tree.root_node());
    let nodes = match language {
        Language::Markdown | Language::Lean | Language::Coq | Language::Isabelle => {
            unreachable!()
        }
        Language::Yaml | Language::Toml | Language::Json => structured::extract(&tree, &ctx),
        Language::Rust => rust::extract(&tree, &ctx),
        Language::TypeScript | Language::Tsx | Language::JavaScript => ts_js::extract(&tree, &ctx),
        Language::Python => python::extract(&tree, &ctx),
        Language::Go => go::extract(&tree, &ctx),
        Language::C | Language::Cpp => c_cpp::extract(&tree, &ctx),
        Language::CSharp => csharp::extract(&tree, &ctx),
        Language::Java => java::extract(&tree, &ctx),
        Language::Swift => swift::extract(&tree, &ctx),
        Language::Typst => typst::extract(&tree, &ctx),
        Language::TlaPlus => formal::tla_plus::extract(&tree, &ctx),
        Language::SmtLib2 => formal::smtlib::extract(&tree, &ctx),
        Language::Bash
        | Language::Just
        | Language::Make
        | Language::Dockerfile
        | Language::CMake => build_script::extract(&tree, &ctx),
        Language::Sql
        | Language::Proto
        | Language::Graphql
        | Language::Latex
        | Language::Bibtex => schema_academic::extract(&tree, &ctx),
        Language::Html
        | Language::Xml
        | Language::Css
        | Language::Scss
        | Language::Vue
        | Language::Svelte
        | Language::Astro => web_markup::extract(&tree, &ctx),
        Language::Hcl
        | Language::Nix
        | Language::Ini
        | Language::Kdl
        | Language::Json5
        | Language::Ron => infra_config::extract(&tree, &ctx),
        Language::Kotlin
        | Language::Scala
        | Language::Ruby
        | Language::Php
        | Language::Lua
        | Language::Dart => jvm_dynamic::extract(&tree, &ctx),
        Language::Elixir
        | Language::Haskell
        | Language::Ocaml
        | Language::OcamlInterface => functional::extract(&tree, &ctx),
        Language::Zig
        | Language::Julia
        | Language::R
        | Language::Wgsl
        | Language::Glsl => systems_sci_gpu::extract(&tree, &ctx),
    };

    Ok(ExtractedSource { nodes, error_count })
}

/// Convenience helper for unit tests: extract directly from an in-memory source string.
pub fn extract_str(language: Language, source: &str) -> Result<Vec<OutlineNode>, String> {
    let lines = split_lines(source);
    extract_source(language, source, &lines, false).map(|r| r.nodes)
}

/// Count `ERROR` / `MISSING` nodes without recursing into clean subtrees.
fn count_errors(node: Node<'_>) -> usize {
    if !node.has_error() {
        return 0;
    }
    let mut total = usize::from(node.is_error() || node.is_missing());
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        total += count_errors(child);
    }
    total
}
