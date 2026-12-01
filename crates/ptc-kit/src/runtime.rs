//! Dynamic loader for Helix tree-sitter `.so`/`.dylib` grammars.
//!
//! Discovery order (works even when `$HOME` is unset inside sandboxed environments):
//! 1. `$PTC_KIT_GRAMMARS` (grammars dir or parent runtime dir containing `grammars/`)
//! 2. `$HELIX_RUNTIME/grammars`
//! 3. Standard macOS/Linux Helix runtime locations (Homebrew `opt/helix/libexec`, `/usr/local`, `/usr/share`, `/usr/lib`)
//! 4. `$HOME/.config/helix/runtime/grammars` and `$HOME/.local/share/helix/runtime/grammars`
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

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
}

impl GrammarId {
    pub const ALL: [GrammarId; 53] = [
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
    ];

    /// `(library_file_stem, exported_c_symbol_name)`.
    pub const fn lib_and_symbol(self) -> (&'static str, &'static str) {
        match self {
            Self::Rust => ("rust", "tree_sitter_rust"),
            Self::Python => ("python", "tree_sitter_python"),
            Self::TypeScript => ("typescript", "tree_sitter_typescript"),
            Self::Tsx => ("tsx", "tree_sitter_tsx"),
            Self::JavaScript => ("javascript", "tree_sitter_javascript"),
            Self::Go => ("go", "tree_sitter_go"),
            Self::C => ("c", "tree_sitter_c"),
            Self::Cpp => ("cpp", "tree_sitter_cpp"),
            Self::CSharp => ("c-sharp", "tree_sitter_c_sharp"),
            Self::Java => ("java", "tree_sitter_java"),
            Self::Swift => ("swift", "tree_sitter_swift"),
            Self::Yaml => ("yaml", "tree_sitter_yaml"),
            Self::Toml => ("toml", "tree_sitter_toml"),
            Self::Json => ("json", "tree_sitter_json"),
            Self::Typst => ("typst", "tree_sitter_typst"),
            Self::Bash => ("bash", "tree_sitter_bash"),
            Self::Just => ("just", "tree_sitter_just"),
            Self::Make => ("make", "tree_sitter_make"),
            Self::Dockerfile => ("dockerfile", "tree_sitter_dockerfile"),
            Self::CMake => ("cmake", "tree_sitter_cmake"),
            Self::Sql => ("sql", "tree_sitter_sql"),
            Self::Proto => ("proto", "tree_sitter_proto"),
            Self::Graphql => ("graphql", "tree_sitter_graphql"),
            Self::Latex => ("latex", "tree_sitter_latex"),
            Self::Bibtex => ("bibtex", "tree_sitter_bibtex"),
            Self::Html => ("html", "tree_sitter_html"),
            Self::Xml => ("xml", "tree_sitter_xml"),
            Self::Css => ("css", "tree_sitter_css"),
            Self::Scss => ("scss", "tree_sitter_scss"),
            Self::Vue => ("vue", "tree_sitter_vue"),
            Self::Svelte => ("svelte", "tree_sitter_svelte"),
            Self::Astro => ("astro", "tree_sitter_astro"),
            Self::Hcl => ("hcl", "tree_sitter_hcl"),
            Self::Nix => ("nix", "tree_sitter_nix"),
            Self::Ini => ("ini", "tree_sitter_ini"),
            Self::Kdl => ("kdl", "tree_sitter_kdl"),
            Self::Json5 => ("json5", "tree_sitter_json5"),
            Self::Ron => ("ron", "tree_sitter_ron"),
            Self::Kotlin => ("kotlin", "tree_sitter_kotlin"),
            Self::Scala => ("scala", "tree_sitter_scala"),
            Self::Ruby => ("ruby", "tree_sitter_ruby"),
            Self::Php => ("php", "tree_sitter_php"),
            Self::Lua => ("lua", "tree_sitter_lua"),
            Self::Dart => ("dart", "tree_sitter_dart"),
            Self::Elixir => ("elixir", "tree_sitter_elixir"),
            Self::Haskell => ("haskell", "tree_sitter_haskell"),
            Self::Ocaml => ("ocaml", "tree_sitter_ocaml"),
            Self::OcamlInterface => ("ocaml-interface", "tree_sitter_ocaml_interface"),
            Self::Zig => ("zig", "tree_sitter_zig"),
            Self::Julia => ("julia", "tree_sitter_julia"),
            Self::R => ("r", "tree_sitter_r"),
            Self::Wgsl => ("wgsl", "tree_sitter_wgsl"),
            Self::Glsl => ("glsl", "tree_sitter_glsl"),
        }
    }
}

struct LoadedGrammar {
    // Keep shared library mapped while any `tree_sitter::Language` references its symbols.
    _lib: libloading::Library,
    language: tree_sitter::Language,
}

pub struct GrammarLoader {
    grammars_dir: PathBuf,
    cache: RwLock<HashMap<GrammarId, Arc<LoadedGrammar>>>,
    failures: RwLock<HashMap<GrammarId, String>>,
}

impl GrammarLoader {
    pub fn new(grammars_dir: PathBuf) -> Self {
        Self {
            grammars_dir,
            cache: RwLock::new(HashMap::new()),
            failures: RwLock::new(HashMap::new()),
        }
    }

    pub fn grammars_dir(&self) -> &Path {
        &self.grammars_dir
    }

    pub fn discover_grammars_dir() -> Result<PathBuf, String> {
        let mut candidates: Vec<PathBuf> = Vec::new();

        if let Ok(custom) = std::env::var("PTC_KIT_GRAMMARS") {
            let p = PathBuf::from(custom);
            candidates.push(p.join("grammars"));
            candidates.push(p);
        }
        if let Ok(helix) = std::env::var("HELIX_RUNTIME") {
            candidates.push(PathBuf::from(helix).join("grammars"));
        }
        candidates.push(PathBuf::from("/usr/local/bin/runtime/grammars"));
        candidates.push(PathBuf::from("/opt/homebrew/opt/helix/libexec/runtime/grammars"));
        candidates.push(PathBuf::from("/usr/local/opt/helix/libexec/runtime/grammars"));
        candidates.push(PathBuf::from("/opt/homebrew/share/helix/runtime/grammars"));
        candidates.push(PathBuf::from("/usr/local/share/helix/runtime/grammars"));
        candidates.push(PathBuf::from("/usr/share/helix/runtime/grammars"));
        candidates.push(PathBuf::from("/usr/lib/helix/runtime/grammars"));
        if let Ok(home) = std::env::var("HOME") {
            candidates.push(PathBuf::from(&home).join(".config/helix/runtime/grammars"));
            candidates.push(PathBuf::from(home).join(".local/share/helix/runtime/grammars"));
        }

        for dir in &candidates {
            if dir.is_dir() {
                return Ok(dir.clone());
            }
        }

        Err(format!(
            "could not locate tree-sitter grammars directory (checked: {})",
            candidates
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }

    pub fn get(&self, id: GrammarId) -> Result<tree_sitter::Language, String> {
        if let Some(err) = self
            .failures
            .read()
            .map_err(|e| e.to_string())?
            .get(&id)
        {
            return Err(err.clone());
        }
        if let Some(loaded) = self.cache.read().map_err(|e| e.to_string())?.get(&id) {
            return Ok(loaded.language.clone());
        }

        let mut cache = self.cache.write().map_err(|e| e.to_string())?;
        if let Some(loaded) = cache.get(&id) {
            return Ok(loaded.language.clone());
        }
        let mut failures = self.failures.write().map_err(|e| e.to_string())?;
        if let Some(err) = failures.get(&id) {
            return Err(err.clone());
        }

        match self.load_grammar(id) {
            Ok(loaded) => {
                let lang = loaded.language.clone();
                cache.insert(id, Arc::new(loaded));
                Ok(lang)
            }
            Err(err) => {
                failures.insert(id, err.clone());
                Err(err)
            }
        }
    }

    fn load_grammar(&self, id: GrammarId) -> Result<LoadedGrammar, String> {
        let (stem, symbol) = id.lib_and_symbol();
        let so_path = self.grammars_dir.join(format!("{stem}.so"));
        let dylib_path = self.grammars_dir.join(format!("{stem}.dylib"));
        let lib_path = if so_path.exists() {
            so_path
        } else if dylib_path.exists() {
            dylib_path
        } else {
            return Err(format!(
                "grammar library for {stem} not found in {}",
                self.grammars_dir.display()
            ));
        };

        // SAFETY: Loading a compiled tree-sitter grammar shared library from the trusted
        // runtime grammars directory and invoking its standard zero-arg constructor symbol.
        let lib = unsafe { libloading::Library::new(&lib_path) }
            .map_err(|e| format!("failed to open {}: {e}", lib_path.display()))?;

        let language = unsafe {
            let ctor: libloading::Symbol<
                unsafe extern "C" fn() -> *const tree_sitter::ffi::TSLanguage,
            > = lib
                .get(symbol.as_bytes())
                .map_err(|e| format!("missing symbol {symbol} in {}: {e}", lib_path.display()))?;
            let ptr = ctor();
            if ptr.is_null() {
                return Err(format!("{symbol}() in {} returned null", lib_path.display()));
            }
            tree_sitter::Language::from_raw(ptr)
        };

        let abi = language.abi_version();
        if !(tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION)
            .contains(&abi)
        {
            return Err(format!(
                "grammar {stem} ABI {abi} outside supported range {}..={}",
                tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION,
                tree_sitter::LANGUAGE_VERSION
            ));
        }

        Ok(LoadedGrammar {
            _lib: lib,
            language,
        })
    }
}

static GLOBAL_LOADER: OnceLock<Result<GrammarLoader, String>> = OnceLock::new();

pub fn get_language(id: GrammarId) -> Result<tree_sitter::Language, String> {
    let loader = GLOBAL_LOADER
        .get_or_init(|| GrammarLoader::discover_grammars_dir().map(GrammarLoader::new))
        .as_ref()
        .map_err(Clone::clone)?;
    loader.get(id)
}
