use ptc_kit::lang::Language;
use ptc_kit::model::{FileOutline, NodeKind, OutlineItem, OutlineOptions};
use ptc_kit::outline_source;

fn outline(language: Language, source: &str) -> FileOutline {
    outline_with(language, source, &OutlineOptions::default())
}

fn outline_with(language: Language, source: &str, options: &OutlineOptions) -> FileOutline {
    outline_source("fixture", language, source, options)
        .unwrap_or_else(|error| panic!("outline failed: {error}"))
}

fn find<'a>(file: &'a FileOutline, name: &str) -> &'a OutlineItem {
    file.items.iter().find(|item| item.name == name).unwrap_or_else(|| {
        panic!(
            "missing '{name}'; got {:?}",
            file.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>()
        )
    })
}

fn find_qualified<'a>(file: &'a FileOutline, qualified: &str) -> &'a OutlineItem {
    file.items
        .iter()
        .find(|item| item.qualified_name == qualified)
        .unwrap_or_else(|| {
            panic!(
                "missing '{qualified}'; got {:?}",
                file.items
                    .iter()
                    .map(|item| item.qualified_name.as_str())
                    .collect::<Vec<_>>()
            )
        })
}

fn has(file: &FileOutline, name: &str) -> bool {
    file.items.iter().any(|item| item.name == name)
}

fn top_level_names(file: &FileOutline) -> Vec<&str> {
    file.items
        .iter()
        .filter(|item| item.depth == 0)
        .map(|item| item.name.as_str())
        .collect()
}

fn children_of<'a>(file: &'a FileOutline, parent: &str) -> Vec<&'a OutlineItem> {
    file.items
        .iter()
        .filter(|item| item.parent.as_deref() == Some(parent))
        .collect()
}

fn line_of(source: &str, needle: &str) -> usize {
    source
        .lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no line containing {needle:?}"))
        + 1
}

// ---------------------------------------------------------------- Zig

const ZIG_SAMPLE: &str = r#"const std = @import("std");

/// A point in 2D space.
pub const Point = struct {
    x: f32,
    y: f32,

    /// Build a point.
    pub fn init(x: f32, y: f32) Point {
        return .{ .x = x, .y = y };
    }

    fn length(self: Point) f32 {
        return @sqrt(self.x * self.x + self.y * self.y);
    }
};

const Color = enum { red, green, blue };

const Value = union(enum) {
    none,
    int: i64,
};

pub const MAX = 10;
const hidden = true;

test "point length" {
    try std.testing.expect(true);
}

pub fn main() !void {
    std.debug.print("hi\n", .{});
}
"#;

#[test]
fn zig_extracts_containers_methods_tests_and_consts() {
    let file = outline(Language::Zig, ZIG_SAMPLE);
    assert_eq!(file.language, "zig");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        top_level_names(&file),
        vec!["std", "Point", "Color", "Value", "MAX", "hidden", "point length", "main"]
    );

    // `pub const Point = struct { .. }` keeps its `///` doc comment and nests members.
    let point = find(&file, "Point");
    assert_eq!(point.kind, NodeKind::Struct);
    assert!(point.public);
    assert_eq!((point.start, point.end), (line_of(ZIG_SAMPLE, "/// A point"), 16));
    assert_eq!(point.signature, "pub const Point = struct");

    let init = find(&file, "init");
    assert_eq!(init.kind, NodeKind::Method);
    assert_eq!(init.qualified_name, "Point.init");
    // The method's `///` doc comment starts the span, like the container's.
    assert_eq!((init.start, init.end), (8, 11));
    assert!(init.public);
    assert_eq!(init.signature, "pub fn init(x: f32, y: f32) Point");

    let length = find(&file, "length");
    assert_eq!(length.kind, NodeKind::Method);
    assert_eq!(length.qualified_name, "Point.length");
    assert!(!length.public);
    assert_eq!(length.signature, "fn length(self: Point) f32");

    let color = find(&file, "Color");
    assert_eq!(color.kind, NodeKind::Enum);
    assert_eq!((color.start, color.end), (18, 18));
    assert_eq!(color.signature, "const Color = enum");

    let value = find(&file, "Value");
    assert_eq!(value.kind, NodeKind::Enum);
    assert_eq!((value.start, value.end), (20, 23));
    assert_eq!(value.signature, "const Value = union(enum)");

    let max = find(&file, "MAX");
    assert_eq!(max.kind, NodeKind::Const);
    assert!(max.public);
    assert_eq!(max.signature, "pub const MAX = 10");

    let hidden = find(&file, "hidden");
    assert_eq!(hidden.kind, NodeKind::Const);
    assert!(!hidden.public);

    let test = find(&file, "point length");
    assert_eq!(test.kind, NodeKind::Fn);
    assert_eq!((test.start, test.end), (28, 30));
    assert_eq!(test.signature, "test \"point length\"");

    let main = find(&file, "main");
    assert_eq!(main.kind, NodeKind::Fn);
    assert!(main.public);
    assert_eq!(main.signature, "pub fn main() !void");
}

#[test]
fn zig_include_fields_adds_struct_fields_and_variant_names() {
    let file = outline_with(
        Language::Zig,
        ZIG_SAMPLE,
        &OutlineOptions { include_fields: true, ..Default::default() },
    );
    assert_eq!(file.error_count, 0);

    let point_children: Vec<&str> = children_of(&file, "Point")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(point_children, vec!["x", "y", "init", "length"]);

    let x = find(&file, "x");
    assert_eq!(x.kind, NodeKind::Field);
    assert_eq!(x.qualified_name, "Point.x");
    assert_eq!((x.start, x.end), (5, 5));
    assert_eq!(x.signature, "x: f32");

    // Enum variants have no `name` field; the grammar stores them in `type`.
    let variants: Vec<&str> = children_of(&file, "Color")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(variants, vec!["red", "green", "blue"]);
    assert_eq!(find(&file, "green").signature, "green");
    assert_eq!(find(&file, "green").qualified_name, "Color.green");

    let members: Vec<&str> = children_of(&file, "Value")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(members, vec!["none", "int"]);
    assert_eq!(find(&file, "int").signature, "int: i64");
}

#[test]
fn zig_skips_var_globals_and_keeps_bodyless_prototypes() {
    const SAMPLE: &str = r#"//! Module banner.

var counter: u32 = 0;

extern fn clock() u64;

pub const Flags = packed struct {
    a: bool = false,
    b: bool = false,
};

const Fail = error{OutOfMemory};

const Raw = union {
    bits: u32,
    float: f32,
};
"#;
    let file = outline_with(
        Language::Zig,
        SAMPLE,
        &OutlineOptions { include_fields: true, ..Default::default() },
    );
    assert_eq!(file.error_count, 0);
    assert_eq!(top_level_names(&file), vec!["clock", "Flags", "Fail", "Raw"]);
    assert!(!has(&file, "counter"));

    let clock = find(&file, "clock");
    assert_eq!(clock.signature, "extern fn clock() u64");

    let flags = find(&file, "Flags");
    assert_eq!(flags.kind, NodeKind::Struct);
    assert_eq!(flags.signature, "pub const Flags = packed struct");
    assert_eq!((flags.start, flags.end), (7, 10));
    assert_eq!(children_of(&file, "Flags").len(), 2);
    assert_eq!(find(&file, "a").signature, "a: bool = false");

    // Braces in a plain value must not truncate the signature.
    assert_eq!(find(&file, "Fail").signature, "const Fail = error{OutOfMemory}");

    // A plain `union` is a struct-shaped container; `union(enum)` is an enum.
    let raw = find(&file, "Raw");
    assert_eq!(raw.kind, NodeKind::Struct);
    assert_eq!(raw.signature, "const Raw = union");
    assert_eq!((raw.start, raw.end), (14, 17));
    let members: Vec<&str> = children_of(&file, "Raw")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(members, vec!["bits", "float"]);
}

#[test]
fn zig_public_only_keeps_public_surface() {
    let file = outline_with(
        Language::Zig,
        ZIG_SAMPLE,
        &OutlineOptions { public_only: true, ..Default::default() },
    );
    let names: Vec<&str> = file.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, vec!["Point", "init", "MAX", "point length", "main"]);
    assert!(!has(&file, "length"));
    assert!(!has(&file, "hidden"));
}

// -------------------------------------------------------------- Julia

const JULIA_SAMPLE: &str = r#"module Geometry

export Point, area

"""A point in the plane."""
struct Point{T}
    x::T
    y::T
end

mutable struct Counter
    n::Int
end

abstract type Shape end

primitive type Flag 8 end

const ORIGIN = Point(0.0, 0.0)

function area(p::Point)
    return p.x * p.y
end

@inline function scaled(p::Point, factor::T) where {T}
    return Point(p.x * factor, p.y * factor)
end

macro twice(expression)
    return :($(expression) * 2)
end

square(x) = x^2

Base.show(io::IO, p::Point) = print(io, "Point")

module Inner
    const VERSION = 1
end

end # module
"#;

#[test]
fn julia_extracts_modules_types_functions_and_consts() {
    let file = outline(Language::Julia, JULIA_SAMPLE);
    assert_eq!(file.language, "jl");
    assert_eq!(file.error_count, 0);
    assert_eq!(top_level_names(&file), vec!["Geometry"]);

    let geometry = find(&file, "Geometry");
    assert_eq!(geometry.kind, NodeKind::Module);
    assert_eq!((geometry.start, geometry.end), (1, 41));
    assert_eq!(geometry.signature, "module Geometry");

    // Julia documents with string literals, not comments: the docstring is part of the span.
    let point = find(&file, "Point");
    assert_eq!(point.kind, NodeKind::Struct);
    assert_eq!(point.qualified_name, "Geometry.Point");
    assert_eq!((point.start, point.end), (5, 9));
    assert_eq!(point.signature, "struct Point{T}");

    let counter = find(&file, "Counter");
    assert_eq!(counter.kind, NodeKind::Struct);
    assert_eq!((counter.start, counter.end), (11, 13));
    assert_eq!(counter.signature, "mutable struct Counter");

    let shape = find(&file, "Shape");
    assert_eq!(shape.kind, NodeKind::Type);
    assert_eq!(shape.signature, "abstract type Shape");

    let flag = find(&file, "Flag");
    assert_eq!(flag.kind, NodeKind::Type);
    assert_eq!(flag.signature, "primitive type Flag 8");

    let origin = find(&file, "ORIGIN");
    assert_eq!(origin.kind, NodeKind::Const);
    assert_eq!(origin.signature, "const ORIGIN = Point(0.0, 0.0)");

    let area = find(&file, "area");
    assert_eq!(area.kind, NodeKind::Fn);
    assert_eq!(area.qualified_name, "Geometry.area");
    assert_eq!((area.start, area.end), (21, 23));
    assert_eq!(area.signature, "function area(p::Point)");

    // `@inline function ..` is a macrocall: the attribute line belongs to the item span.
    let scaled = find(&file, "scaled");
    assert_eq!((scaled.start, scaled.end), (25, 27));
    assert_eq!(
        scaled.signature,
        "function scaled(p::Point, factor::T) where {T}"
    );

    let twice = find(&file, "twice");
    assert_eq!(twice.kind, NodeKind::Macro);
    assert_eq!((twice.start, twice.end), (29, 31));
    assert_eq!(twice.signature, "macro twice(expression)");

    let square = find(&file, "square");
    assert_eq!(square.kind, NodeKind::Fn);
    assert_eq!(square.signature, "square(x)");

    // Qualified definitions keep their dotted name and nothing past the parameter list.
    let show = find(&file, "Base.show");
    assert_eq!(show.kind, NodeKind::Fn);
    assert_eq!(show.qualified_name, "Geometry.Base.show");
    assert_eq!(show.signature, "Base.show(io::IO, p::Point)");

    let inner = find(&file, "Inner");
    assert_eq!(inner.kind, NodeKind::Module);
    assert_eq!((inner.start, inner.end), (37, 39));
    assert_eq!(inner.qualified_name, "Geometry.Inner");
    assert_eq!(inner.signature, "module Inner");

    let version = find(&file, "VERSION");
    assert_eq!(version.qualified_name, "Geometry.Inner.VERSION");
    assert_eq!(version.signature, "const VERSION = 1");
}

#[test]
fn julia_struct_fields_respect_include_fields() {
    let file = outline_with(
        Language::Julia,
        JULIA_SAMPLE,
        &OutlineOptions { include_fields: true, ..Default::default() },
    );
    let fields: Vec<&str> = children_of(&file, "Geometry.Point")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(fields, vec!["x", "y"]);

    let x = find(&file, "x");
    assert_eq!(x.kind, NodeKind::Field);
    assert_eq!(x.qualified_name, "Geometry.Point.x");
    assert_eq!((x.start, x.end), (7, 7));
    assert_eq!(x.signature, "x::T");
    assert_eq!(x.kind, NodeKind::Field);
    assert_eq!(x.qualified_name, "Geometry.Point.x");
    assert_eq!((x.start, x.end), (7, 7));
    assert_eq!(x.signature, "x::T");

    let n = find(&file, "n");
    assert_eq!(n.signature, "n::Int");
    assert_eq!(children_of(&file, "Geometry.Counter").len(), 1);

    // Structs without fields still keep their own spans and signatures.
    let flag = find(&file, "Flag");
    assert!(children_of(&file, &flag.qualified_name).is_empty());

    let plain = outline(Language::Julia, JULIA_SAMPLE);
    assert!(children_of(&plain, "Geometry.Point").is_empty());
}

#[test]
fn julia_baremodule_and_short_form_definitions() {
    const SAMPLE: &str = r#"baremodule Bare

"""Scale a number."""
scale(x) = 2x

const LIMIT = 3

end
"#;
    let file = outline(Language::Julia, SAMPLE);
    assert_eq!(file.error_count, 0);
    assert_eq!(top_level_names(&file), vec!["Bare"]);

    let bare = find(&file, "Bare");
    assert_eq!(bare.kind, NodeKind::Module);
    assert_eq!((bare.start, bare.end), (1, 8));
    assert_eq!(bare.signature, "baremodule Bare");

    let limit = find(&file, "LIMIT");
    assert_eq!(limit.qualified_name, "Bare.LIMIT");

    let scale = find(&file, "scale");
    assert_eq!(scale.kind, NodeKind::Fn);
    assert_eq!((scale.start, scale.end), (3, 4));
    assert_eq!(scale.signature, "scale(x)");
}

// ------------------------------------------------------------------ R

const R_SAMPLE: &str = r##"# --- Constants ---
MAX_ITER <- 100L
TOLERANCE = 1e-6

# ---- Helpers ----

#' Normalize a numeric vector to [0, 1].
#'
#' @param x Numeric vector.
normalize <- function(x, na.rm = TRUE) {
  (x - min(x)) / (max(x) - min(x))
}

fit_model = function(data, formula) {
  stats::lm(formula, data = data)
}

square <- \(x) x^2

# --- Classes ---
setClass("Person", representation(name = "character", age = "numeric"))

Worker <- R6::R6Class("Worker",
  public = list(
    name = NULL,
    initialize = function(name) {
      self$name <- name
    },
    greet = function() {
      cat("hi")
    }
  ),
  private = list(
    secret = function() 42,
    hidden = TRUE
  )
)
"##;

#[test]
fn r_extracts_function_assignments_classes_and_sections() {
    let file = outline(Language::R, R_SAMPLE);
    assert_eq!(file.language, "r");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        top_level_names(&file),
        vec![
            "Constants",
            "MAX_ITER",
            "TOLERANCE",
            "Helpers",
            "normalize",
            "fit_model",
            "square",
            "Classes",
            "Person",
            "Worker",
        ]
    );

    let constants = find(&file, "Constants");
    assert_eq!(constants.kind, NodeKind::Heading);
    assert_eq!((constants.start, constants.end), (1, 1));
    assert_eq!(constants.signature, "# --- Constants ---");

    let max = find(&file, "MAX_ITER");
    assert_eq!(max.kind, NodeKind::Const);
    assert_eq!(max.signature, "MAX_ITER <- 100L");

    let tolerance = find(&file, "TOLERANCE");
    assert_eq!(tolerance.kind, NodeKind::Const);
    assert_eq!(tolerance.signature, "TOLERANCE = 1e-6");

    // Roxygen (`#'`) block documents the binding below it and joins its span.
    let normalize = find(&file, "normalize");
    assert_eq!(normalize.kind, NodeKind::Fn);
    assert_eq!((normalize.start, normalize.end), (7, 12));
    assert_eq!(normalize.signature, "normalize <- function(x, na.rm = TRUE)");

    // `name = function(..)` is a function too, not a constant.
    let fit_model = find(&file, "fit_model");
    assert_eq!(fit_model.kind, NodeKind::Fn);
    assert_eq!((fit_model.start, fit_model.end), (14, 16));
    assert_eq!(fit_model.signature, "fit_model = function(data, formula)");

    let square = find(&file, "square");
    assert_eq!(square.kind, NodeKind::Fn);
    assert_eq!(square.signature, "square <- \\(x)");

    let person = find(&file, "Person");
    assert_eq!(person.kind, NodeKind::Class);
    assert_eq!(person.signature, "setClass(\"Person\")");

    let worker = find(&file, "Worker");
    assert_eq!(worker.kind, NodeKind::Class);
    assert_eq!((worker.start, worker.end), (23, 37));
    assert_eq!(worker.signature, "Worker <- R6::R6Class(\"Worker\")");

    // Methods are structural children even without `include_fields`; data members are not.
    let members: Vec<&str> = children_of(&file, "Worker")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(members, vec!["initialize", "greet", "secret"]);
    assert_eq!(find(&file, "initialize").kind, NodeKind::Method);
    assert_eq!(
        find(&file, "initialize").signature,
        "initialize = function(name)"
    );
    assert_eq!(find(&file, "initialize").qualified_name, "Worker.initialize");
}

#[test]
fn r_r6_members_respect_visibility_and_include_fields() {
    let file = outline_with(
        Language::R,
        R_SAMPLE,
        &OutlineOptions { include_fields: true, ..Default::default() },
    );
    let members: Vec<&str> = children_of(&file, "Worker")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(
        members,
        vec!["name", "initialize", "greet", "secret", "hidden"]
    );

    let member = find_qualified(&file, "Worker.name");
    assert_eq!(member.kind, NodeKind::Field);
    assert_eq!(member.signature, "name = NULL");

    // The `private` list is not part of the public surface.
    assert!(find(&file, "initialize").public);
    let secret = find(&file, "secret");
    assert_eq!(secret.kind, NodeKind::Method);
    assert!(!secret.public);
    assert_eq!(secret.signature, "secret = function()");

    let hidden = find(&file, "hidden");
    assert_eq!(hidden.kind, NodeKind::Field);
    assert!(!hidden.public);

    // S4 slots come from `representation(..)`.
    let slots: Vec<&str> = children_of(&file, "Person")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(slots, vec!["name", "age"]);
    assert_eq!(find(&file, "age").signature, "age = \"numeric\"");

    // Private-only data members disappear when fields are not requested.
    let methods_only = outline(Language::R, R_SAMPLE);
    let members: Vec<&str> = children_of(&methods_only, "Worker")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(members, vec!["initialize", "greet", "secret"]);
    assert!(children_of(&methods_only, "Person").is_empty());
}

#[test]
fn r_section_banners_and_long_values() {
    const SAMPLE: &str = r##"#### Diagnostics ####

# a plain comment is not a section
config <- list(
  verbose = TRUE,
  level = 2L
)

bound <- 5
"##;
    let file = outline(Language::R, SAMPLE);
    assert_eq!(file.error_count, 0);
    assert_eq!(top_level_names(&file), vec!["Diagnostics", "config", "bound"]);

    let heading = find(&file, "Diagnostics");
    assert_eq!(heading.kind, NodeKind::Heading);
    assert_eq!(heading.signature, "#### Diagnostics ####");

    // Multi-line values collapse to an ellipsis instead of a broken one-liner.
    let config = find(&file, "config");
    assert_eq!(config.kind, NodeKind::Const);
    assert_eq!((config.start, config.end), (4, 7));
    assert_eq!(config.signature, "config <- …");
    assert!(!has(&file, "a plain comment is not a section"));
}

#[test]
fn r_public_only_hides_private_class_members() {
    let file = outline_with(
        Language::R,
        R_SAMPLE,
        &OutlineOptions { public_only: true, include_fields: true, ..Default::default() },
    );
    assert!(has(&file, "Worker"));
    assert!(has(&file, "initialize"));
    assert!(!has(&file, "secret"));
    assert!(!has(&file, "hidden"));
}

// --------------------------------------------------------------- WGSL

const WGSL_SAMPLE: &str = r#"struct Camera {
  @location(0) position: vec3<f32>,
  @location(1) uv: vec2<f32>,
};

struct VertexOutput {
  @builtin(position) clip_position: vec4<f32>,
  @location(0) uv: vec2<f32>,
};

override exposure: f32;

@group(0) @binding(0) var<uniform> view: mat4x4<f32>;

@group(0) @binding(1) var<storage, read> samples: array<f32>;

@vertex
fn vs_main(input: Camera) -> VertexOutput {
  var out: VertexOutput;
  out.clip_position = view * vec4<f32>(input.position, 1.0);
  return out;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
  return vec4<f32>(1.0, 1.0, 1.0, 1.0);
}

@compute @workgroup_size(8, 8)
fn cs_main(@builtin(global_invocation_id) id: vec3<u32>) {
  let index = id.x;
}
"#;

#[test]
fn wgsl_extracts_structs_entry_points_and_globals() {
    let file = outline(Language::Wgsl, WGSL_SAMPLE);
    assert_eq!(file.language, "wgsl");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        top_level_names(&file),
        vec![
            "Camera",
            "VertexOutput",
            "exposure",
            "view",
            "samples",
            "vs_main",
            "fs_main",
            "cs_main",
        ]
    );

    let camera = find(&file, "Camera");
    assert_eq!(camera.kind, NodeKind::Struct);
    assert_eq!((camera.start, camera.end), (1, 4));
    assert_eq!(camera.signature, "struct Camera");

    let exposure = find(&file, "exposure");
    assert_eq!(exposure.kind, NodeKind::Const);
    assert_eq!(exposure.signature, "override exposure: f32");

    let view = find(&file, "view");
    assert_eq!(view.kind, NodeKind::Const);
    assert_eq!((view.start, view.end), (13, 13));
    assert_eq!(
        view.signature,
        "@group(0) @binding(0) var<uniform> view: mat4x4<f32>"
    );

    let samples = find(&file, "samples");
    assert_eq!(
        samples.signature,
        "@group(0) @binding(1) var<storage, read> samples: array<f32>"
    );

    // Entry-point attributes are part of the declaration node, so they stay in the span
    // and the signature for `@vertex` / `@fragment` / `@compute` alike.
    let vertex = find(&file, "vs_main");
    assert_eq!(vertex.kind, NodeKind::Fn);
    assert_eq!((vertex.start, vertex.end), (17, 22));
    assert_eq!(
        vertex.signature,
        "@vertex fn vs_main(input: Camera) -> VertexOutput"
    );

    let fragment = find(&file, "fs_main");
    assert_eq!((fragment.start, fragment.end), (24, 27));
    assert_eq!(
        fragment.signature,
        "@fragment fn fs_main(input: VertexOutput) -> @location(0) vec4<f32>"
    );

    let compute = find(&file, "cs_main");
    assert_eq!((compute.start, compute.end), (29, 32));
    assert_eq!(
        compute.signature,
        "@compute @workgroup_size(8, 8) fn cs_main(@builtin(global_invocation_id) id: vec3<u32>)"
    );
}

#[test]
fn wgsl_struct_members_respect_include_fields() {
    let file = outline_with(
        Language::Wgsl,
        WGSL_SAMPLE,
        &OutlineOptions { include_fields: true, ..Default::default() },
    );
    let members: Vec<&str> = children_of(&file, "Camera")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(members, vec!["position", "uv"]);

    let position = find(&file, "position");
    assert_eq!(position.kind, NodeKind::Field);
    assert_eq!(position.qualified_name, "Camera.position");
    assert_eq!((position.start, position.end), (2, 2));
    assert_eq!(position.signature, "@location(0) position: vec3<f32>");

    let builtin = find(&file, "clip_position");
    assert_eq!(builtin.qualified_name, "VertexOutput.clip_position");
    assert_eq!(builtin.signature, "@builtin(position) clip_position: vec4<f32>");

    let plain = outline(Language::Wgsl, WGSL_SAMPLE);
    assert!(children_of(&plain, "Camera").is_empty());
}

#[test]
fn wgsl_const_and_alias_are_not_lexed_by_this_grammar() {
    // The bundled WGSL grammar has no `const` / `alias` keyword tokens: both declarations
    // parse as ERROR and are therefore skipped. If the grammar is ever upgraded this test
    // is the tripwire that says "extract them now".
    const SAMPLE: &str = r#"const GAMMA: f32 = 2.2;
alias Vec3 = vec3<f32>;
"#;
    let file = outline(Language::Wgsl, SAMPLE);
    assert!(file.error_count > 0);
    assert!(file.items.is_empty());
    assert!(!has(&file, "GAMMA"));
    assert!(!has(&file, "Vec3"));
}

// --------------------------------------------------------------- GLSL

const GLSL_SAMPLE: &str = r#"#version 450

#define MAX_LIGHTS 8
#define SATURATE(x) clamp(x, 0.0, 1.0)

layout(location = 0) in vec3 a_position;
layout(location = 1) in vec2 a_uv;

layout(std140, binding = 0) uniform Camera {
    mat4 view;
    mat4 projection;
};

struct Light {
    vec4 position;
    vec4 color;
    float intensity;
};

uniform Light lights[MAX_LIGHTS];
const float PI = 3.14159265;

layout(location = 0) out vec4 frag_color;

vec3 shade(vec3 normal, vec3 light_dir) {
    return normal * light_dir;
}

float luminance(vec3 color) { return dot(color, vec3(1.0)); }

void main() {
    frag_color = vec4(shade(vec3(0.0), vec3(1.0)), 1.0);
}
"#;

#[test]
fn glsl_extracts_globals_blocks_structs_and_functions() {
    let file = outline(Language::Glsl, GLSL_SAMPLE);
    assert_eq!(file.language, "glsl");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        top_level_names(&file),
        vec![
            "MAX_LIGHTS",
            "SATURATE",
            "a_position",
            "a_uv",
            "Camera",
            "Light",
            "lights",
            "PI",
            "frag_color",
            "shade",
            "luminance",
            "main",
        ]
    );

    let max_lights = find(&file, "MAX_LIGHTS");
    assert_eq!(max_lights.kind, NodeKind::Macro);
    assert_eq!((max_lights.start, max_lights.end), (3, 3));
    assert_eq!(max_lights.signature, "#define MAX_LIGHTS 8");

    let saturate = find(&file, "SATURATE");
    assert_eq!(saturate.kind, NodeKind::Macro);
    assert_eq!(saturate.signature, "#define SATURATE(x) clamp(x, 0.0, 1.0)");

    let position = find(&file, "a_position");
    assert_eq!(position.kind, NodeKind::Const);
    assert_eq!((position.start, position.end), (6, 6));
    assert_eq!(position.signature, "layout(location = 0) in vec3 a_position");

    // `layout(..) uniform Name { .. }` is an interface block: struct-shaped with fields.
    let camera = find(&file, "Camera");
    assert_eq!(camera.kind, NodeKind::Struct);
    assert_eq!((camera.start, camera.end), (9, 12));
    assert_eq!(camera.signature, "layout(std140, binding = 0) uniform Camera");

    let light = find(&file, "Light");
    assert_eq!(light.kind, NodeKind::Struct);
    assert_eq!((light.start, light.end), (14, 18));
    assert_eq!(light.signature, "struct Light");

    // Declarator chains (arrays, initializers) keep the declared identifier.
    let lights = find(&file, "lights");
    assert_eq!(lights.kind, NodeKind::Const);
    assert_eq!(lights.signature, "uniform Light lights[MAX_LIGHTS]");

    let pi = find(&file, "PI");
    assert_eq!(pi.kind, NodeKind::Const);
    assert_eq!(pi.signature, "const float PI = 3.14159265");

    let frag_color = find(&file, "frag_color");
    assert_eq!(frag_color.signature, "layout(location = 0) out vec4 frag_color");

    let shade = find(&file, "shade");
    assert_eq!(shade.kind, NodeKind::Fn);
    assert_eq!((shade.start, shade.end), (25, 27));
    assert_eq!(shade.signature, "vec3 shade(vec3 normal, vec3 light_dir)");

    let luminance = find(&file, "luminance");
    assert_eq!((luminance.start, luminance.end), (29, 29));
    assert_eq!(luminance.signature, "float luminance(vec3 color)");

    let main = find(&file, "main");
    assert_eq!(main.kind, NodeKind::Fn);
    assert_eq!((main.start, main.end), (31, 33));
    assert_eq!(main.signature, "void main()");
}

#[test]
fn glsl_struct_and_block_fields_respect_include_fields() {
    let file = outline_with(
        Language::Glsl,
        GLSL_SAMPLE,
        &OutlineOptions { include_fields: true, ..Default::default() },
    );
    let block: Vec<&str> = children_of(&file, "Camera")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(block, vec!["view", "projection"]);

    let view = find(&file, "view");
    assert_eq!(view.kind, NodeKind::Field);
    assert_eq!(view.qualified_name, "Camera.view");
    assert_eq!((view.start, view.end), (10, 10));
    assert_eq!(view.signature, "mat4 view");

    let members: Vec<&str> = children_of(&file, "Light")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(members, vec!["position", "color", "intensity"]);
    assert_eq!(find(&file, "intensity").signature, "float intensity");
    assert_eq!(find(&file, "intensity").qualified_name, "Light.intensity");

    let plain = outline(Language::Glsl, GLSL_SAMPLE);
    assert!(children_of(&plain, "Light").is_empty());
}

#[test]
fn empty_and_comment_only_sources_produce_no_items() {
    for (language, source) in [
        (Language::Zig, "// nothing here\n"),
        (Language::Julia, "# nothing here\n"),
        (Language::R, "# nothing here\n"),
        (Language::Wgsl, "// nothing here\n"),
        (Language::Glsl, "// nothing here\n"),
    ] {
        let file = outline(language, source);
        assert!(file.items.is_empty(), "{language:?} produced items");
        assert_eq!(file.error_count, 0, "{language:?} reported parse errors");
    }
}
#[test]
fn julia_signature_variants_keep_types_and_varargs() {
    const SAMPLE: &str = r#"function typed(x::Int)::Int
    return x
end

function vararg(first, rest...)
    return first
end
"#;
    let file = outline(Language::Julia, SAMPLE);
    assert_eq!(file.error_count, 0);
    assert_eq!(find(&file, "typed").signature, "function typed(x::Int)::Int");
    assert_eq!(
        find(&file, "vararg").signature,
        "function vararg(first, rest...)"
    );
    assert_eq!((find(&file, "typed").start, find(&file, "typed").end), (1, 3));
}

#[test]
fn r_assigned_setclass_and_slots_argument() {
    const SAMPLE: &str = r##"Account <- setClass("Account",
  slots = c(balance = "numeric", owner = "character")
)
"##;
    let file = outline_with(
        Language::R,
        SAMPLE,
        &OutlineOptions { include_fields: true, ..Default::default() },
    );
    assert_eq!(file.error_count, 0);

    let account = find(&file, "Account");
    assert_eq!(account.kind, NodeKind::Class);
    assert_eq!(account.signature, "Account <- setClass(\"Account\")");
    assert_eq!((account.start, account.end), (1, 3));

    let slots: Vec<&str> = children_of(&file, "Account")
        .iter()
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(slots, vec!["balance", "owner"]);
    assert_eq!(find_qualified(&file, "Account.balance").signature, "balance = \"numeric\"");
}
