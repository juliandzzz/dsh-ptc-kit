use ptc_kit::format::render_outline;
use ptc_kit::lang::Language;
use ptc_kit::model::{FileOutline, NodeKind, OutlineItem, OutlineOptions};
use ptc_kit::outline_source;

const ELIXIR_SAMPLE: &str = r#"defmodule MyApp.Accounts do
  @moduledoc """
  Accounts context.
  """

  @type id :: integer()
  @typep secret :: binary()
  @opaque token :: binary()

  @callback fetch(id()) :: {:ok, term()} | {:error, term()}

  defstruct [:name, :email]

  @doc """
  Creates a user.
  """
  @spec create(map()) :: {:ok, term()}
  def create(attrs) do
    {:ok, attrs}
  end

  @doc "Normalizes a value."
  defp normalize(value), do: value

  defmacro sigil(x) do
    x
  end

  defmacrop hidden(x), do: x

  def guarded(x) when is_integer(x) do
    x
  end

  defprotocol Runnable do
    def run(t)
  end

  defimpl Runnable, for: Map do
    def run(map), do: map
  end

  defmodule Nested do
    def hello, do: :world
  end
end"#;

const HASKELL_SAMPLE: &str = r#"module Data.Widget
  ( Widget(..)
  , mkWidget
  ) where

import Data.Text (Text)

-- | A widget record.
data Widget = Widget
  { widgetName :: Text
  , widgetSize :: Int
  }

data Color = Red | Green | Blue

newtype WidgetId = WidgetId Int

type Alias = Widget

class Render a where
  render :: a -> Text

instance Render Widget where
  render w = widgetName w

-- | Build one.
mkWidget :: Text -> Int -> Widget
mkWidget name size = Widget name size

helper :: Int -> Int
helper x = x + 1

main :: IO ()
main = pure ()

answer = 42 :: Int"#;

const OCAML_SAMPLE: &str = r#"(** Failure carries a message. *)
exception Failure of string

type color = Red | Green

type point = { x: int; y: int }

let origin = { x = 0; y = 0 }

let add a b = a + b

let rec fact n = if n <= 1 then 1 else n * fact (n - 1)

external caml_foo : int -> int = "caml_foo"

module Inner = struct
  let x = 1

  let f y = y + 1

  type t = int
end

module type Store = sig
  val load : string -> string
  type t
  val empty : t
  module Repo : sig
    val size : int
  end
end

class counter = object
  val mutable n = 0
  method incr = n <- n + 1
  method get = n
end"#;

const OCAML_INTERFACE_SAMPLE: &str = r#"(** Public API. *)
exception Not_found

type t

type color = Red | Green

val x : int

val f : int -> int

external caml_foo : int -> int = "caml_foo"

module Inner : sig
  val y : int
end

module type Store = sig
  type t
  val g : t -> t
end

class type counter = object
  method incr : unit
end"#;

const ELIXIR_EDGE: &str = r#"defmodule Edge do
  # plain comments never extend a span
  def one, do: 1

  defstruct name: nil, email: nil, role: :user

  @doc false
  def two(x) when is_binary(x), do: x

  @type result :: {:ok, map()} | {:error, term()}
end"#;

const HASKELL_EDGE: &str = r#"module Edge where

-- plain separator, not documentation
helper :: Int -> Int
helper x = x

long
  :: Int
  -> Int
long x = x

data Shape
  = Circle Double
  | Rect Double Double
  deriving (Show)

instance Eq Shape where
  Circle a == Circle b = a == b
  _ == _ = False"#;

const OCAML_EDGE: &str = r#"(* plain comments never extend a span *)
let dup x = x * 2

let a = 1 and b = 2

let scale : int -> int = fun x -> x * 3

type first = A and second = B

let () = print_endline "side effect""#;

fn outline(path: &str, language: Language, source: &str) -> FileOutline {
    outline_source(path, language, source, &OutlineOptions::default()).expect("outline")
}

fn outline_fields(path: &str, language: Language, source: &str) -> FileOutline {
    let options = OutlineOptions {
        include_fields: true,
        ..Default::default()
    };
    outline_source(path, language, source, &options).expect("outline")
}

fn find<'a>(file: &'a FileOutline, qualified_name: &str) -> &'a OutlineItem {
    file.items
        .iter()
        .find(|item| item.qualified_name == qualified_name)
        .unwrap_or_else(|| panic!("missing {qualified_name:?} in {:?}", rows(file)))
}

fn find_kind<'a>(file: &'a FileOutline, qualified_name: &str, kind: NodeKind) -> &'a OutlineItem {
    file.items
        .iter()
        .find(|item| item.qualified_name == qualified_name && item.kind == kind)
        .unwrap_or_else(|| panic!("missing {kind:?} {qualified_name:?} in {:?}", rows(file)))
}

/// One compact row per item: indented kind, qualified name, span, privacy, then signature.
fn rows(file: &FileOutline) -> Vec<String> {
    file.items
        .iter()
        .map(|item| {
            format!(
                "{}{} {} {}..{}{} | {}",
                "  ".repeat(item.depth),
                item.kind.as_str(),
                item.qualified_name,
                item.start,
                item.end,
                if item.public { "" } else { " private" },
                item.signature
            )
        })
        .collect()
}

fn span(item: &OutlineItem) -> (usize, usize) {
    (item.start, item.end)
}
/// Field descendants of one parent, in outline order.
fn descendants<'a>(file: &'a FileOutline, parent: &str) -> Vec<(&'a str, &'a str)> {
    file.items
        .iter()
        .filter(|item| item.parent.as_deref() == Some(parent) && item.kind == NodeKind::Field)
        .map(|item| (item.name.as_str(), item.signature.as_str()))
        .collect()
}
// ---------------------------------------------------------------- Elixir

#[test]
fn elixir_outline_covers_modules_types_callbacks_and_definitions() {
    let file = outline("lib/accounts.ex", Language::Elixir, ELIXIR_SAMPLE);
    assert_eq!(file.language, "ex");
    assert_eq!(file.error_count, 0);
    assert_eq!(file.total_lines, 46);
    assert!(!file.unsupported);

    let expected = vec![
        "mod MyApp.Accounts 1..46 | defmodule MyApp.Accounts",
        "  type MyApp.Accounts.id 6..6 | @type id :: integer()",
        "  type MyApp.Accounts.secret 7..7 private | @typep secret :: binary()",
        "  type MyApp.Accounts.token 8..8 | @opaque token :: binary()",
        "  method MyApp.Accounts.fetch 10..10 | @callback fetch(id()) :: {:ok, term()} | {:error, term()}",
        "  struct MyApp.Accounts.defstruct 12..12 | defstruct [:name, :email]",
        "  fn MyApp.Accounts.create 14..20 | def create(attrs)",
        "  fn MyApp.Accounts.normalize 22..23 private | defp normalize(value)",
        "  macro MyApp.Accounts.sigil 25..27 | defmacro sigil(x)",
        "  macro MyApp.Accounts.hidden 29..29 private | defmacrop hidden(x)",
        "  fn MyApp.Accounts.guarded 31..33 | def guarded(x) when is_integer(x)",
        "  trait MyApp.Accounts.Runnable 35..37 | defprotocol Runnable",
        "    method MyApp.Accounts.Runnable.run 36..36 | def run(t)",
        "  impl MyApp.Accounts.Runnable 39..41 | defimpl Runnable, for: Map",
        "    method MyApp.Accounts.Runnable.run 40..40 | def run(map)",
        "  mod MyApp.Accounts.Nested 43..45 | defmodule Nested",
        "    fn MyApp.Accounts.Nested.hello 44..44 | def hello",
    ];
    assert_eq!(rows(&file), expected);

    let module = find(&file, "MyApp.Accounts");
    assert_eq!(module.parent, None);
    assert_eq!(module.depth, 0);
    assert!(module.public);
    assert!(module.start_ref.starts_with("1#"));
    assert!(module.end_ref.starts_with("46#"));

    let hello = find(&file, "MyApp.Accounts.Nested.hello");
    assert_eq!(hello.parent.as_deref(), Some("MyApp.Accounts.Nested"));
    assert_eq!(hello.depth, 2);
    assert_eq!(find(&file, "MyApp.Accounts.secret").kind, NodeKind::Type);
    assert!(!find(&file, "MyApp.Accounts.secret").public);
    assert_eq!(find(&file, "MyApp.Accounts.fetch").kind, NodeKind::Method);
}

#[test]
fn elixir_definitions_attach_doc_and_spec_attributes() {
    let file = outline("lib/accounts.ex", Language::Elixir, ELIXIR_SAMPLE);
    // `@doc` + `@spec` are contiguous with the `def` they document.
    assert_eq!(span(find(&file, "MyApp.Accounts.create")), (14, 20));
    assert_eq!(span(find(&file, "MyApp.Accounts.normalize")), (22, 23));
    // Attribute declarations own their lines instead of chaining into each other.
    assert_eq!(span(find(&file, "MyApp.Accounts.id")), (6, 6));
    assert_eq!(span(find(&file, "MyApp.Accounts.secret")), (7, 7));
    assert_eq!(span(find(&file, "MyApp.Accounts.token")), (8, 8));

    let edge = outline("lib/edge.ex", Language::Elixir, ELIXIR_EDGE);
    assert_eq!(edge.error_count, 0);
    // A plain `#` comment is not documentation in Elixir; `@doc` is.
    assert_eq!(span(find(&edge, "Edge.one")), (3, 3));
    assert_eq!(find(&edge, "Edge.one").signature, "def one");
    assert_eq!(span(find(&edge, "Edge.two")), (7, 8));
    assert_eq!(find(&edge, "Edge.result").signature, "@type result :: {:ok, map()} | {:error, term()}");
}

#[test]
fn elixir_protocol_impl_and_nested_module_nesting() {
    let file = outline("lib/accounts.ex", Language::Elixir, ELIXIR_SAMPLE);
    let protocol = find_kind(&file, "MyApp.Accounts.Runnable", NodeKind::Trait);
    assert_eq!(span(protocol), (35, 37));
    assert_eq!(protocol.signature, "defprotocol Runnable");
    let implementation = find_kind(&file, "MyApp.Accounts.Runnable", NodeKind::Impl);
    assert_eq!(span(implementation), (39, 41));
    assert_eq!(implementation.signature, "defimpl Runnable, for: Map");

    let methods: Vec<(String, &str)> = file
        .items
        .iter()
        .filter(|item| item.parent.as_deref() == Some("MyApp.Accounts.Runnable"))
        .map(|item| (item.name.clone(), item.signature.as_str()))
        .collect();
    assert_eq!(
        methods,
        vec![
            ("run".to_string(), "def run(t)"),
            ("run".to_string(), "def run(map)"),
        ]
    );
    assert!(file.items.iter().filter(|item| item.parent.as_deref() == Some("MyApp.Accounts.Runnable")).all(|item| item.kind == NodeKind::Method));

    let nested = find(&file, "MyApp.Accounts.Nested");
    assert_eq!(nested.kind, NodeKind::Module);
    assert_eq!(nested.signature, "defmodule Nested");
    assert_eq!(find(&file, "MyApp.Accounts.Nested.hello").kind, NodeKind::Fn);
    assert_eq!(find(&file, "MyApp.Accounts.Nested.hello").signature, "def hello");
}

#[test]
fn elixir_defstruct_fields_follow_include_fields() {
    let plain = outline("lib/accounts.ex", Language::Elixir, ELIXIR_SAMPLE);
    assert!(!plain.items.iter().any(|item| item.kind == NodeKind::Field));

    let file = outline_fields("lib/accounts.ex", Language::Elixir, ELIXIR_SAMPLE);
    let fields: Vec<(&str, &str)> = file
        .items
        .iter()
        .filter(|item| item.parent.as_deref() == Some("MyApp.Accounts.defstruct"))
        .map(|item| (item.name.as_str(), item.signature.as_str()))
        .collect();
    assert_eq!(fields, vec![("name", "name"), ("email", "email")]);

    // Keyword form: `defstruct name: nil, ...` yields one field per pair.
    let edge = outline_fields("lib/edge.ex", Language::Elixir, ELIXIR_EDGE);
    let keywords: Vec<(&str, &str)> = edge
        .items
        .iter()
        .filter(|item| item.parent.as_deref() == Some("Edge.defstruct"))
        .map(|item| (item.name.as_str(), item.signature.as_str()))
        .collect();
    assert_eq!(
        keywords,
        vec![("name", "name: nil"), ("email", "email: nil"), ("role", "role: :user")]
    );
}

#[test]
fn elixir_public_and_depth_filters() {
    let public = outline_source(
        "lib/accounts.ex",
        Language::Elixir,
        ELIXIR_SAMPLE,
        &OutlineOptions {
            public_only: true,
            ..Default::default()
        },
    )
    .expect("public only");
    let names: Vec<&str> = public.items.iter().map(|item| item.qualified_name.as_str()).collect();
    assert!(names.contains(&"MyApp.Accounts"));
    assert!(names.contains(&"MyApp.Accounts.create"));
    assert!(names.contains(&"MyApp.Accounts.Nested.hello"));
    assert!(!names.contains(&"MyApp.Accounts.normalize"));
    assert!(!names.contains(&"MyApp.Accounts.hidden"));
    assert!(!names.contains(&"MyApp.Accounts.secret"));

    let shallow = outline_source(
        "lib/accounts.ex",
        Language::Elixir,
        ELIXIR_SAMPLE,
        &OutlineOptions {
            max_depth: Some(0),
            ..Default::default()
        },
    )
    .expect("depth 0");
    let shallow_names: Vec<&str> = shallow.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(shallow_names, vec!["MyApp.Accounts"]);
}

// ---------------------------------------------------------------- Haskell

#[test]
fn haskell_outline_covers_module_data_class_instance_and_functions() {
    let file = outline("src/Data/Widget.hs", Language::Haskell, HASKELL_SAMPLE);
    assert_eq!(file.language, "hs");
    assert_eq!(file.error_count, 0);
    assert_eq!(file.total_lines, 36);

    let expected = vec![
        "mod Data.Widget 1..4 | module Data.Widget",
        "struct Widget 8..12 | data Widget = Widget { widgetName :: Text, widgetSize :: Int }",
        "enum Color 14..14 | data Color = Red | Green | Blue",
        "struct WidgetId 16..16 | newtype WidgetId = WidgetId Int",
        "type Alias 18..18 | type Alias = Widget",
        "trait Render 20..21 | class Render a",
        "  method Render.render 21..21 | render :: a -> Text",
        "impl Widget 23..24 | instance Render Widget",
        "  method Widget.render 24..24 | render w",
        "fn mkWidget 26..28 | mkWidget :: Text -> Int -> Widget",
        "fn helper 30..31 | helper :: Int -> Int",
        "fn main 33..34 | main :: IO ()",
        "const answer 36..36 | answer = 42 :: Int",
    ];
    assert_eq!(rows(&file), expected);

    let module = find(&file, "Data.Widget");
    assert_eq!(module.kind, NodeKind::Module);
    assert_eq!(module.parent, None);
    assert!(module.public);
    assert_eq!(find(&file, "Color").kind, NodeKind::Enum);
    assert_eq!(find(&file, "WidgetId").kind, NodeKind::Struct);
    assert_eq!(find(&file, "Alias").kind, NodeKind::Type);
    assert_eq!(find(&file, "Render").kind, NodeKind::Trait);
    let instance = find_kind(&file, "Widget", NodeKind::Impl);
    assert_eq!(instance.signature, "instance Render Widget");
    assert_eq!(span(instance), (23, 24));
    assert_eq!(find(&file, "Render.render").parent.as_deref(), Some("Render"));
    assert_eq!(find(&file, "Widget.render").parent.as_deref(), Some("Widget"));
}

#[test]
fn haskell_signatures_coalesce_with_definitions() {
    let file = outline("src/Data/Widget.hs", Language::Haskell, HASKELL_SAMPLE);
    // The `-- |` haddock above the signature is part of the function.
    let mk_widget = find(&file, "mkWidget");
    assert_eq!(span(mk_widget), (26, 28));
    assert_eq!(mk_widget.kind, NodeKind::Fn);
    assert_eq!(mk_widget.signature, "mkWidget :: Text -> Int -> Widget");
    // A signature without parameters stays coalesced with the `bind` below it.
    let main = find(&file, "main");
    assert_eq!(span(main), (33, 34));
    assert_eq!(main.signature, "main :: IO ()");
    assert_eq!(find(&file, "answer").kind, NodeKind::Const);

    let edge = outline("src/Edge.hs", Language::Haskell, HASKELL_EDGE);
    assert_eq!(edge.error_count, 0);
    // A plain `--` separator is not documentation.
    assert_eq!(span(find(&edge, "helper")), (4, 5));
    // Multi-line signatures collapse to one line and still merge with the definition.
    let long = find(&edge, "long");
    assert_eq!(span(long), (7, 10));
    assert_eq!(long.signature, "long :: Int -> Int");
}

#[test]
fn haskell_record_fields_and_enum_variants_follow_include_fields() {
    let plain = outline("src/Data/Widget.hs", Language::Haskell, HASKELL_SAMPLE);
    assert!(!plain.items.iter().any(|item| item.kind == NodeKind::Field));

    let file = outline_fields("src/Data/Widget.hs", Language::Haskell, HASKELL_SAMPLE);
    let record: Vec<(&str, &str)> = descendants(&file, "Widget");
    assert_eq!(
        record,
        vec![("widgetName", "widgetName :: Text"), ("widgetSize", "widgetSize :: Int")]
    );
    let variants: Vec<(&str, &str)> = descendants(&file, "Color");
    assert_eq!(
        variants,
        vec![("Red", "Red"), ("Green", "Green"), ("Blue", "Blue")]
    );
}

#[test]
fn haskell_edge_deriving_and_infix_methods() {
    let file = outline_fields("src/Edge.hs", Language::Haskell, HASKELL_EDGE);
    // `deriving` is not part of the declaration signature.
    let shape = find(&file, "Shape");
    assert_eq!(shape.kind, NodeKind::Enum);
    assert_eq!(shape.signature, "data Shape = Circle Double | Rect Double Double");
    assert_eq!(span(shape), (12, 15));

    let instance = file
        .items
        .iter()
        .find(|item| item.kind == NodeKind::Impl)
        .expect("instance");
    assert_eq!(instance.name, "Shape");
    assert_eq!(instance.signature, "instance Eq Shape");
    // Infix definitions take the operator as their name.
    let operators: Vec<&str> = file
        .items
        .iter()
        .filter(|item| item.kind == NodeKind::Method)
        .map(|item| item.name.as_str())
        .collect();
    assert_eq!(operators, vec!["==", "=="]);
}

// ------------------------------------------------------------------ OCaml

#[test]
fn ocaml_outline_covers_types_values_modules_and_classes() {
    let file = outline("lib/store.ml", Language::Ocaml, OCAML_SAMPLE);
    assert_eq!(file.language, "ml");
    assert_eq!(file.error_count, 0);
    assert_eq!(file.total_lines, 37);

    let expected = vec![
        "enum Failure 1..2 | exception Failure of string",
        "type color 4..4 | type color = Red | Green",
        "type point 6..6 | type point = { x: int; y: int }",
        "const origin 8..8 | let origin",
        "fn add 10..10 | let add a b",
        "fn fact 12..12 | let rec fact n",
        "fn caml_foo 14..14 | external caml_foo : int -> int = \"caml_foo\"",
        "mod Inner 16..22 | module Inner",
        "  const Inner.x 17..17 | let x",
        "  fn Inner.f 19..19 | let f y",
        "  type Inner.t 21..21 | type t",
        "interface Store 24..31 | module type Store",
        "  fn Store.load 25..25 | val load : string -> string",
        "  type Store.t 26..26 | type t",
        "  const Store.empty 27..27 | val empty : t",
        "  mod Store.Repo 28..30 | module Repo",
        "    const Store.Repo.size 29..29 | val size : int",
        "class counter 33..37 | class counter",
        "  method counter.incr 35..35 | method incr",
        "  method counter.get 36..36 | method get",
    ];
    assert_eq!(rows(&file), expected);

    // The `(** ... *)` doc comment is part of the exception span.
    let failure = find(&file, "Failure");
    assert_eq!(span(failure), (1, 2));
    assert_eq!(failure.kind, NodeKind::Enum);
    assert_eq!(find(&file, "Inner").kind, NodeKind::Module);
    assert_eq!(find(&file, "Store").kind, NodeKind::Interface);
    assert_eq!(find(&file, "counter").kind, NodeKind::Class);
    assert_eq!(find(&file, "Store.Repo.size").depth, 2);
}

#[test]
fn ocaml_bindings_docs_and_function_values() {
    let file = outline("lib/edge.ml", Language::Ocaml, OCAML_EDGE);
    assert_eq!(file.error_count, 0);
    // Plain `(* *)` comments are not documentation.
    assert_eq!(span(find(&file, "dup")), (2, 2));
    assert_eq!(find(&file, "dup").signature, "let dup x");
    // `let a = 1 and b = 2` yields one node per binding.
    assert_eq!(find(&file, "a").kind, NodeKind::Const);
    assert_eq!(find(&file, "b").kind, NodeKind::Const);
    assert_eq!(find(&file, "a").signature, "let a");
    assert_eq!(find(&file, "b").signature, "and b");
    // A function value is a function even without syntactic parameters.
    assert_eq!(find(&file, "scale").kind, NodeKind::Fn);
    assert_eq!(find(&file, "scale").signature, "let scale : int -> int");
    // Tuple-unit bindings carry no useful name and are dropped.
    assert!(!file.items.iter().any(|item| item.name == "()"));
    // `and` type bindings stay separate and keep their keyword.
    assert_eq!(find(&file, "first").signature, "type first = A");
    assert_eq!(find(&file, "second").signature, "and second = B");
}

#[test]
fn ocaml_type_fields_and_object_state_follow_include_fields() {
    let plain = outline("lib/store.ml", Language::Ocaml, OCAML_SAMPLE);
    assert!(!plain.items.iter().any(|item| item.kind == NodeKind::Field));

    let file = outline_fields("lib/store.ml", Language::Ocaml, OCAML_SAMPLE);
    assert_eq!(
        descendants(&file, "color"),
        vec![("Red", "Red"), ("Green", "Green")]
    );
    assert_eq!(
        descendants(&file, "point"),
        vec![("x", "x: int"), ("y", "y: int")]
    );
    assert_eq!(descendants(&file, "counter"), vec![("n", "val mutable n = 0")]);
}

#[test]
fn ocaml_interface_extracts_val_and_class_type() {
    let file = outline("lib/store.mli", Language::OcamlInterface, OCAML_INTERFACE_SAMPLE);
    assert_eq!(file.language, "mli");
    assert_eq!(file.error_count, 0);
    assert_eq!(file.total_lines, 25);

    let expected = vec![
        "enum Not_found 1..2 | exception Not_found",
        "type t 4..4 | type t",
        "type color 6..6 | type color = Red | Green",
        "const x 8..8 | val x : int",
        "fn f 10..10 | val f : int -> int",
        "fn caml_foo 12..12 | external caml_foo : int -> int = \"caml_foo\"",
        "mod Inner 14..16 | module Inner",
        "  const Inner.y 15..15 | val y : int",
        "interface Store 18..21 | module type Store",
        "  type Store.t 19..19 | type t",
        "  fn Store.g 20..20 | val g : t -> t",
        "class counter 23..25 | class type counter",
        "  method counter.incr 24..24 | method incr : unit",
    ];
    assert_eq!(rows(&file), expected);

    // `val` is a function only when its type is a function type.
    assert_eq!(find(&file, "x").kind, NodeKind::Const);
    assert_eq!(find(&file, "f").kind, NodeKind::Fn);
    assert_eq!(find(&file, "counter").kind, NodeKind::Class);
}

#[test]
fn ocaml_depth_filter_stops_at_nested_modules() {
    let shallow = outline_source(
        "lib/store.ml",
        Language::Ocaml,
        OCAML_SAMPLE,
        &OutlineOptions {
            max_depth: Some(1),
            ..Default::default()
        },
    )
    .expect("depth 1");
    let names: Vec<&str> = shallow.items.iter().map(|item| item.qualified_name.as_str()).collect();
    assert!(names.contains(&"Store.Repo"));
    assert!(!names.contains(&"Store.Repo.size"));
    assert!(names.contains(&"counter.incr"));
}

#[test]
fn functional_languages_render_and_serialize() {
    let elixir = outline("lib/accounts.ex", Language::Elixir, ELIXIR_SAMPLE);
    let rendered = render_outline(&elixir);
    assert!(rendered.contains("defmodule MyApp.Accounts"));
    assert!(rendered.contains("def create(attrs)"));

    let haskell = outline("src/Data/Widget.hs", Language::Haskell, HASKELL_SAMPLE);
    let rendered = render_outline(&haskell);
    assert!(rendered.contains("module Data.Widget"));
    assert!(rendered.contains("mkWidget :: Text -> Int -> Widget"));

    let ocaml = outline("lib/store.ml", Language::Ocaml, OCAML_SAMPLE);
    assert!(render_outline(&ocaml).contains("let rec fact n"));

    let json = serde_json::to_string(&ocaml).expect("serialize");
    assert!(json.contains("\"kind\":\"interface\"") || json.contains("\"kind\":\"mod\""));
    assert!(json.contains("\"ref\":"));
}
