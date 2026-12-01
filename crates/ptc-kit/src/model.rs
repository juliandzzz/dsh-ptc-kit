//! Core domain types for single-file structural outlines.

use serde::{Deserialize, Serialize};

use crate::hash::line_ref;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Module,
    Struct,
    Class,
    Enum,
    Trait,
    Interface,
    Impl,
    Type,
    Fn,
    Method,
    Theorem,
    Field,
    Const,
    Macro,
    Frontmatter,
    Heading,
    CodeBlock,
    Key,
}

impl NodeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Module => "mod",
            Self::Struct => "struct",
            Self::Class => "class",
            Self::Enum => "enum",
            Self::Trait => "trait",
            Self::Interface => "interface",
            Self::Impl => "impl",
            Self::Type => "type",
            Self::Fn => "fn",
            Self::Method => "method",
            Self::Theorem => "theorem",
            Self::Field => "field",
            Self::Const => "const",
            Self::Macro => "macro",
            Self::Frontmatter => "frontmatter",
            Self::Heading => "heading",
            Self::CodeBlock => "code",
            Self::Key => "key",
        }
    }
}

/// Raw structural node produced by language extractors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineNode {
    pub kind: NodeKind,
    pub name: String,
    pub signature: String,
    pub public: bool,
    /// 1-based inclusive start line.
    pub start_line: usize,
    /// 1-based inclusive end line.
    pub end_line: usize,
    pub children: Vec<OutlineNode>,
}

impl OutlineNode {
    pub fn new(
        kind: NodeKind,
        name: impl Into<String>,
        signature: impl Into<String>,
        public: bool,
        start_line: usize,
        end_line: usize,
    ) -> Self {
        Self {
            kind,
            name: name.into(),
            signature: signature.into(),
            public,
            start_line,
            end_line: end_line.max(start_line),
            children: Vec::new(),
        }
    }

    pub fn with_children(mut self, children: Vec<OutlineNode>) -> Self {
        self.children = children;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutlineItem {
    pub kind: NodeKind,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub qualified_name: String,
    pub signature: String,
    pub public: bool,
    pub depth: usize,
    pub start: usize,
    pub end: usize,
    #[serde(rename = "ref")]
    pub start_ref: String,
    #[serde(rename = "endRef")]
    pub end_ref: String,
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileOutline {
    pub path: String,
    pub language: String,
    #[serde(skip_serializing_if = "is_false", default)]
    pub unsupported: bool,
    pub total_lines: usize,
    #[serde(skip_serializing_if = "is_zero", default)]
    pub error_count: usize,
    pub items: Vec<OutlineItem>,
}

impl FileOutline {
    pub fn unsupported(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            language: "unsupported".to_string(),
            unsupported: true,
            total_lines: 0,
            error_count: 0,
            items: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct OutlineOptions {
    /// Maximum nesting depth to emit (0 = top-level only, None = unlimited).
    pub max_depth: Option<usize>,
    /// Keep only public/exported declarations (retaining containers that hold public children).
    pub public_only: bool,
    /// Include struct/class fields and enum variants where supported.
    pub include_fields: bool,
}

/// Flatten a tree of `OutlineNode`s into `OutlineItem`s with hashes, qualified names, and filters.
pub fn flatten_nodes(
    sep: &str,
    lines: &[&str],
    nodes: &[OutlineNode],
    opts: &OutlineOptions,
) -> Vec<OutlineItem> {
    let mut out = Vec::new();
    flatten_recursive(sep, lines, nodes, None, 0, opts, &mut out);
    out
}

fn has_public_descendant(node: &OutlineNode) -> bool {
    node.children
        .iter()
        .any(|c| c.public || has_public_descendant(c))
}

fn flatten_recursive(
    sep: &str,
    lines: &[&str],
    nodes: &[OutlineNode],
    parent_qual: Option<&str>,
    depth: usize,
    opts: &OutlineOptions,
    out: &mut Vec<OutlineItem>,
) {
    if let Some(max_depth) = opts.max_depth
        && depth > max_depth
    {
        return;
    }
    for node in nodes {
        if opts.public_only && !node.public && !has_public_descendant(node) {
            continue;
        }
        let qualified_name = match parent_qual {
            Some(p) if !p.is_empty() && !node.name.is_empty() => format!("{p}{sep}{}", node.name),
            _ => node.name.clone(),
        };
        let start_text = crate::hash::get_line(lines, node.start_line);
        let end_text = crate::hash::get_line(lines, node.end_line);
        out.push(OutlineItem {
            kind: node.kind,
            name: node.name.clone(),
            parent: parent_qual.map(ToString::to_string),
            qualified_name: qualified_name.clone(),
            signature: node.signature.clone(),
            public: node.public,
            depth,
            start: node.start_line,
            end: node.end_line,
            start_ref: line_ref(node.start_line, start_text),
            end_ref: line_ref(node.end_line, end_text),
        });
        if !node.children.is_empty() {
            let next_parent = if node.name.is_empty() {
                parent_qual
            } else {
                Some(qualified_name.as_str())
            };
            flatten_recursive(
                sep,
                lines,
                &node.children,
                next_parent,
                depth + 1,
                opts,
                out,
            );
        }
    }
}
