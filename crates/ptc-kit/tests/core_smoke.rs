use std::path::Path;

use ptc_kit::format::render_outline;
use ptc_kit::hash::{line_hash, split_lines};
use ptc_kit::lang::Language;
use ptc_kit::model::OutlineOptions;
use ptc_kit::runtime::{get_language, GrammarId};
use ptc_kit::{outline_file, outline_source};

#[test]
fn all_53_helix_grammars_load_and_parse() {
    for id in GrammarId::ALL {
        let lang = get_language(id).unwrap_or_else(|e| panic!("failed to load {id:?}: {e}"));
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&lang)
            .unwrap_or_else(|e| panic!("failed to set language {id:?}: {e}"));
        let tree = parser.parse("\n", None);
        assert!(tree.is_some(), "parser returned None for {id:?}");
    }
}

#[test]
fn line_hash_and_split_lines_vectors() {
    // Deterministic UTF-16 FNV-1a 3-hex vectors.
    assert_eq!(line_hash(""), "c8d");
    assert_eq!(line_hash("}"), "894");
    assert_eq!(line_hash("pub struct FileOutline {"), "9dd");
    assert_eq!(line_hash("pub fn outline_file(path: &Path) -> Result<FileOutline, OutlineError> {"), "84a");
    assert_eq!(split_lines("a\nb\n"), vec!["a", "b"]);
    assert_eq!(split_lines("a\r\nb\r\n"), vec!["a", "b"]);
    assert_eq!(split_lines(""), Vec::<&str>::new());
}

#[test]
fn rust_outline_and_file_rejection_roundtrip() {
    let src = r#"pub struct Engine {
    pub threads: usize,
}

impl Engine {
    pub fn new(threads: usize) -> Self {
        Self { threads }
    }

    fn reset(&mut self) {
        self.threads = 0;
    }
}
"#;
    let file = outline_source("src/engine.rs", Language::Rust, src, &OutlineOptions::default())
        .expect("rust outline");
    assert_eq!(file.total_lines, 13);
    let names: Vec<&str> = file.items.iter().map(|i| i.qualified_name.as_str()).collect();
    assert_eq!(names, vec!["Engine", "Engine", "Engine::new", "Engine::reset"]);
    assert_eq!(file.items[2].start, 6);
    assert_eq!(file.items[2].end, 8);
    assert!(file.items[2].public);
    assert!(!file.items[3].public);
    assert!(render_outline(&file).contains("pub fn new(threads: usize) -> Self"));

    let pub_only = outline_source(
        "src/engine.rs",
        Language::Rust,
        src,
        &OutlineOptions { public_only: true, ..Default::default() },
    )
    .expect("public only");
    let pub_names: Vec<&str> = pub_only.items.iter().map(|i| i.qualified_name.as_str()).collect();
    assert_eq!(pub_names, vec!["Engine", "Engine", "Engine::new"]);

    // Single-file contract: real file succeeds, directory is rejected
    let hash_rs = format!("{}/src/hash.rs", env!("CARGO_MANIFEST_DIR"));
    let outlined = outline_file(Path::new(&hash_rs), &OutlineOptions::default()).expect("outline hash.rs");
    assert!(outlined.items.iter().any(|i| i.name == "line_hash"));

    let src_dir = format!("{}/src", env!("CARGO_MANIFEST_DIR"));
    let dir_err = outline_file(Path::new(&src_dir), &OutlineOptions::default()).unwrap_err();
    assert!(dir_err.contains("expected a regular file"), "err: {dir_err}");
}

#[test]
fn unsupported_extension_returns_graceful_outline() {
    let license = format!("{}/LICENSE", env!("CARGO_MANIFEST_DIR"));
    let outlined = outline_file(Path::new(&license), &OutlineOptions::default())
        .expect("unsupported extension should succeed gracefully");
    assert!(outlined.unsupported);
    assert_eq!(outlined.language, "unsupported");
    assert_eq!(outlined.total_lines, 0);
    assert!(outlined.items.is_empty());
    assert_eq!(render_outline(&outlined), format!("# {license} [unsupported]\n"));
    let json = serde_json::to_string(&outlined).expect("serialize unsupported");
    assert!(json.contains("\"unsupported\":true"), "json: {json}");

    // Missing file still errors
    let missing = format!("{}/does-not-exist-file", env!("CARGO_MANIFEST_DIR"));
    assert!(outline_file(Path::new(&missing), &OutlineOptions::default()).is_err());
}

#[test]
fn filename_and_extension_detection_covers_new_formats() {
    assert_eq!(Language::from_path(Path::new("justfile")), Some(Language::Just));
    assert_eq!(Language::from_path(Path::new("Justfile")), Some(Language::Just));
    assert_eq!(Language::from_path(Path::new("ci.just")), Some(Language::Just));
    assert_eq!(Language::from_path(Path::new("Makefile")), Some(Language::Make));
    assert_eq!(Language::from_path(Path::new("GNUmakefile")), Some(Language::Make));
    assert_eq!(Language::from_path(Path::new("rules.mk")), Some(Language::Make));
    assert_eq!(Language::from_path(Path::new("Dockerfile")), Some(Language::Dockerfile));
    assert_eq!(Language::from_path(Path::new("Dockerfile.prod")), Some(Language::Dockerfile));
    assert_eq!(Language::from_path(Path::new("app.dockerfile")), Some(Language::Dockerfile));
    assert_eq!(Language::from_path(Path::new("CMakeLists.txt")), Some(Language::CMake));
    assert_eq!(Language::from_path(Path::new("Rakefile")), Some(Language::Ruby));
    assert_eq!(Language::from_path(Path::new("Gemfile")), Some(Language::Ruby));
    assert_eq!(Language::from_path(Path::new("kernel.cu")), Some(Language::Cpp));
    assert_eq!(Language::from_path(Path::new("kernel.cuh")), Some(Language::Cpp));
    assert_eq!(Language::from_path(Path::new("analysis.R")), Some(Language::R));
    assert_eq!(Language::from_path(Path::new("types.mli")), Some(Language::OcamlInterface));
}
