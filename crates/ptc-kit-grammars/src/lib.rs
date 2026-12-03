//! Statically linked tree-sitter grammars for `ptc-kit`.
//!
//! Grammar sources are pinned in `grammars.json` and fetched into the Cargo cache by
//! `scripts/setup-grammars.mjs`; `build.rs` compiles them with `cc`. No grammar
//! sources, generated parsers, or network access live in this crate.

use tree_sitter::Language;

/// Stable identity of a grammar compiled into the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GrammarId {
    Rust,
    Python,
    TypeScript,
    Tsx,
    JavaScript,
    Go,
    C,
    Cpp,
    CSharp,
    Java,
    Swift,
    Yaml,
    Toml,
    Json,
    Typst,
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
    TlaPlus,
    SmtLib2,
}

impl GrammarId {
    pub const ALL: [GrammarId; 55] = [
        Self::Rust,
        Self::Python,
        Self::TypeScript,
        Self::Tsx,
        Self::JavaScript,
        Self::Go,
        Self::C,
        Self::Cpp,
        Self::CSharp,
        Self::Java,
        Self::Swift,
        Self::Yaml,
        Self::Toml,
        Self::Json,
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
        Self::TlaPlus,
        Self::SmtLib2,
    ];
}

include!(concat!(env!("OUT_DIR"), "/grammars.rs"));

/// Construct the tree-sitter language for `id`.
///
/// Constructors are statically linked from the pinned grammar sources, so this cannot
/// fail; the ABI is checked by the engine's `runtime::get_language`.
#[must_use]
pub fn language(id: GrammarId) -> Language {
    // SAFETY: every constructor is generated from a pinned `src/parser.c` compiled
    // into this crate. Generated parsers return a pointer to a static `TSLanguage`
    // that outlives the process, so neither null nor dangling is possible.
    let ptr = unsafe { id.constructor()() };
    assert!(
        !ptr.is_null(),
        "tree-sitter grammar constructor for {id:?} returned null"
    );
    unsafe { Language::from_raw(ptr) }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_grammar_constructs_and_parses() {
        for id in GrammarId::ALL {
            let language = language(id);
            let abi = language.abi_version();
            assert!(
                (tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION)
                    .contains(&abi),
                "{id:?} has unsupported ABI {abi}"
            );
            let mut parser = tree_sitter::Parser::new();
            parser
                .set_language(&language)
                .unwrap_or_else(|e| panic!("{id:?}: {e}"));
            assert!(
                parser.parse("\n", None).is_some(),
                "{id:?} produced no tree"
            );
        }
    }

    #[test]
    fn symbols_and_ids_are_unique() {
        let mut symbols = HashSet::new();
        let mut variants = HashSet::new();
        for id in GrammarId::ALL {
            assert!(
                symbols.insert(id.symbol()),
                "duplicate symbol {}",
                id.symbol()
            );
            assert!(
                variants.insert(format!("{id:?}")),
                "duplicate variant {id:?}"
            );
        }
    }
}
