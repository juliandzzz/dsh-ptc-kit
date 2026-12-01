//! Outline coverage for HCL, Nix, INI, KDL, JSON5, and RON.

use ptc_kit::format::render_outline;
use ptc_kit::lang::Language;
use ptc_kit::model::{FileOutline, NodeKind, OutlineItem, OutlineOptions};
use ptc_kit::outline_source;

fn outline(name: &str, lang: Language, source: &str) -> FileOutline {
    outline_source(name, lang, source, &OutlineOptions::default()).expect("outline")
}

fn qualified_names(file: &FileOutline) -> Vec<&str> {
    file.items
        .iter()
        .map(|item| item.qualified_name.as_str())
        .collect()
}

fn item<'a>(file: &'a FileOutline, qualified: &str) -> &'a OutlineItem {
    file.items
        .iter()
        .find(|item| item.qualified_name == qualified)
        .unwrap_or_else(|| panic!("missing {qualified} in {:?}", qualified_names(file)))
}

fn children_of<'a>(file: &'a FileOutline, qualified: &str) -> Vec<&'a OutlineItem> {
    file.items
        .iter()
        .filter(|item| item.parent.as_deref() == Some(qualified))
        .collect()
}

fn lines(parts: &[&str]) -> String {
    let mut text = parts.join("\n");
    text.push('\n');
    text
}

fn assert_span(file: &FileOutline, qualified: &str, start: usize, end: usize) {
    let found = item(file, qualified);
    assert_eq!(
        (found.start, found.end),
        (start, end),
        "{qualified} span in {:?}",
        qualified_names(file)
    );
}

const HCL: &[&str] = &[
    "terraform {",
    "  required_version = \">= 1.5\"",
    "",
    "  required_providers {",
    "    aws = {",
    "      source  = \"hashicorp/aws\"",
    "      version = \"~> 5.0\"",
    "    }",
    "  }",
    "}",
    "",
    "provider \"aws\" {",
    "  region = var.region",
    "}",
    "",
    "variable \"region\" {",
    "  type        = string",
    "  description = \"AWS region\"",
    "  default     = \"us-east-1\"",
    "}",
    "",
    "locals {",
    "  name_prefix = \"app-${var.env}\"",
    "  tags = {",
    "    Team  = \"platform\"",
    "    \"Env\" = var.env",
    "  }",
    "}",
    "",
    "data \"aws_ami\" \"ubuntu\" {",
    "  most_recent = true",
    "  filter {",
    "    name   = \"name\"",
    "    values = [\"ubuntu/images/*\"]",
    "  }",
    "}",
    "",
    "resource \"aws_s3_bucket\" \"logs\" {",
    "  bucket = \"${local.name_prefix}-logs\"",
    "  tags   = local.tags",
    "",
    "  versioning {",
    "    enabled = true",
    "  }",
    "}",
    "",
    "module \"vpc\" {",
    "  source = \"./modules/vpc\"",
    "  cidr   = \"10.0.0.0/16\"",
    "}",
    "",
    "output \"bucket_arn\" {",
    "  value = aws_s3_bucket.logs.arn",
    "}",
];

#[test]
fn hcl_terraform_blocks_nest_keys_and_object_elements() {
    let src = lines(HCL);
    let file = outline("infra/main.tf", Language::Hcl, &src);

    assert_eq!(file.total_lines, HCL.len());
    assert_eq!(
        qualified_names(&file),
        vec![
            "terraform",
            "terraform.required_version",
            "terraform.required_providers",
            "terraform.required_providers.aws",
            "terraform.required_providers.aws.source",
            "terraform.required_providers.aws.version",
            "provider.aws",
            "provider.aws.region",
            "variable.region",
            "variable.region.type",
            "variable.region.description",
            "variable.region.default",
            "locals",
            "locals.name_prefix",
            "locals.tags",
            "locals.tags.Team",
            "locals.tags.Env",
            "data.aws_ami.ubuntu",
            "data.aws_ami.ubuntu.most_recent",
            "data.aws_ami.ubuntu.filter",
            "data.aws_ami.ubuntu.filter.name",
            "data.aws_ami.ubuntu.filter.values",
            "resource.aws_s3_bucket.logs",
            "resource.aws_s3_bucket.logs.bucket",
            "resource.aws_s3_bucket.logs.tags",
            "resource.aws_s3_bucket.logs.versioning",
            "resource.aws_s3_bucket.logs.versioning.enabled",
            "module.vpc",
            "module.vpc.source",
            "module.vpc.cidr",
            "output.bucket_arn",
            "output.bucket_arn.value",
        ],
    );

    let terraform = item(&file, "terraform");
    assert_eq!(terraform.kind, NodeKind::Module);
    assert_eq!(terraform.signature, "terraform");
    assert!(terraform.public);
    assert_span(&file, "terraform", 1, 10);

    let version = item(&file, "terraform.required_version");
    assert_eq!(version.kind, NodeKind::Key);
    assert_eq!(version.signature, "required_version = \">= 1.5\"");
    assert_span(&file, "terraform.required_version", 2, 2);

    // Generic nested blocks are keys even inside a module block.
    let providers = item(&file, "terraform.required_providers");
    assert_eq!(providers.kind, NodeKind::Key);
    assert_eq!(providers.signature, "required_providers");
    assert_span(&file, "terraform.required_providers", 4, 9);

    let aws = item(&file, "terraform.required_providers.aws");
    assert_eq!(aws.signature, "aws = {");
    assert_span(&file, "terraform.required_providers.aws", 5, 8);
    assert_eq!(
        children_of(&file, "terraform.required_providers.aws")
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        vec!["source", "version"],
    );

    let resource = item(&file, "resource.aws_s3_bucket.logs");
    assert_eq!(resource.kind, NodeKind::Module);
    assert_eq!(resource.signature, "resource \"aws_s3_bucket\" \"logs\"");
    assert_span(&file, "resource.aws_s3_bucket.logs", 38, 45);
    assert_eq!(
        item(&file, "resource.aws_s3_bucket.logs.bucket").signature,
        "bucket = \"${local.name_prefix}-logs\""
    );
    assert_eq!(
        item(&file, "resource.aws_s3_bucket.logs.tags").signature,
        "tags = local.tags"
    );

    let versioning = item(&file, "resource.aws_s3_bucket.logs.versioning");
    assert_eq!(versioning.kind, NodeKind::Key);
    assert_span(&file, "resource.aws_s3_bucket.logs.versioning", 42, 44);
    assert_span(
        &file,
        "resource.aws_s3_bucket.logs.versioning.enabled",
        43,
        43,
    );

    // Object attributes expose their elements, with quoted keys unquoted.
    let tags = item(&file, "locals.tags");
    assert_eq!(tags.signature, "tags = {");
    assert_span(&file, "locals.tags", 24, 27);
    assert_span(&file, "locals.tags.Team", 25, 25);
    assert_span(&file, "locals.tags.Env", 26, 26);
    assert_eq!(item(&file, "locals.tags.Env").signature, "Env = var.env");
    assert_eq!(
        children_of(&file, "locals.tags")
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Team", "Env"],
    );

    assert_eq!(
        item(&file, "locals.name_prefix").signature,
        "name_prefix = \"app-${var.env}\""
    );

    // Every child stays inside its parent's span.
    for parent in &file.items {
        for child in children_of(&file, &parent.qualified_name) {
            assert!(
                parent.start <= child.start && child.end <= parent.end,
                "{} escapes {}",
                child.qualified_name,
                parent.qualified_name
            );
        }
    }

    let rendered = render_outline(&file);
    assert!(rendered.contains("resource \"aws_s3_bucket\" \"logs\""));
    assert!(rendered.contains("versioning"));
}

const NIX: &[&str] = &[
    "{ lib, stdenv, fetchurl }:",
    "",
    "let",
    "  version = \"1.2.3\";",
    "  mkPackage = name: stdenv.mkDerivation {",
    "    pname = name;",
    "    inherit version;",
    "  };",
    "  helpers = {",
    "    quote = s: \"${s}\";",
    "    optional = cond: value: lib.optional cond value;",
    "  };",
    "in",
    "{",
    "  package = mkPackage \"demo\";",
    "  settings = {",
    "    enable = true;",
    "    paths = [ ./a ./b ];",
    "    nested = {",
    "      level = 2;",
    "      handler = x: x + 1;",
    "    };",
    "  };",
    "  inherit (lib) mkIf;",
    "  \"quoted-key\" = \"value\";",
    "}",
];

#[test]
fn nix_top_level_let_and_nested_attrsets() {
    let src = lines(NIX);
    let file = outline("modules/default.nix", Language::Nix, &src);

    assert_eq!(
        qualified_names(&file),
        vec![
            "version",
            "mkPackage",
            "helpers",
            "helpers.quote",
            "helpers.optional",
            "package",
            "settings",
            "settings.enable",
            "settings.paths",
            "settings.nested",
            "settings.nested.level",
            "settings.nested.handler",
            "quoted-key",
        ],
    );

    let version = item(&file, "version");
    assert_eq!(version.kind, NodeKind::Key);
    assert_eq!(version.signature, "version = \"1.2.3\"");
    assert_span(&file, "version", 4, 4);
    assert!(version.public);

    // A function-valued binding is a function, not a key.
    let package_fn = item(&file, "mkPackage");
    assert_eq!(package_fn.kind, NodeKind::Fn);
    assert_eq!(
        package_fn.signature,
        "mkPackage = name: stdenv.mkDerivation"
    );
    assert_span(&file, "mkPackage", 5, 8);

    let helpers = item(&file, "helpers");
    assert_eq!(helpers.kind, NodeKind::Key);
    assert_eq!(helpers.signature, "helpers =");
    assert_span(&file, "helpers", 9, 12);
    assert_eq!(item(&file, "helpers.quote").kind, NodeKind::Fn);
    assert_eq!(
        item(&file, "helpers.quote").signature,
        "quote = s: \"${s}\""
    );
    assert_eq!(item(&file, "helpers.optional").kind, NodeKind::Fn);
    assert_span(&file, "helpers.optional", 11, 11);

    // Nested attrsets become child keys under their binding.
    let settings = item(&file, "settings");
    assert_eq!(settings.kind, NodeKind::Key);
    assert_eq!(settings.signature, "settings =");
    assert_span(&file, "settings", 16, 23);
    assert_eq!(
        children_of(&file, "settings")
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        vec!["enable", "paths", "nested"],
    );

    assert_span(&file, "settings.nested", 19, 22);
    assert_eq!(item(&file, "settings.nested.level").signature, "level = 2");
    assert_eq!(item(&file, "settings.nested.handler").kind, NodeKind::Fn);
    assert_eq!(
        item(&file, "settings.paths").signature,
        "paths = [ ./a ./b ]"
    );

    // Quoted attribute names are unquoted, and inherit bindings are not keys.
    let quoted = item(&file, "quoted-key");
    assert_eq!(quoted.kind, NodeKind::Key);
    assert_eq!(quoted.signature, "\"quoted-key\" = \"value\"");
    assert_span(&file, "quoted-key", 25, 25);
    assert!(!file.items.iter().any(|item| item.name == "mkIf"));

    for parent in &file.items {
        for child in children_of(&file, &parent.qualified_name) {
            assert!(
                parent.start <= child.start && child.end <= parent.end,
                "{} escapes {}",
                child.qualified_name,
                parent.qualified_name
            );
        }
    }
}

const INI: &[&str] = &[
    "; global defaults",
    "root = true",
    "",
    "[*]",
    "charset = utf-8",
    "end_of_line = lf",
    "indent_style = space",
    "indent_size = 2",
    "",
    "[*.rs]",
    "max_line_length = 100",
    "# comment",
    "",
    "[Makefile]",
    "indent_style = tab",
    "",
    "[section with spaces]",
    "key = value",
    "key2=value2",
];

#[test]
fn ini_sections_span_their_settings() {
    let src = lines(INI);
    let file = outline("editorconfig", Language::Ini, &src);

    assert_eq!(
        qualified_names(&file),
        vec![
            "root",
            "*",
            "*.charset",
            "*.end_of_line",
            "*.indent_style",
            "*.indent_size",
            "*.rs",
            "*.rs.max_line_length",
            "Makefile",
            "Makefile.indent_style",
            "section with spaces",
            "section with spaces.key",
            "section with spaces.key2",
        ],
    );

    let root = item(&file, "root");
    assert_eq!(root.kind, NodeKind::Key);
    assert_eq!(root.signature, "root = true");
    assert_span(&file, "root", 2, 2);
    assert!(root.parent.is_none());

    let star = item(&file, "*");
    assert_eq!(star.kind, NodeKind::Heading);
    assert_eq!(star.signature, "[*]");
    assert_span(&file, "*", 4, 8);
    assert_eq!(
        children_of(&file, "*")
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        vec!["charset", "end_of_line", "indent_style", "indent_size"],
    );
    assert_eq!(item(&file, "*.end_of_line").signature, "end_of_line = lf");

    let rust = item(&file, "*.rs");
    assert_eq!(rust.kind, NodeKind::Heading);
    assert_eq!(rust.signature, "[*.rs]");
    // The trailing comment line is not part of the section.
    assert_span(&file, "*.rs", 10, 11);
    assert_span(&file, "*.rs.max_line_length", 11, 11);

    assert_span(&file, "Makefile", 14, 15);
    assert_span(&file, "Makefile.indent_style", 15, 15);

    let spaced = item(&file, "section with spaces");
    assert_eq!(spaced.signature, "[section with spaces]");
    assert_span(&file, "section with spaces", 17, 19);
    assert_eq!(
        item(&file, "section with spaces.key").signature,
        "key = value"
    );
    assert_eq!(
        item(&file, "section with spaces.key2").signature,
        "key2 = value2"
    );

    for parent in &file.items {
        for child in children_of(&file, &parent.qualified_name) {
            assert!(
                parent.start <= child.start && child.end <= parent.end,
                "{} escapes {}",
                child.qualified_name,
                parent.qualified_name
            );
        }
    }
}

const KDL: &[&str] = &[
    "// window layout",
    "application \"my-app\" version=\"1.0\" {",
    "    window {",
    "        title \"Hello\"",
    "        width 800",
    "        height 600",
    "        resizable true",
    "    }",
    "    server 8080 {",
    "        routes {",
    "            route \"/health\" method=\"GET\"",
    "            route \"/users\" method=\"POST\"",
    "        }",
    "    }",
    "}",
    "theme \"dark\"",
];

#[test]
fn kdl_nodes_nest_and_keep_argument_signatures() {
    let src = lines(KDL);
    let file = outline("ui/layout.kdl", Language::Kdl, &src);

    assert_eq!(
        qualified_names(&file),
        vec![
            "application",
            "application.window",
            "application.window.title",
            "application.window.width",
            "application.window.height",
            "application.window.resizable",
            "application.server",
            "application.server.routes",
            "application.server.routes.route",
            "application.server.routes.route",
            "theme",
        ],
    );

    let app = item(&file, "application");
    assert_eq!(app.kind, NodeKind::Key);
    assert_eq!(app.signature, "application \"my-app\" version=\"1.0\"");
    assert_span(&file, "application", 2, 15);

    let window = item(&file, "application.window");
    assert_eq!(window.signature, "window");
    assert_span(&file, "application.window", 3, 8);

    let title = item(&file, "application.window.title");
    assert_eq!(title.signature, "title \"Hello\"");
    assert_span(&file, "application.window.title", 4, 4);
    assert_eq!(
        item(&file, "application.window.width").signature,
        "width 800"
    );
    assert_eq!(
        item(&file, "application.window.resizable").signature,
        "resizable true"
    );

    let server = item(&file, "application.server");
    assert_eq!(server.signature, "server 8080");
    assert_span(&file, "application.server", 9, 14);
    assert_span(&file, "application.server.routes", 10, 13);

    // Repeated node names remain distinct entries with their own spans.
    let route_items = children_of(&file, "application.server.routes");
    assert_eq!(route_items.len(), 2);
    assert_eq!(route_items[0].signature, "route \"/health\" method=\"GET\"");
    assert_eq!((route_items[0].start, route_items[0].end), (11, 11));
    assert_eq!(route_items[1].signature, "route \"/users\" method=\"POST\"");
    assert_eq!((route_items[1].start, route_items[1].end), (12, 12));

    assert_span(&file, "theme", 16, 16);
    assert_eq!(item(&file, "theme").signature, "theme \"dark\"");

    for parent in &file.items {
        for child in children_of(&file, &parent.qualified_name) {
            assert!(
                parent.start <= child.start && child.end <= parent.end,
                "{} escapes {}",
                child.qualified_name,
                parent.qualified_name
            );
        }
    }
}

const JSON5: &[&str] = &[
    "{",
    "  // comment",
    "  name: 'demo',",
    "  'app-version': '1.0.0',",
    "  private: true,",
    "  scripts: {",
    "    build: 'tsc -p .',",
    "    test: 'node test.js',",
    "  },",
    "  plugins: [",
    "    { id: 'p1', enabled: true },",
    "    { name: 'p2', level: 2 },",
    "    { anon: 'x' },",
    "  ],",
    "  nums: [1, 2, 3],",
    "  nested: { deep: { value: null } },",
    "}",
];

#[test]
fn json5_objects_and_labelled_array_entries() {
    let src = lines(JSON5);
    let file = outline("config/app.json5", Language::Json5, &src);

    assert_eq!(
        qualified_names(&file),
        vec![
            "name",
            "app-version",
            "private",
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
            "nested",
            "nested.deep",
            "nested.deep.value",
        ],
    );

    assert_eq!(item(&file, "name").signature, "name: 'demo'");
    assert_eq!(
        item(&file, "app-version").signature,
        "'app-version': '1.0.0'"
    );
    assert_eq!(item(&file, "private").signature, "private: true");

    let scripts = item(&file, "scripts");
    assert_eq!(scripts.kind, NodeKind::Key);
    assert_eq!(scripts.signature, "scripts: {");
    assert_span(&file, "scripts", 6, 9);
    assert_eq!(item(&file, "scripts.build").signature, "build: 'tsc -p .'");

    let plugins = item(&file, "plugins");
    assert_eq!(plugins.signature, "plugins: [");
    assert_span(&file, "plugins", 10, 14);

    // Array objects labelled by id/name hide that member but keep the rest.
    let p1 = item(&file, "plugins.p1");
    assert_eq!(p1.signature, "id: 'p1'");
    assert_span(&file, "plugins.p1", 11, 11);
    assert_eq!(item(&file, "plugins.p1.enabled").signature, "enabled: true");
    assert_eq!(item(&file, "plugins.p2").signature, "name: 'p2'");
    assert_eq!(item(&file, "plugins.p2.level").signature, "level: 2");

    // Objects without an identity label contribute their keys directly.
    assert_eq!(item(&file, "plugins.anon").signature, "anon: 'x'");

    // Scalar arrays stay collapsed.
    let nums = item(&file, "nums");
    assert_eq!(nums.signature, "nums: [");
    assert_span(&file, "nums", 15, 15);
    assert!(children_of(&file, "nums").is_empty());

    assert_eq!(item(&file, "nested").signature, "nested: {");
    assert_eq!(item(&file, "nested.deep").signature, "deep: {");
    assert_eq!(item(&file, "nested.deep.value").signature, "value: null");
    assert_span(&file, "nested.deep.value", 16, 16);

    for parent in &file.items {
        for child in children_of(&file, &parent.qualified_name) {
            assert!(
                parent.start <= child.start && child.end <= parent.end,
                "{} escapes {}",
                child.qualified_name,
                parent.qualified_name
            );
        }
    }
}

const RON: &[&str] = &[
    "// service configuration",
    "App(",
    "    name: \"demo\",",
    "    version: \"1.0\",",
    "    mode: Fast,",
    "    nested: Inner(",
    "        enabled: true,",
    "        retries: Some(3),",
    "    ),",
    "    matrix: [",
    "        Row(id: 1, values: [1, 2]),",
    "        Row(id: 2, values: [3, 4]),",
    "    ],",
    "    lookup: {",
    "        \"alpha\": 1,",
    "        Key: 2,",
    "    },",
    "    tuple: (1, \"two\"),",
    "    optional: None,",
    ")",
];

#[test]
fn ron_structs_maps_and_enum_entries() {
    let src = lines(RON);
    let file = outline("config/service.ron", Language::Ron, &src);

    assert_eq!(
        qualified_names(&file),
        vec![
            "App",
            "App.name",
            "App.version",
            "App.mode",
            "App.nested",
            "App.nested.enabled",
            "App.nested.retries",
            "App.matrix",
            "App.matrix.1",
            "App.matrix.1.values",
            "App.matrix.2",
            "App.matrix.2.values",
            "App.lookup",
            "App.lookup.alpha",
            "App.lookup.Key",
            "App.tuple",
            "App.optional",
        ],
    );

    let app = item(&file, "App");
    assert_eq!(app.kind, NodeKind::Struct);
    assert_eq!(app.signature, "App(");
    assert_span(&file, "App", 2, 20);
    assert!(app.public);
    assert!(app.parent.is_none());

    assert_eq!(item(&file, "App.name").signature, "name: \"demo\"");
    assert_span(&file, "App.name", 3, 3);
    assert_eq!(item(&file, "App.mode").signature, "mode: Fast");

    // Nested structs are struct nodes whose fields are keys.
    let nested = item(&file, "App.nested");
    assert_eq!(nested.kind, NodeKind::Struct);
    assert_eq!(nested.signature, "nested: Inner(");
    assert_span(&file, "App.nested", 6, 9);
    assert_eq!(item(&file, "App.nested.enabled").signature, "enabled: true");
    assert_eq!(
        item(&file, "App.nested.retries").signature,
        "retries: Some(3)"
    );
    assert_eq!(item(&file, "App.nested.retries").kind, NodeKind::Key);

    // Struct arrays are labelled by their id/name field.
    let matrix = item(&file, "App.matrix");
    assert_eq!(matrix.kind, NodeKind::Key);
    assert_eq!(matrix.signature, "matrix: [");
    assert_span(&file, "App.matrix", 10, 13);
    let first = item(&file, "App.matrix.1");
    assert_eq!(first.kind, NodeKind::Struct);
    assert_eq!(first.signature, "Row(id: 1, values: [1, 2])");
    assert_span(&file, "App.matrix.1", 11, 11);
    assert_eq!(
        item(&file, "App.matrix.1.values").signature,
        "values: [1, 2]"
    );
    assert_eq!(
        item(&file, "App.matrix.2").signature,
        "Row(id: 2, values: [3, 4])"
    );

    // Map keys are exposed, including enum-variant keys.
    let lookup = item(&file, "App.lookup");
    assert_eq!(lookup.signature, "lookup: {");
    assert_span(&file, "App.lookup", 14, 17);
    assert_eq!(item(&file, "App.lookup.alpha").signature, "alpha: 1");
    assert_span(&file, "App.lookup.alpha", 15, 15);
    assert_eq!(item(&file, "App.lookup.Key").signature, "Key: 2");

    assert_eq!(item(&file, "App.tuple").signature, "tuple: (1, \"two\")");
    assert_eq!(item(&file, "App.optional").signature, "optional: None");

    for parent in &file.items {
        for child in children_of(&file, &parent.qualified_name) {
            assert!(
                parent.start <= child.start && child.end <= parent.end,
                "{} escapes {}",
                child.qualified_name,
                parent.qualified_name
            );
        }
    }
}

#[test]
fn config_formats_tolerate_empty_and_comment_only_sources() {
    let empty = [
        Language::Hcl,
        Language::Nix,
        Language::Ini,
        Language::Kdl,
        Language::Json5,
        Language::Ron,
    ];
    for language in empty {
        let file = outline("empty", language, "");
        assert!(
            file.items.is_empty(),
            "{language:?} on empty source: {:?}",
            qualified_names(&file)
        );
    }

    let comment_only = [
        (Language::Hcl, "# only a comment"),
        (Language::Nix, "# only a comment"),
        (Language::Ini, "; only a comment"),
        (Language::Kdl, "// only a comment"),
        (Language::Json5, "// only a comment"),
        (Language::Ron, "// only a comment"),
    ];
    for (language, source) in comment_only {
        let file = outline("comments", language, source);
        assert!(
            file.items.is_empty(),
            "{language:?} on comment-only source: {:?}",
            qualified_names(&file)
        );
    }
}
