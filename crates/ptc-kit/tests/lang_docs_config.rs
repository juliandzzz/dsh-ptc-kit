//! Outline and symbol coverage for Markdown, YAML, TOML, and JSON.

use std::path::PathBuf;

use ptc_kit::format::render_outline;
use ptc_kit::lang::Language;
use ptc_kit::model::{FileOutline, NodeKind, OutlineItem, OutlineOptions};
use ptc_kit::outline_source;

fn outline(name: &str, lang: Language, source: &str) -> FileOutline {
    outline_source(name, lang, source, &OutlineOptions::default()).expect("outline")
}

fn qualified_names(file: &FileOutline) -> Vec<&str> {
    file.items.iter().map(|item| item.qualified_name.as_str()).collect()
}

fn item<'a>(file: &'a FileOutline, qualified: &str) -> &'a OutlineItem {
    file.items
        .iter()
        .find(|item| item.qualified_name == qualified)
        .unwrap_or_else(|| panic!("missing {qualified} in {:?}", qualified_names(file)))
}

fn lines(parts: &[&str]) -> String {
    let mut text = parts.join("\n");
    text.push('\n');
    text
}

const MARKDOWN_DOC: &[&str] = &[
    "---",
    "title: Outline Docs",
    "tags:",
    "  - docs",
    "---",
    "",
    "# Guide ##",
    "",
    "Intro paragraph.",
    "",
    "## Purpose",
    "",
    "Explains the tool.",
    "",
    "```rust",
    "# comment inside a fence",
    "## also not a heading",
    "```",
    "",
    "### Details",
    "",
    "More text.",
    "",
    "## Usage",
    "",
    "```bash",
    "# not a heading either",
    "```",
    "",
    "Setext Title",
    "============",
    "",
    "Body of setext section.",
    "",
    "###### Deep",
    "",
    "tail",
];

#[test]
fn markdown_frontmatter_headings_fences_and_nesting() {
    let src = lines(MARKDOWN_DOC);
    let file = outline("docs/guide.md", Language::Markdown, &src);

    assert_eq!(file.total_lines, MARKDOWN_DOC.len());
    assert_eq!(
        qualified_names(&file),
        vec![
            "frontmatter",
            "Guide",
            "Guide > Purpose",
            "Guide > Purpose > Details",
            "Guide > Usage",
            "Setext Title",
            "Setext Title > Deep",
        ],
    );

    let frontmatter = item(&file, "frontmatter");
    assert_eq!(frontmatter.kind, NodeKind::Frontmatter);
    assert_eq!(frontmatter.signature, "--- frontmatter");
    assert_eq!((frontmatter.start, frontmatter.end), (1, 5));

    let guide = item(&file, "Guide");
    assert_eq!(guide.signature, "# Guide");
    assert_eq!(guide.kind, NodeKind::Heading);
    assert!(guide.public);
    // Closing `##` hashes are stripped from the name, not from the signature.
    assert_eq!(guide.name, "Guide");
    assert_eq!((guide.start, guide.end), (7, 28));

    let purpose = item(&file, "Guide > Purpose");
    assert_eq!(purpose.signature, "## Purpose");
    assert_eq!((purpose.start, purpose.end), (11, 22));

    // A parent section must cover every child subsection.
    let details = item(&file, "Guide > Purpose > Details");
    assert_eq!((details.start, details.end), (20, 22));
    assert!(details.end <= purpose.end && purpose.end <= guide.end);

    let usage = item(&file, "Guide > Usage");
    assert_eq!((usage.start, usage.end), (24, 28));

    let setext = item(&file, "Setext Title");
    assert_eq!(setext.signature, "# Setext Title");
    assert_eq!((setext.start, setext.end), (30, 37));

    let deep = item(&file, "Setext Title > Deep");
    assert_eq!(deep.signature, "###### Deep");
    assert_eq!((deep.start, deep.end), (35, 37));

    // `#` lines inside fenced code blocks are not headings.
    assert!(!file.items.iter().any(|entry| entry.name.contains("comment")));
    assert!(!file.items.iter().any(|entry| entry.name.contains("also not a heading")));

    let rendered = render_outline(&outline("docs/guide.md", Language::Markdown, &src));
    assert!(rendered.contains("## Purpose"));
    assert!(rendered.contains("--- frontmatter"));
}

#[test]
fn markdown_frontmatter_needs_closing_fence_and_tolerates_bom() {
    let bom = lines(&["\u{feff}---", "title: x", "...", "# H1", "", "body"]);
    let file = outline("bom.md", Language::Markdown, &bom);
    assert_eq!(qualified_names(&file), vec!["frontmatter", "H1"]);
    let frontmatter = item(&file, "frontmatter");
    assert_eq!((frontmatter.start, frontmatter.end), (1, 3));

    // Unterminated frontmatter is not frontmatter; the headings still parse.
    let unclosed = lines(&["---", "# H1", "", "text"]);
    let file = outline("unclosed.md", Language::Markdown, &unclosed);
    assert_eq!(qualified_names(&file), vec!["H1"]);
    assert_eq!((item(&file, "H1").start, item(&file, "H1").end), (2, 4));

    // `---` that is not on line 1 never opens frontmatter.
    let mid = lines(&["# H1", "", "---", "", "text"]);
    let file = outline("mid.md", Language::Markdown, &mid);
    assert_eq!(qualified_names(&file), vec!["H1"]);
}

const YAML_PATCH: &[&str] = &[
    "version: 1",
    "plugins:",
    "  - id: preset-ptc-compact",
    "    enabled: true",
    "    config:",
    "      threshold: 0.75",
    "      tags: [a, b]",
    "    nested:",
    "      - name: inner",
    "        value: 3",
    "  - id: other",
    "    list:",
    "      - one",
    "      - two",
    "scalar: hello world",
];

#[test]
fn yaml_outline_labels_plugin_entries() {
    let src = lines(YAML_PATCH);
    let file = outline("cordis.patch.yml", Language::Yaml, &src);

    assert_eq!(
        qualified_names(&file),
        vec![
            "version",
            "plugins",
            "plugins.preset-ptc-compact",
            "plugins.preset-ptc-compact.enabled",
            "plugins.preset-ptc-compact.config",
            "plugins.preset-ptc-compact.config.threshold",
            "plugins.preset-ptc-compact.config.tags",
            "plugins.preset-ptc-compact.nested",
            "plugins.preset-ptc-compact.nested.inner",
            "plugins.preset-ptc-compact.nested.inner.value",
            "plugins.other",
            "plugins.other.list",
            "scalar",
        ],
    );

    let plugins = item(&file, "plugins");
    assert_eq!(plugins.signature, "plugins:");
    assert_eq!(plugins.kind, NodeKind::Key);
    assert_eq!((plugins.start, plugins.end), (2, 14));

    let entry = item(&file, "plugins.preset-ptc-compact");
    assert_eq!(entry.signature, "- id: preset-ptc-compact");
    assert_eq!((entry.start, entry.end), (3, 10));

    let enabled = item(&file, "plugins.preset-ptc-compact.enabled");
    assert_eq!(enabled.signature, "enabled: true");
    assert_eq!((enabled.start, enabled.end), (4, 4));

    let config = item(&file, "plugins.preset-ptc-compact.config");
    assert_eq!(config.signature, "config:");
    assert_eq!((config.start, config.end), (5, 7));

    let tags = item(&file, "plugins.preset-ptc-compact.config.tags");
    assert_eq!(tags.signature, "tags: [a, b]");

    // Scalar-only sequences must not explode into one node per string.
    let list = item(&file, "plugins.other.list");
    assert_eq!((list.start, list.end), (12, 14));
    assert!(!file.items.iter().any(|entry| entry.name == "one"));
    assert!(!file.items.iter().any(|entry| entry.name == "two"));

    let scalar = item(&file, "scalar");
    assert_eq!(scalar.signature, "scalar: hello world");

    let rendered = render_outline(&outline("cordis.patch.yml", Language::Yaml, &src));
    assert!(rendered.contains("- id: preset-ptc-compact"));
}

const YAML_WORKFLOW: &[&str] = &[
    "name: CI",
    "on:",
    "  push:",
    "    branches: [main]",
    "jobs:",
    "  build:",
    "    runs-on: ubuntu-latest",
    "    steps:",
    "      - name: Checkout",
    "        uses: actions/checkout@v4",
    "      - name: Test",
    "        run: cargo test",
];

#[test]
fn yaml_workflow_steps_and_symbol_lookup() {
    let src = lines(YAML_WORKFLOW);
    let file = outline("ci.yml", Language::Yaml, &src);

    let step = item(&file, "jobs.build.steps.Checkout");
    assert_eq!(step.signature, "- name: Checkout");
    assert_eq!((step.start, step.end), (9, 10));
    assert_eq!(item(&file, "jobs.build.steps.Checkout.uses").signature, "uses: actions/checkout@v4");

    assert!(render_outline(&file).contains("- name: Checkout"));
}

const TOML_MANIFEST: &[&str] = &[
    "title = \"demo\"",
    "",
    "[package]",
    "name = \"demo\"",
    "version = \"0.1.0\"",
    "keywords = [\"a\", \"b\"]",
    "",
    "[dependencies]",
    "serde = { version = \"1.0\", features = [\"derive\"] }",
    "tokio = \"1\"",
    "",
    "[[bin]]",
    "name = \"demo\"",
    "path = \"src/main.rs\"",
    "",
    "[profile.release]",
    "lto = \"thin\"",
];

#[test]
fn toml_outline_sections_and_inline_tables() {
    let src = lines(TOML_MANIFEST);
    let file = outline("demo/Cargo.toml", Language::Toml, &src);

    assert_eq!(
        qualified_names(&file),
        vec![
            "title",
            "package",
            "package.name",
            "package.version",
            "package.keywords",
            "dependencies",
            "dependencies.serde",
            "dependencies.serde.version",
            "dependencies.serde.features",
            "dependencies.tokio",
            "bin",
            "bin.name",
            "bin.path",
            "profile.release",
            "profile.release.lto",
        ],
    );

    let package = item(&file, "package");
    assert_eq!(package.signature, "[package]");
    assert_eq!((package.start, package.end), (3, 6));

    let keywords = item(&file, "package.keywords");
    assert_eq!(keywords.signature, "keywords = [\"a\", \"b\"]");
    assert_eq!((keywords.start, keywords.end), (6, 6));

    let dependencies = item(&file, "dependencies");
    assert_eq!((dependencies.start, dependencies.end), (8, 10));

    let serde = item(&file, "dependencies.serde");
    assert_eq!(serde.signature, "serde = { version = \"1.0\", features = [\"derive\"] }");
    // An inline table exposes its own keys as children.
    assert_eq!(
        file.items
            .iter()
            .filter(|entry| entry.parent.as_deref() == Some("dependencies.serde"))
            .map(|entry| entry.signature.as_str())
            .collect::<Vec<_>>(),
        vec!["version = \"1.0\"", "features = [\"derive\"]"],
    );

    let bin = item(&file, "bin");
    assert_eq!(bin.signature, "[[bin]]");
    assert_eq!((bin.start, bin.end), (12, 14));

    let profile = item(&file, "profile.release");
    assert_eq!(profile.signature, "[profile.release]");
    assert_eq!((profile.start, profile.end), (16, 17));

    let lto = item(&file, "profile.release.lto");
    assert_eq!(lto.signature, "lto = \"thin\"");
}

#[test]
fn toml_real_cargo_manifest_outline_and_symbol() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let source = std::fs::read_to_string(&manifest).expect("read Cargo.toml");
    let file = outline_source(
        &manifest.to_string_lossy(),
        Language::Toml,
        &source,
        &OutlineOptions::default(),
    )
    .expect("outline Cargo.toml");

    let name = item(&file, "package.name");
    assert_eq!(name.signature, "name = \"ptc-kit\"");

    let dependencies = item(&file, "dependencies");
    let tree_sitter = item(&file, "dependencies.tree-sitter");
    // The table span must cover its whole body, not just the header line.
    assert_eq!(dependencies.end, tree_sitter.end);
    assert!(dependencies.start < dependencies.end);

    assert_eq!(tree_sitter.signature, r#"tree-sitter = "0.27""#);
}

#[test]
fn toml_workspace_release_profile_outline() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let file = ptc_kit::outline_file(&manifest, &OutlineOptions::default())
        .expect("outline workspace Cargo.toml");

    assert_eq!(item(&file, "profile.release").signature, "[profile.release]");
    assert_eq!(item(&file, "profile.release.lto").signature, r#"lto = "thin""#);
    assert_eq!(
        item(&file, "profile.release.codegen-units").signature,
        "codegen-units = 16",
    );
}

const JSON_PACKAGE: &[&str] = &[
    "{",
    "  \"name\": \"demo\",",
    "  \"version\": \"1.0.0\",",
    "  \"scripts\": {",
    "    \"build\": \"tsc -p .\",",
    "    \"test\": \"node test.js\"",
    "  },",
    "  \"plugins\": [",
    "    { \"id\": \"p1\", \"enabled\": true },",
    "    { \"name\": \"p2\", \"level\": 2 },",
    "    { \"anon\": \"x\" }",
    "  ],",
    "  \"nums\": [1, 2, 3],",
    "  \"empty\": {}",
    "}",
];

#[test]
fn json_outline_nested_objects_and_labelled_array_entries() {
    let src = lines(JSON_PACKAGE);
    let file = outline("demo/package.json", Language::Json, &src);

    assert_eq!(
        qualified_names(&file),
        vec![
            "name",
            "version",
            "scripts",
            "scripts.build",
            "scripts.test",
            "plugins",
            "plugins.p1",
            "plugins.p1.enabled",
            "plugins.p2",
            "plugins.p2.level",
            "plugins.anon",
            "nums",
            "empty",
        ],
    );

    let name = item(&file, "name");
    assert_eq!(name.signature, "\"name\": \"demo\"");

    let scripts = item(&file, "scripts");
    assert_eq!(scripts.signature, "\"scripts\": {");
    assert_eq!((scripts.start, scripts.end), (4, 7));

    let plugins = item(&file, "plugins");
    assert_eq!(plugins.signature, "\"plugins\": [");
    assert_eq!((plugins.start, plugins.end), (8, 12));

    let p1 = item(&file, "plugins.p1");
    assert_eq!(p1.signature, "\"id\": \"p1\"");
    assert_eq!((p1.start, p1.end), (9, 9));

    let p2 = item(&file, "plugins.p2");
    assert_eq!(p2.signature, "\"name\": \"p2\"");

    // Objects without an id/name label contribute their keys directly.
    assert_eq!(item(&file, "plugins.anon").signature, "\"anon\": \"x\"");

    let nums = item(&file, "nums");
    assert_eq!(nums.signature, "\"nums\": [");
    assert_eq!(nums.start, nums.end);

    let empty = item(&file, "empty");
    assert_eq!(empty.signature, "\"empty\": {");

    assert_eq!(item(&file, "scripts.build").start, 5);
}

const YAML_TOP_LEVEL_SEQUENCE: &[&str] = &[
    "# machine-wide patch layer",
    "- id: permission",
    "  config:",
    "    presets:",
    "      strict:",
    "        sandbox: read-only",
    "- id: agent-loop",
    "  config:",
    "    maxParallelToolCalls: 128",
    "- name: unnamed-style",
    "  value: 1",
];

#[test]
fn yaml_top_level_sequence_entries_are_labelled() {
    let src = lines(YAML_TOP_LEVEL_SEQUENCE);
    let file = outline("cordis.patch.yml", Language::Yaml, &src);

    assert_eq!(
        qualified_names(&file),
        vec![
            "permission",
            "permission.config",
            "permission.config.presets",
            "permission.config.presets.strict",
            "permission.config.presets.strict.sandbox",
            "agent-loop",
            "agent-loop.config",
            "agent-loop.config.maxParallelToolCalls",
            "unnamed-style",
            "unnamed-style.value",
        ],
    );

    let permission = item(&file, "permission");
    assert_eq!(permission.signature, "- id: permission");
    assert_eq!(permission.depth, 0);
    assert_eq!((permission.start, permission.end), (2, 6));

    let sandbox = item(&file, "permission.config.presets.strict.sandbox");
    assert_eq!(sandbox.signature, "sandbox: read-only");
    assert_eq!((sandbox.start, sandbox.end), (6, 6));

    let config = item(&file, "agent-loop.config");
    assert_eq!(config.signature, "config:");
    assert_eq!((config.start, config.end), (8, 9));

    let loop_item = item(&file, "agent-loop");
    assert_eq!((loop_item.start, loop_item.end), (7, 9));
    assert!(loop_item.parent.is_none());
}
