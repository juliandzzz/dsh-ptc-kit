//! Outline coverage for build, task-runner, and shell files: Bash, Just, Make, Dockerfile, CMake.

use ptc_kit::format::render_outline;
use ptc_kit::lang::Language;
use ptc_kit::model::{FileOutline, NodeKind, OutlineItem, OutlineOptions};
use ptc_kit::outline_source;

fn lines(parts: &[&str]) -> String {
    let mut text = parts.join("\n");
    text.push('\n');
    text
}

fn outline(name: &str, lang: Language, parts: &[&str]) -> FileOutline {
    outline_source(name, lang, &lines(parts), &OutlineOptions::default()).expect("outline")
}

fn qualified_names(file: &FileOutline) -> Vec<&str> {
    file.items
        .iter()
        .map(|item| item.qualified_name.as_str())
        .collect()
}

fn names(file: &FileOutline) -> Vec<&str> {
    file.items.iter().map(|item| item.name.as_str()).collect()
}

fn item<'a>(file: &'a FileOutline, qualified: &str) -> &'a OutlineItem {
    file.items
        .iter()
        .find(|item| item.qualified_name == qualified)
        .unwrap_or_else(|| panic!("missing {qualified} in {:?}", qualified_names(file)))
}

fn span(item: &OutlineItem) -> (usize, usize) {
    (item.start, item.end)
}

const BASH_SCRIPT: &[&str] = &[
    "#!/usr/bin/env bash",
    "set -euo pipefail",
    "# shellcheck shell=bash",
    "",
    "# Deployment environment.",
    r#"export APP_ENV="production""#,
    "readonly MAX_RETRIES=3",
    r##"declare -A COLORS=( [red]="#ff0000" )"##,
    r#"cache_dir="/tmp""#,
    r#"PATH_EXTRA="$PATH:/opt/bin""#,
    "escaped=1",
    "",
    "# Greet a user by name.",
    "greet() {",
    r#"  local name="$1""#,
    r#"  echo "Hello $name""#,
    "}",
    "",
    "function deploy {",
    r#"  local target="$1""#,
    "  # Publish the target artifact.",
    "  publish() {",
    r#"    echo "publish $target""#,
    "  }",
    "  publish",
    "}",
    "",
    "# Internal guard, called from the entrypoint.",
    "function _internal() { :; }",
    "",
    r#"FOO=1 # trailing note on this declaration"#,
    "BAR=2",
    "",
    "if true; then",
    "  conditional_fn() { :; }",
    "fi",
];

#[test]
fn bash_functions_constants_and_comment_spans() {
    let file = outline("scripts/deploy.sh", Language::Bash, BASH_SCRIPT);
    assert_eq!(file.language, "bash");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        qualified_names(&file),
        vec![
            "APP_ENV",
            "MAX_RETRIES",
            "COLORS",
            "PATH_EXTRA",
            "greet",
            "deploy",
            "deploy.publish",
            "_internal",
            "FOO",
            "BAR",
        ],
    );
    // Local/loop assignments and function definitions nested in an if stay out of the top level.
    assert!(!names(&file).contains(&"cache_dir"));
    assert!(!names(&file).contains(&"escaped"));
    assert!(!names(&file).contains(&"conditional_fn"));
    assert!(!names(&file).contains(&"name"));
    assert!(!names(&file).contains(&"target"));

    let app_env = item(&file, "APP_ENV");
    assert_eq!(app_env.kind, NodeKind::Const);
    assert_eq!(span(app_env), (5, 6)); // includes the leading "# Deployment environment."
    assert_eq!(app_env.signature, r#"export APP_ENV="production""#);
    assert!(app_env.public);

    let max_retries = item(&file, "MAX_RETRIES");
    assert_eq!(max_retries.kind, NodeKind::Const);
    assert_eq!(max_retries.signature, "readonly MAX_RETRIES=3");
    assert_eq!(span(max_retries), (7, 7));

    let colors = item(&file, "COLORS");
    assert_eq!(colors.kind, NodeKind::Const);
    assert_eq!(
        colors.signature,
        r##"declare -A COLORS=( [red]="#ff0000" )"##
    );
    assert_eq!(span(colors), (8, 8));

    let path_extra = item(&file, "PATH_EXTRA");
    assert_eq!(path_extra.kind, NodeKind::Const);
    assert_eq!(path_extra.signature, r#"PATH_EXTRA="$PATH:/opt/bin""#);

    let greet = item(&file, "greet");
    assert_eq!(greet.kind, NodeKind::Fn);
    assert_eq!(greet.signature, "greet()");
    assert_eq!(span(greet), (13, 17));
    assert!(greet.public);
    // Top-level functions have no children.
    assert!(
        !file
            .items
            .iter()
            .any(|item| item.parent.as_deref() == Some("greet"))
    );

    let deploy = item(&file, "deploy");
    assert_eq!(deploy.kind, NodeKind::Fn);
    assert_eq!(deploy.signature, "function deploy");
    assert_eq!(span(deploy), (19, 26));

    let publish = item(&file, "deploy.publish");
    assert_eq!(publish.kind, NodeKind::Fn);
    assert_eq!(publish.parent.as_deref(), Some("deploy"));
    assert_eq!(publish.depth, 1);
    assert_eq!(publish.signature, "publish()");
    assert_eq!(span(publish), (21, 24)); // includes the nested helper's doc comment

    let internal = item(&file, "_internal");
    assert_eq!(internal.kind, NodeKind::Fn);
    assert_eq!(internal.signature, "function _internal()");
    assert_eq!(span(internal), (28, 29));
    // Bash has no visibility syntax, so even underscore-prefixed functions are public.
    assert!(internal.public);

    // A trailing comment on a declaration must not be attached to the next one.
    let foo = item(&file, "FOO");
    assert_eq!(span(foo), (31, 31));
    assert_eq!(foo.signature, "FOO=1");
    let bar = item(&file, "BAR");
    assert_eq!(span(bar), (32, 32));
    assert_eq!(bar.signature, "BAR=2");
}

const JUSTFILE: &[&str] = &[
    "# Justfile banner, detached by a blank line.",
    "",
    r#"set shell := ["bash", "-uc"]"#,
    r#"export RUST_LOG := "info""#,
    r#"version := "1.2.3""#,
    "",
    "alias b := build",
    "alias t := test",
    "",
    "mod utils",
    "",
    "# Run the default recipe.",
    "[private]",
    "_default:",
    "    @just --list",
    "",
    "# Build the project.",
    "[group('build')]",
    r#"build target="release":"#,
    "    cargo build --profile {{target}}",
    "",
    r#"[doc("Run tests")]"#,
    r#"[confirm("Run the full suite?")]"#,
    "test *args: build _lint",
    "    cargo test {{args}}",
    "",
    "# Lint sources.",
    "[private]",
    "lint:",
    "    cargo clippy",
    "",
    "_clean:",
    "    rm -rf target",
];

#[test]
fn just_recipes_attributes_and_settings() {
    let file = outline("justfile", Language::Just, JUSTFILE);
    assert_eq!(file.language, "just");
    assert_eq!(file.error_count, 0);

    assert_eq!(
        qualified_names(&file),
        vec![
            "shell", "RUST_LOG", "version", "b", "t", "utils", "_default", "build", "test", "lint",
            "_clean",
        ],
    );

    let shell = item(&file, "shell");
    assert_eq!(shell.kind, NodeKind::Const);
    assert_eq!(shell.signature, r#"set shell := ["bash", "-uc"]"#);
    assert_eq!(span(shell), (3, 3));

    let rust_log = item(&file, "RUST_LOG");
    assert_eq!(rust_log.kind, NodeKind::Const);
    assert_eq!(rust_log.signature, r#"export RUST_LOG := "info""#);

    let alias = item(&file, "b");
    assert_eq!(alias.kind, NodeKind::Const);
    assert_eq!(alias.signature, "alias b := build");
    assert_eq!(item(&file, "t").signature, "alias t := test");

    let utils = item(&file, "utils");
    assert_eq!(utils.kind, NodeKind::Module);
    assert_eq!(utils.signature, "mod utils");
    assert_eq!(span(utils), (10, 10));

    let default = item(&file, "_default");
    assert_eq!(default.kind, NodeKind::Fn);
    assert!(!default.public); // underscore prefix hides it from --list
    assert_eq!(default.signature, "_default");
    assert_eq!(span(default), (12, 15)); // includes the doc comment above [private]

    let build = item(&file, "build");
    assert_eq!(build.kind, NodeKind::Fn);
    assert!(build.public);
    assert_eq!(build.signature, r#"build target="release""#);
    assert_eq!(span(build), (17, 20));

    let test = item(&file, "test");
    assert_eq!(test.kind, NodeKind::Fn);
    assert!(test.public);
    // Params and dependencies both stay in the signature.
    assert_eq!(test.signature, "test *args: build _lint");
    assert_eq!(span(test), (22, 25));

    let lint = item(&file, "lint");
    assert_eq!(lint.kind, NodeKind::Fn);
    assert!(!lint.public); // private attribute
    assert_eq!(lint.signature, "lint");
    assert_eq!(span(lint), (27, 30));

    let clean = item(&file, "_clean");
    assert_eq!(clean.kind, NodeKind::Fn);
    assert!(!clean.public);
    assert_eq!(span(clean), (32, 33));

    // A blank line after the banner comment keeps it out of the first declaration.
    assert!(file.items.iter().all(|item| item.start != 1));
}

const MAKEFILE: &[&str] = &[
    "# Compiler flags.",
    "CC := clang",
    "CFLAGS ?= -O2 -Wall # optimization flags",
    "LDFLAGS += -lm",
    "export BUILD_DIR := build",
    "override VERBOSE := 1",
    "define HEADER",
    "/* generated */",
    "endef",
    "",
    ".PHONY: all clean",
    "",
    "all: build test",
    "",
    "# Compile the binary.",
    "build: main.o util.o",
    "\t$(CC) $(CFLAGS) -o app main.o util.o",
    "",
    "%.o: %.c",
    "\t$(CC) $(CFLAGS) -c $< -o $@",
    "",
    "test: build | build_dir",
    "\t./app --test",
    "",
    "clean:",
    "\trm -rf app *.o",
    "",
    "main.o: VAR = local",
    "",
    "ifeq ($(VERBOSE),1)",
    "DEBUG := 1",
    "endif",
];

#[test]
fn make_targets_variables_and_phony() {
    let file = outline("Makefile", Language::Make, MAKEFILE);
    assert_eq!(file.language, "make");
    assert_eq!(file.error_count, 0);

    assert_eq!(
        qualified_names(&file),
        vec![
            "CC",
            "CFLAGS",
            "LDFLAGS",
            "BUILD_DIR",
            "VERBOSE",
            "HEADER",
            "all",
            "build",
            "%.o",
            "test",
            "clean",
            "DEBUG",
        ],
    );

    let cc = item(&file, "CC");
    assert_eq!(cc.kind, NodeKind::Const);
    assert_eq!(cc.signature, "CC := clang");
    assert_eq!(span(cc), (1, 2)); // includes the leading comment

    let cflags = item(&file, "CFLAGS");
    assert_eq!(cflags.kind, NodeKind::Const);
    assert_eq!(cflags.signature, "CFLAGS ?= -O2 -Wall # optimization flags");
    assert_eq!(span(cflags), (3, 3));

    let ldflags = item(&file, "LDFLAGS");
    assert_eq!(ldflags.signature, "LDFLAGS += -lm");

    let build_dir = item(&file, "BUILD_DIR");
    assert_eq!(build_dir.signature, "export BUILD_DIR := build");
    assert_eq!(span(build_dir), (5, 5));

    let verbose = item(&file, "VERBOSE");
    assert_eq!(verbose.signature, "override VERBOSE := 1");

    let header = item(&file, "HEADER");
    assert_eq!(header.kind, NodeKind::Const);
    assert_eq!(header.signature, "define HEADER");
    assert_eq!(span(header), (7, 9));

    // .PHONY only marks other targets, so it is not emitted as a target of its own.
    assert!(!names(&file).contains(&".PHONY"));

    let all = item(&file, "all");
    assert_eq!(all.kind, NodeKind::Fn);
    assert_eq!(all.signature, "all: build test");
    assert_eq!(span(all), (13, 13));

    let build = item(&file, "build");
    assert_eq!(build.kind, NodeKind::Fn);
    assert_eq!(build.signature, "build: main.o util.o");
    assert_eq!(span(build), (15, 17)); // includes the leading comment, stops at the recipe

    let pattern = item(&file, "%.o");
    assert_eq!(pattern.kind, NodeKind::Fn);
    assert_eq!(pattern.signature, "%.o: %.c");
    assert_eq!(span(pattern), (19, 20));

    let test = item(&file, "test");
    assert_eq!(test.signature, "test: build | build_dir");
    assert_eq!(span(test), (22, 23));

    let clean = item(&file, "clean");
    assert_eq!(span(clean), (25, 26));

    // Target-specific variables (main.o: VAR = local) are not module-level constants.
    assert!(!names(&file).contains(&"VAR"));

    // Assignments inside ifeq blocks are still top-level configuration.
    let debug = item(&file, "DEBUG");
    assert_eq!(debug.kind, NodeKind::Const);
    assert_eq!(debug.signature, "DEBUG := 1");
    assert_eq!(span(debug), (31, 31));
}

const DOCKERFILE: &[&str] = &[
    "# syntax=docker/dockerfile:1.7",
    "",
    "ARG BASE_IMAGE=debian:bookworm-slim",
    "ARG TARGETARCH",
    "",
    "# Build stage.",
    "FROM golang:1.22 AS builder",
    "WORKDIR /src",
    "ARG TARGETOS",
    "ENV CGO_ENABLED=0",
    "COPY . .",
    "RUN go build -o /out/app ./cmd/app",
    "",
    "# Runtime stage.",
    "FROM ${BASE_IMAGE} AS runtime",
    "ENV APP_PORT=8080",
    "EXPOSE 8080",
    "COPY --from=builder /out/app /usr/local/bin/app",
    r#"ENTRYPOINT ["/usr/local/bin/app"]"#,
    r#"CMD ["--help"]"#,
];

#[test]
fn dockerfile_stages_are_headings_with_config_children() {
    let file = outline("Dockerfile", Language::Dockerfile, DOCKERFILE);
    assert_eq!(file.language, "dockerfile");
    assert_eq!(file.error_count, 0);

    assert_eq!(
        qualified_names(&file),
        vec![
            "BASE_IMAGE",
            "TARGETARCH",
            "builder",
            "builder.TARGETOS",
            "builder.CGO_ENABLED",
            "runtime",
            "runtime.APP_PORT",
            "runtime.8080",
            "runtime.ENTRYPOINT",
            "runtime.CMD",
        ],
    );

    // ARGs before the first FROM configure the build as a whole.
    let base = item(&file, "BASE_IMAGE");
    assert_eq!(base.kind, NodeKind::Const);
    assert_eq!(base.signature, "ARG BASE_IMAGE=debian:bookworm-slim");
    assert_eq!(span(base), (3, 3)); // the detached syntax banner stays out
    assert_eq!(item(&file, "TARGETARCH").signature, "ARG TARGETARCH");

    let builder = item(&file, "builder");
    assert_eq!(builder.kind, NodeKind::Heading);
    assert_eq!(builder.signature, "FROM golang:1.22 AS builder");
    assert_eq!(span(builder), (6, 12)); // comment through the last instruction, before stage 2
    assert!(builder.public);

    let targetos = item(&file, "builder.TARGETOS");
    assert_eq!(targetos.kind, NodeKind::Const);
    assert_eq!(targetos.parent.as_deref(), Some("builder"));
    assert_eq!(targetos.depth, 1);
    assert_eq!(targetos.signature, "ARG TARGETOS");
    assert_eq!(span(targetos), (9, 9));

    let cgo = item(&file, "builder.CGO_ENABLED");
    assert_eq!(cgo.kind, NodeKind::Const);
    assert_eq!(cgo.signature, "ENV CGO_ENABLED=0");

    let runtime = item(&file, "runtime");
    assert_eq!(runtime.kind, NodeKind::Heading);
    assert_eq!(runtime.signature, "FROM ${BASE_IMAGE} AS runtime");
    assert_eq!(span(runtime), (14, 20));
    assert_eq!(runtime.end, file.total_lines);

    let port = item(&file, "runtime.APP_PORT");
    assert_eq!(port.signature, "ENV APP_PORT=8080");

    let expose = item(&file, "runtime.8080");
    assert_eq!(expose.kind, NodeKind::Key);
    assert_eq!(expose.signature, "EXPOSE 8080");

    let entrypoint = item(&file, "runtime.ENTRYPOINT");
    assert_eq!(entrypoint.kind, NodeKind::Key);
    assert_eq!(entrypoint.signature, r#"ENTRYPOINT ["/usr/local/bin/app"]"#);

    let cmd = item(&file, "runtime.CMD");
    assert_eq!(cmd.kind, NodeKind::Key);
    assert_eq!(cmd.signature, r#"CMD ["--help"]"#);

    // COPY/RUN/WORKDIR are stage plumbing, not outline items.
    assert!(!names(&file).contains(&"RUN"));
    assert!(!names(&file).contains(&"COPY"));

    let rendered = render_outline(&file);
    assert!(rendered.contains("FROM golang:1.22 AS builder"));
    assert!(rendered.contains(r#"ENTRYPOINT ["/usr/local/bin/app"]"#));
}

#[test]
fn dockerfile_single_stage_without_alias_uses_image_reference() {
    let parts: &[&str] = &[
        "# Pinned toolchain.",
        "FROM --platform=$BUILDPLATFORM alpine:3.20@sha256:0123abc # mobile build",
        "ARG BIN=app",
        "ENV PATH=/usr/local/bin",
        "EXPOSE 8080/tcp",
        r#"ENTRYPOINT ["/bin/app"]"#,
        r#"CMD ["--help"]"#,
    ];
    let file = outline("docker/app.Dockerfile", Language::Dockerfile, parts);
    assert_eq!(file.error_count, 0);
    assert_eq!(
        qualified_names(&file),
        vec![
            "alpine:3.20@sha256:0123abc",
            "alpine:3.20@sha256:0123abc.BIN",
            "alpine:3.20@sha256:0123abc.PATH",
            "alpine:3.20@sha256:0123abc.8080/tcp",
            "alpine:3.20@sha256:0123abc.ENTRYPOINT",
            "alpine:3.20@sha256:0123abc.CMD",
        ],
    );

    let stage = item(&file, "alpine:3.20@sha256:0123abc");
    assert_eq!(stage.kind, NodeKind::Heading);
    assert_eq!(
        stage.signature,
        "FROM --platform=$BUILDPLATFORM alpine:3.20@sha256:0123abc"
    );
    assert_eq!(span(stage), (1, 7));
    assert_eq!(stage.end, file.total_lines);

    let arg = item(&file, "alpine:3.20@sha256:0123abc.BIN");
    assert_eq!(arg.kind, NodeKind::Const);
    assert_eq!(span(arg), (3, 3));

    let expose = item(&file, "alpine:3.20@sha256:0123abc.8080/tcp");
    assert_eq!(expose.kind, NodeKind::Key);
    assert_eq!(expose.signature, "EXPOSE 8080/tcp");
}

const CMAKELISTS: &[&str] = &[
    "cmake_minimum_required(VERSION 3.24)",
    "project(MyApp VERSION 1.2.3 LANGUAGES CXX)",
    "",
    "set(CMAKE_CXX_STANDARD 20)",
    "",
    "# Build the core library.",
    "add_library(core",
    "  STATIC",
    "  src/core.cpp",
    ")",
    "",
    "add_library(MyApp::core ALIAS core)",
    "add_executable(app src/main.cpp)",
    "",
    "# Documentation target.",
    "add_custom_target(docs",
    "  COMMAND doxygen Doxyfile",
    r#"  COMMENT "Generate API docs""#,
    ")",
    "",
    r#"option(BUILD_TESTS "Build the test suite" ON)"#,
    "",
    "# Helper for compiler warnings.",
    "function(my_helper target)",
    r#"  message(STATUS "helper ${target}")"#,
    "endfunction()",
    "",
    "macro(my_macro)",
    r#"  message(STATUS "macro")"#,
    "endmacro()",
    "",
    "if(BUILD_TESTS)",
    "  add_executable(tests tests/main.cpp)",
    "endif()",
    "",
    "foreach(lang C CXX)",
    "  add_library(plugin_${lang} src/plugin.c)",
    "endforeach()",
];

#[test]
fn cmake_project_functions_macros_targets_and_options() {
    let file = outline("CMakeLists.txt", Language::CMake, CMAKELISTS);
    assert_eq!(file.language, "cmake");
    assert_eq!(file.error_count, 0);

    assert_eq!(
        qualified_names(&file),
        vec![
            "MyApp",
            "core",
            "MyApp::core",
            "app",
            "docs",
            "BUILD_TESTS",
            "my_helper",
            "my_macro",
            "tests",
            "plugin_${lang}",
        ],
    );

    let project = item(&file, "MyApp");
    assert_eq!(project.kind, NodeKind::Module);
    assert_eq!(
        project.signature,
        "project(MyApp VERSION 1.2.3 LANGUAGES CXX)"
    );
    assert_eq!(span(project), (2, 2));
    assert!(project.public);

    // Multi-line commands collapse onto one signature line.
    let core = item(&file, "core");
    assert_eq!(core.kind, NodeKind::Fn);
    assert_eq!(core.signature, "add_library(core STATIC src/core.cpp)");
    assert_eq!(span(core), (6, 10)); // includes the leading comment

    let alias = item(&file, "MyApp::core");
    assert_eq!(alias.kind, NodeKind::Fn);
    assert_eq!(alias.signature, "add_library(MyApp::core ALIAS core)");

    let app = item(&file, "app");
    assert_eq!(app.kind, NodeKind::Fn);
    assert_eq!(app.signature, "add_executable(app src/main.cpp)");

    let docs = item(&file, "docs");
    assert_eq!(docs.kind, NodeKind::Fn);
    assert_eq!(
        docs.signature,
        r#"add_custom_target(docs COMMAND doxygen Doxyfile COMMENT "Generate API docs")"#
    );
    assert_eq!(span(docs), (15, 19));

    let option = item(&file, "BUILD_TESTS");
    assert_eq!(option.kind, NodeKind::Const);
    assert_eq!(
        option.signature,
        r#"option(BUILD_TESTS "Build the test suite" ON)"#
    );
    assert_eq!(span(option), (21, 21));

    let helper = item(&file, "my_helper");
    assert_eq!(helper.kind, NodeKind::Fn);
    assert_eq!(helper.signature, "function(my_helper target)");
    assert_eq!(span(helper), (23, 26));

    let macro_node = item(&file, "my_macro");
    assert_eq!(macro_node.kind, NodeKind::Macro);
    assert_eq!(macro_node.signature, "macro(my_macro)");
    assert_eq!(span(macro_node), (28, 30));

    // Targets declared inside control-flow blocks are still targets.
    let tests = item(&file, "tests");
    assert_eq!(tests.kind, NodeKind::Fn);
    assert_eq!(tests.signature, "add_executable(tests tests/main.cpp)");
    assert_eq!(span(tests), (33, 33));

    let plugin = item(&file, "plugin_${lang}");
    assert_eq!(plugin.kind, NodeKind::Fn);
    assert_eq!(plugin.signature, "add_library(plugin_${lang} src/plugin.c)");
    assert_eq!(span(plugin), (37, 37));

    // Plain configuration commands are not outline items.
    assert!(!names(&file).contains(&"set"));
    assert!(!names(&file).contains(&"message"));
    assert!(!names(&file).contains(&"cmake_minimum_required"));
}

#[test]
fn cmake_trailing_comments_do_not_attach_but_bracket_comments_do() {
    let parts: &[&str] = &[
        "add_library(a a.c) # trailing note",
        "add_library(b b.c)",
        "#[[ Project",
        "documentation. ]]",
        r#"project("Quoted Name")"#,
    ];
    let file = outline("CMakeLists.txt", Language::CMake, parts);
    assert_eq!(file.error_count, 0);
    assert_eq!(qualified_names(&file), vec!["a", "b", "Quoted Name"]);

    assert_eq!(span(item(&file, "a")), (1, 1));
    // The trailing comment on line 1 belongs to a, not to b.
    assert_eq!(span(item(&file, "b")), (2, 2));

    let project = item(&file, "Quoted Name");
    assert_eq!(project.signature, r#"project("Quoted Name")"#);
    assert_eq!(span(project), (3, 5)); // includes the bracket comment block
}

#[test]
fn build_script_options_filter_depth_and_visibility() {
    let just = outline("justfile", Language::Just, JUSTFILE);
    let public = outline_source(
        "justfile",
        Language::Just,
        &lines(JUSTFILE),
        &OutlineOptions {
            public_only: true,
            ..Default::default()
        },
    )
    .expect("public just outline");
    assert_eq!(
        names(&public),
        vec![
            "shell", "RUST_LOG", "version", "b", "t", "utils", "build", "test"
        ],
    );
    assert_eq!(public.items.len(), 8);
    assert!(public.items.iter().all(|item| item.public));
    assert_eq!(just.items.len(), 11);

    let docker = outline("Dockerfile", Language::Dockerfile, DOCKERFILE);
    let shallow = outline_source(
        "Dockerfile",
        Language::Dockerfile,
        &lines(DOCKERFILE),
        &OutlineOptions {
            max_depth: Some(0),
            ..Default::default()
        },
    )
    .expect("shallow docker outline");
    assert_eq!(
        qualified_names(&shallow),
        vec!["BASE_IMAGE", "TARGETARCH", "builder", "runtime"]
    );

    let with_fields = outline_source(
        "Dockerfile",
        Language::Dockerfile,
        &lines(DOCKERFILE),
        &OutlineOptions {
            include_fields: true,
            ..Default::default()
        },
    )
    .expect("include_fields docker outline");
    assert_eq!(qualified_names(&with_fields), qualified_names(&docker));
}

#[test]
fn make_multi_target_rules_emit_one_node_per_target() {
    let parts: &[&str] = &["a b: c", "\techo both", "", "c:", "", "d: e"];
    let file = outline("extra.mk", Language::Make, parts);
    assert_eq!(file.error_count, 0);
    assert_eq!(qualified_names(&file), vec!["a", "b", "c", "d"]);

    let a = item(&file, "a");
    assert_eq!(a.kind, NodeKind::Fn);
    assert_eq!(a.signature, "a b: c");
    assert_eq!(span(a), (1, 2));
    // Every target of a multi-target rule shares the rule span.
    assert_eq!(span(item(&file, "b")), (1, 2));
    assert_eq!(span(item(&file, "c")), (4, 4));

    let d = item(&file, "d");
    assert_eq!(d.kind, NodeKind::Fn);
    assert_eq!(d.signature, "d: e");
    assert_eq!(span(d), (6, 6));
}
