//! Static tree-sitter grammar registry.
//!
//! Every grammar is compiled into the engine from the sources pinned in
//! `crates/ptc-kit-grammars/grammars.json`; there is no runtime discovery, dynamic
//! library loading, or Helix fallback. Provisioning is an explicit build-time step:
//! `node scripts/setup-grammars.mjs`.

pub use ptc_kit_grammars::GrammarId;

/// Construct the statically linked language for `id` and verify its ABI.
///
/// Grammar constructors cannot fail, so an error here means the vendored parser was
/// generated for an incompatible tree-sitter release.
pub fn get_language(id: GrammarId) -> Result<tree_sitter::Language, String> {
    let language = ptc_kit_grammars::language(id);
    let abi = language.abi_version();
    if (tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION).contains(&abi)
    {
        Ok(language)
    } else {
        Err(format!(
            "grammar {} has ABI {abi}, outside supported range {}..={}",
            id.symbol(),
            tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION,
            tree_sitter::LANGUAGE_VERSION
        ))
    }
}
