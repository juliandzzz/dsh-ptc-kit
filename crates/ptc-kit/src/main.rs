use std::io::Read;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use ptc_kit::ast_grep::{self, AstGrepRequest};
use ptc_kit::diag::{self, DiagRequest};
use ptc_kit::format::render_outline;
use ptc_kit::fs_ops;
use ptc_kit::lang::Language;
use ptc_kit::model::OutlineOptions;
use ptc_kit::outline_file;
use ptc_kit::patch::{self, StageRequest};
use ptc_kit::search::{self, GlobRequest, GrepRequest};

#[derive(Parser, Debug)]
#[command(
    name = "ptc-kit",
    version,
    about = "Stateless Rust engine for DSH tool plugin: read, glob, grep, outline, patch, and diag"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Extract a structural outline with line#hash spans for a single file
    Outline(OutlineArgs),
    /// Parse compiler/test failure output into bounded diagnostics and file:line locations
    Diag(DiagArgs),
    /// Atomically verify line#hash refs and stage edits from JSON stdin
    StagePatch,
    /// Read and hash a file or line range directly from disk as JSON
    Read(ReadArgs),
    /// Discover files matching a path-relative glob (.gitignore-aware by default)
    Glob(GlobArgs),
    /// Search UTF-8 text files and emit line#hash matches in one pass
    Grep(GrepArgs),
    /// Search files by tree-sitter AST pattern with metavariable captures
    AstGrep(AstGrepArgs),
}

#[derive(Args, Debug)]
struct OutlineArgs {
    #[arg(value_name = "FILE")]
    path: Option<PathBuf>,

    #[arg(long, help = "Emit machine-readable JSON")]
    json: bool,

    #[arg(long, help = "Maximum nesting depth (0 = top-level only)")]
    depth: Option<usize>,

    #[arg(long, help = "Only include public/exported declarations")]
    public: bool,

    #[arg(long, help = "Include struct/class fields and enum variants")]
    fields: bool,

    #[arg(long, help = "List supported languages and exit")]
    langs: bool,
}

#[derive(Args, Debug)]
struct DiagArgs {
    #[arg(long, help = "Read JSON DiagRequest from stdin and emit JSON response")]
    json_stdin: bool,

    #[arg(long, help = "Emit machine-readable JSON")]
    json: bool,

    #[arg(
        long,
        default_value = "",
        help = "Original command string used to auto-infer toolchain"
    )]
    command: String,

    #[arg(
        long,
        help = "Explicit tool parser name (e.g. cargo, tsc, python, typst, generic)"
    )]
    tool: Option<String>,

    #[arg(
        long,
        default_value_t = 2400,
        help = "Maximum characters for bounded diagnostics"
    )]
    max_chars: usize,
}

#[derive(Args, Debug)]
struct ReadArgs {
    #[arg(value_name = "FILE")]
    path: PathBuf,

    #[arg(long, help = "Display path to use in error messages")]
    display: Option<String>,

    #[arg(long, help = "1-based inclusive start line")]
    start: Option<usize>,

    #[arg(long, help = "1-based inclusive end line")]
    end: Option<usize>,
}

#[derive(Args, Debug)]
struct GlobArgs {
    #[arg(long, help = "Read JSON GlobRequest from stdin")]
    json_stdin: bool,

    #[arg(value_name = "PATTERN")]
    pattern: Option<String>,

    #[arg(long, help = "Directory to search in (default .)")]
    path: Option<String>,

    #[arg(long, help = "Include gitignored and hidden files")]
    ignored: bool,

    #[arg(long, help = "Follow symbolic links when traversing directories")]
    follow_links: bool,

    #[arg(
        long,
        default_value_t = 2000,
        help = "Maximum paths to return (0 = unlimited)"
    )]
    max_results: usize,
}

#[derive(Args, Debug)]
struct GrepArgs {
    #[arg(long, help = "Read JSON GrepRequest from stdin")]
    json_stdin: bool,

    #[arg(value_name = "PATTERN")]
    pattern: Option<String>,

    #[arg(long, help = "File or directory to search in (default .)")]
    path: Option<String>,

    #[arg(long, help = "Glob filter matched relative to path")]
    include: Option<String>,

    #[arg(long, help = "Treat pattern as a literal string instead of regex")]
    literal: bool,

    #[arg(long, help = "Case-insensitive matching")]
    ignore_case: bool,

    #[arg(long, help = "Include gitignored and hidden files")]
    ignored: bool,

    #[arg(long, help = "Follow symbolic links when traversing directories")]
    follow_links: bool,

    #[arg(
        long,
        default_value_t = 500,
        help = "Maximum matches to return (0 = unlimited)"
    )]
    max_matches: usize,
}

#[derive(Args, Debug)]
struct AstGrepArgs {
    /// AST pattern with optional $VAR / $$$ARGS metavariables (omit with --json-stdin)
    pattern: Option<String>,
    /// File or directory to search (default ".")
    #[arg(default_value = ".")]
    path: String,
    /// Language code or name (auto-inferred per file when omitted)
    #[arg(long)]
    lang: Option<String>,
    /// Path-relative glob filter
    #[arg(long)]
    include: Option<String>,
    /// Optional AST node kind selector for fragment patterns
    #[arg(long)]
    selector: Option<String>,
    /// Match strictness: cst, smart, ast, relaxed, signature, template
    #[arg(long)]
    strictness: Option<String>,
    /// Include gitignored and hidden files
    #[arg(long)]
    ignored: bool,
    /// Follow symbolic links
    #[arg(long)]
    follow_links: bool,
    /// Maximum matches to return (0 = unlimited)
    #[arg(long, default_value_t = 200)]
    max_matches: usize,
    /// Read AstGrepRequest JSON from stdin
    #[arg(long)]
    json_stdin: bool,
}

fn main() {
    if let Err(err) = run() {
        eprintln!("ptc-kit: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Outline(args) => run_outline(args),
        Commands::Diag(args) => run_diag(args),
        Commands::StagePatch => run_stage_patch(),
        Commands::Read(args) => run_read(args),
        Commands::Glob(args) => run_glob(args),
        Commands::Grep(args) => run_grep(args),
        Commands::AstGrep(args) => run_ast_grep(args),
    }
}

fn run_outline(args: OutlineArgs) -> Result<(), String> {
    if args.langs {
        for lang in Language::ALL {
            println!("{}", lang.code());
        }
        return Ok(());
    }
    let path = args.path.ok_or_else(|| "missing FILE path".to_string())?;
    let opts = OutlineOptions {
        max_depth: args.depth,
        public_only: args.public,
        include_fields: args.fields,
    };
    let file = outline_file(&path, &opts)?;
    if args.json {
        let out = serde_json::to_string(&file).map_err(|e| e.to_string())?;
        println!("{out}");
    } else {
        print!("{}", render_outline(&file));
    }
    Ok(())
}

fn read_stdin_string() -> Result<String, String> {
    let mut buf = String::new();
    std::io::stdin()
        .read_to_string(&mut buf)
        .map_err(|e| format!("failed to read stdin: {e}"))?;
    Ok(buf)
}

fn run_diag(args: DiagArgs) -> Result<(), String> {
    let input = read_stdin_string()?;
    let req = if args.json_stdin {
        serde_json::from_str::<DiagRequest>(&input)
            .map_err(|e| format!("invalid diag JSON request: {e}"))?
    } else {
        DiagRequest {
            text: input,
            command: args.command,
            tool: args.tool,
            max_chars: args.max_chars,
            skip_diagnostics: false,
        }
    };
    let resp = diag::analyze(&req);
    if args.json || args.json_stdin {
        let out = serde_json::to_string(&resp).map_err(|e| e.to_string())?;
        println!("{out}");
    } else {
        if !resp.diagnostics.is_empty() {
            println!("{}", resp.diagnostics);
        }
        if !resp.locations.is_empty() {
            println!("--- locations ---");
            for loc in &resp.locations {
                match loc.col {
                    Some(c) => println!("{}:{}:{}", loc.path, loc.line, c),
                    None => println!("{}:{}", loc.path, loc.line),
                }
            }
        }
    }
    Ok(())
}

fn run_stage_patch() -> Result<(), String> {
    let input = read_stdin_string()?;
    let req = serde_json::from_str::<StageRequest>(&input)
        .map_err(|e| format!("invalid stage-patch JSON request: {e}"))?;
    let resp = patch::stage_patch(&req);
    let out = serde_json::to_string(&resp).map_err(|e| e.to_string())?;
    println!("{out}");
    Ok(())
}

fn run_read(args: ReadArgs) -> Result<(), String> {
    let display = args
        .display
        .unwrap_or_else(|| args.path.to_string_lossy().into_owned());
    let resp = fs_ops::read_file_range(&args.path, &display, args.start, args.end);
    let out = serde_json::to_string(&resp).map_err(|e| e.to_string())?;
    println!("{out}");
    Ok(())
}

fn run_glob(args: GlobArgs) -> Result<(), String> {
    let req = if args.json_stdin {
        let input = read_stdin_string()?;
        serde_json::from_str::<GlobRequest>(&input)
            .map_err(|e| format!("invalid glob JSON request: {e}"))?
    } else {
        let pattern = args.pattern.ok_or_else(|| "missing PATTERN".to_string())?;
        GlobRequest {
            pattern,
            path: args.path,
            ignored: args.ignored,
            follow_links: args.follow_links,
            max_results: args.max_results,
        }
    };
    let resp = search::glob_files(&req);
    let out = serde_json::to_string(&resp).map_err(|e| e.to_string())?;
    println!("{out}");
    Ok(())
}

fn run_grep(args: GrepArgs) -> Result<(), String> {
    let req = if args.json_stdin {
        let input = read_stdin_string()?;
        serde_json::from_str::<GrepRequest>(&input)
            .map_err(|e| format!("invalid grep JSON request: {e}"))?
    } else {
        let pattern = args.pattern.ok_or_else(|| "missing PATTERN".to_string())?;
        GrepRequest {
            pattern,
            path: args.path,
            include: args.include,
            literal: args.literal,
            ignore_case: args.ignore_case,
            ignored: args.ignored,
            follow_links: args.follow_links,
            max_matches: args.max_matches,
            max_file_bytes: 8 * 1024 * 1024,
        }
    };
    let resp = search::grep_lines(&req);
    let out = serde_json::to_string(&resp).map_err(|e| e.to_string())?;
    println!("{out}");
    Ok(())
}

fn run_ast_grep(args: AstGrepArgs) -> Result<(), String> {
    let req = if args.json_stdin {
        let input = read_stdin_string()?;
        serde_json::from_str::<AstGrepRequest>(&input)
            .map_err(|e| format!("invalid ast-grep JSON request: {e}"))?
    } else {
        let pattern = args.pattern.ok_or_else(|| "missing PATTERN".to_string())?;
        AstGrepRequest {
            pattern,
            path: args.path,
            lang: args.lang,
            include: args.include,
            selector: args.selector,
            strictness: args.strictness,
            ignored: args.ignored,
            follow_links: args.follow_links,
            max_matches: args.max_matches,
            max_file_bytes: 8 * 1024 * 1024,
        }
    };
    let resp = ast_grep::ast_grep(&req);
    let out = serde_json::to_string(&resp).map_err(|e| e.to_string())?;
    println!("{out}");
    Ok(())
}
