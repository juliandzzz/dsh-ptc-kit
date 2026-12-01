//! Leading docs and attributes belong to the declaration slice they annotate.
//!
//! `item.start` must cover the directly attached attributes/decorators and outer doc
//! comments so `readLines(path, start, end)` and `patchFiles` ranges stay complete,
//! while `item.signature` stays the clean declaration header.

use ptc_kit::lang::Language;
use ptc_kit::model::{OutlineItem, OutlineOptions};
use ptc_kit::outline_source;

fn items(language: Language, source: &str, include_fields: bool) -> Vec<OutlineItem> {
    let options = OutlineOptions {
        include_fields,
        ..Default::default()
    };
    outline_source("fixture", language, source, &options)
        .expect("outline")
        .items
}

fn item<'a>(items: &'a [OutlineItem], qualified: &str) -> &'a OutlineItem {
    items
        .iter()
        .find(|item| item.qualified_name == qualified)
        .unwrap_or_else(|| {
            panic!(
                "missing {qualified} in {:?}",
                items.iter().map(|i| i.qualified_name.as_str()).collect::<Vec<_>>()
            )
        })
}

fn line_of(source: &str, needle: &str) -> usize {
    source
        .lines()
        .position(|line| line.contains(needle))
        .map(|index| index + 1)
        .unwrap_or_else(|| panic!("missing line {needle}"))
}

/// Doc comment text never reaches the signature: it stays the declaration header.
fn assert_clean_signatures(items: &[OutlineItem]) {
    for item in items {
        assert_eq!(item.signature.lines().count(), 1, "{}: multi-line", item.qualified_name);
        assert!(
            !item.signature.contains("///") && !item.signature.contains("/**"),
            "{}: doc text in signature: {:?}",
            item.qualified_name,
            item.signature
        );
    }
}

const RUST_SOURCE: &str = r#"//! Crate-level inner doc, never attached to the first item.

/// Doc for alpha.
#[derive(Debug)]
#[cfg(test)]
pub fn alpha() {}

/// Detached doc, separated by a blank line.

pub fn beta() {}

// Ordinary note, not a doc comment.
pub struct Gamma;

/** Block doc for Delta. */
pub struct Delta;

/*! Inner block doc. */
pub struct Eps;

//// Banner, not a doc comment.
pub struct Zeta;

pub mod inner {
    //! Inner module doc.
    pub fn nested() {}
}

/// Doc for the holder.
pub struct Holder {
    #[serde(skip)]
    /// Field doc.
    pub hidden: u8,
}
"#;

#[test]
fn rust_attributes_and_docs_join_the_slice() {
    let outline = items(Language::Rust, RUST_SOURCE, false);
    assert_clean_signatures(&outline);

    let alpha = item(&outline, "alpha");
    assert_eq!(alpha.start, line_of(RUST_SOURCE, "/// Doc for alpha."));
    assert_eq!(alpha.end, line_of(RUST_SOURCE, "pub fn alpha() {}"));
    assert_eq!(alpha.signature, "pub fn alpha()");

    // A blank line detaches the doc comment.
    assert_eq!(item(&outline, "beta").start, line_of(RUST_SOURCE, "pub fn beta() {}"));
    // Ordinary comments are not doc comments.
    assert_eq!(item(&outline, "Gamma").start, line_of(RUST_SOURCE, "pub struct Gamma;"));
    // `/** */` is an outer doc comment in Rust.
    assert_eq!(item(&outline, "Delta").start, line_of(RUST_SOURCE, "/** Block doc for Delta. */"));
    assert_eq!(item(&outline, "Delta").signature, "pub struct Delta");
    // Inner docs and banners never attach, even without a blank line.
    assert_eq!(item(&outline, "Eps").start, line_of(RUST_SOURCE, "pub struct Eps;"));
    assert_eq!(item(&outline, "Zeta").start, line_of(RUST_SOURCE, "pub struct Zeta;"));
    assert_eq!(
        item(&outline, "inner::nested").start,
        line_of(RUST_SOURCE, "pub fn nested() {}")
    );

    let holder = item(&outline, "Holder");
    assert_eq!(holder.start, line_of(RUST_SOURCE, "/// Doc for the holder."));
    assert_eq!(holder.signature, "pub struct Holder");

    let with_fields = items(Language::Rust, RUST_SOURCE, true);
    assert_clean_signatures(&with_fields);
    let hidden = item(&with_fields, "Holder::hidden");
    assert_eq!(hidden.start, line_of(RUST_SOURCE, "#[serde(skip)]"));
    assert_eq!(hidden.end, line_of(RUST_SOURCE, "pub hidden: u8,"));
    assert_eq!(hidden.signature, "pub hidden: u8");
}

const TS_SOURCE: &str = r#"/** Loads the widget. */
export function load(name: string): void {}

// Plain note, not a doc comment.
export const VERSION = 1;

/** Class doc. */
@Injectable()
export class Widget {
    /** Method doc. */
    probe(id: string): boolean { return true; }
}
"#;

#[test]
fn typescript_jsdoc_attaches_but_plain_comments_do_not() {
    let outline = items(Language::TypeScript, TS_SOURCE, false);
    assert_clean_signatures(&outline);

    let load = item(&outline, "load");
    assert_eq!(load.start, line_of(TS_SOURCE, "/** Loads the widget. */"));
    assert_eq!(load.end, line_of(TS_SOURCE, "export function load(name: string): void {}"));
    assert_eq!(load.signature, "export function load(name: string): void");

    let version = item(&outline, "VERSION");
    assert_eq!(version.start, line_of(TS_SOURCE, "export const VERSION = 1;"));

    let widget = item(&outline, "Widget");
    assert_eq!(widget.start, line_of(TS_SOURCE, "/** Class doc. */"));
    assert_eq!(widget.signature, "export class Widget");

    let probe = item(&outline, "Widget.probe");
    assert_eq!(probe.start, line_of(TS_SOURCE, "/** Method doc. */"));
    assert_eq!(probe.signature, "probe(id: string): boolean");
}

const TS_MEMBER_SOURCE: &str = r#"export class Holder {
    @Input()
    name: string = "";

    /** Handler doc. */
    @HostListener("click")
    onClick(): void {}
}
"#;

#[test]
fn typescript_member_decorators_and_docs_join_the_member_slice() {
    let outline = items(Language::TypeScript, TS_MEMBER_SOURCE, true);
    assert_clean_signatures(&outline);

    let name = item(&outline, "Holder.name");
    assert_eq!(name.start, line_of(TS_MEMBER_SOURCE, "@Input()"));
    assert_eq!(name.signature, "name: string = \"\"");

    let on_click = item(&outline, "Holder.onClick");
    assert_eq!(on_click.start, line_of(TS_MEMBER_SOURCE, "/** Handler doc. */"));
    assert_eq!(on_click.signature, "onClick(): void");
}

const GO_SOURCE: &str = r#"// Package banner, not attached to any declaration.
package demo

// Foo does things.
// Second line of the doc.
func Foo() {}

// Detached note.

func Bar() {}

// Thing documents the type.
type Thing struct {
    // Name documents the field.
    Name string
}
"#;

#[test]
fn go_contiguous_line_comments_attach_but_banners_do_not() {
    let outline = items(Language::Go, GO_SOURCE, false);
    assert_clean_signatures(&outline);

    let foo = item(&outline, "Foo");
    assert_eq!(foo.start, line_of(GO_SOURCE, "// Foo does things."));
    assert_eq!(foo.end, line_of(GO_SOURCE, "func Foo() {}"));
    assert_eq!(foo.signature, "func Foo()");

    assert_eq!(item(&outline, "Bar").start, line_of(GO_SOURCE, "func Bar() {}"));

    let thing = item(&outline, "Thing");
    assert_eq!(thing.start, line_of(GO_SOURCE, "// Thing documents the type."));
    assert_eq!(thing.signature, "type Thing struct");

    // A grouped declaration shares one doc comment, so specs keep their own lines.
    let grouped = r#"// Group doc.
const (
    a = 1
    b = 2
)
"#;
    let grouped_items = items(Language::Go, grouped, false);
    assert_eq!(item(&grouped_items, "a").start, 3);
    assert_eq!(item(&grouped_items, "b").start, 4);

    let with_fields = items(Language::Go, GO_SOURCE, true);
    let name = item(&with_fields, "Thing.Name");
    assert_eq!(name.start, line_of(GO_SOURCE, "// Name documents the field."));
    assert_eq!(name.signature, "Name string");
}

const LEAN_SOURCE: &str = r#"/-- Doc for add_zero.

More text after a blank line inside the doc comment. -/
@[simp]
theorem add_zero (n : Nat) : n + 0 = n := by
  rfl

/-- Detached doc, separated by a blank line. -/

theorem detached : True := trivial

-- Ordinary note, not a doc comment.
theorem noted : True := trivial

/-- Doc for plain. -/
theorem plain : True := trivial

/-- Detached from the attribute group. -/

@[simp]
theorem attr_only : True := trivial
"#;

#[test]
fn lean_doc_comments_and_attributes_join_the_slice() {
    let outline = items(Language::Lean, LEAN_SOURCE, false);
    assert_clean_signatures(&outline);

    let add_zero = item(&outline, "add_zero");
    assert_eq!(add_zero.start, 1);
    assert_eq!(add_zero.end, line_of(LEAN_SOURCE, "  rfl"));
    assert_eq!(add_zero.signature, "theorem add_zero (n : Nat) : n + 0 = n");

    assert_eq!(item(&outline, "detached").start, line_of(LEAN_SOURCE, "theorem detached"));
    assert_eq!(item(&outline, "noted").start, line_of(LEAN_SOURCE, "theorem noted"));
    assert_eq!(item(&outline, "plain").start, line_of(LEAN_SOURCE, "/-- Doc for plain. -/"));
    // The blank line detaches the doc comment, but the attribute line still attaches.
    assert_eq!(
        item(&outline, "attr_only").start,
        line_of(LEAN_SOURCE, "theorem attr_only") - 1
    );
}

#[test]
fn c_family_and_swift_doc_comments_attach_to_declarations() {
    let cpp = r#"/// Doc for connect.
int connect(const char *host);

// Plain note.
int disconnect();
"#;
    let outline = items(Language::Cpp, cpp, false);
    assert_clean_signatures(&outline);
    assert_eq!(item(&outline, "connect").start, 1);
    assert_eq!(item(&outline, "connect").end, 2);
    assert_eq!(item(&outline, "connect").signature, "int connect(const char *host)");
    assert_eq!(item(&outline, "disconnect").start, 5);

    // A doc comment above a template attaches to the template declaration.
    let templated = r#"/** Doc for Box. */
template <typename T>
class Box {
};
"#;
    let outline = items(Language::Cpp, templated, false);
    let boxed = item(&outline, "Box");
    assert_eq!(boxed.start, 1);
    assert_eq!(boxed.signature, "template <typename T> class Box");

    let csharp = r#"/// <summary>Doc for Widget.</summary>
[Obsolete]
public class Widget
{
    /// <summary>Doc for Run.</summary>
    public int Run() => 0;
}
"#;
    let outline = items(Language::CSharp, csharp, false);
    assert_clean_signatures(&outline);
    let widget = item(&outline, "Widget");
    assert_eq!(widget.start, 1);
    // Attributes stay part of the C# header; only the XML doc is kept out of the signature.
    assert!(widget.signature.ends_with("public class Widget"), "{}", widget.signature);
    assert_eq!(item(&outline, "Widget.Run").start, 5);

    let java = r#"/** Javadoc for Thing. */
@Deprecated
public class Thing {
    /** Javadoc for run. */
    @Override
    public int run() { return 0; }
}
"#;
    let outline = items(Language::Java, java, false);
    assert_clean_signatures(&outline);
    let thing = item(&outline, "Thing");
    assert_eq!(thing.start, 1);
    assert!(thing.signature.ends_with("public class Thing"), "{}", thing.signature);
    let run = item(&outline, "Thing.run");
    assert_eq!(run.start, 4);
    assert!(run.signature.ends_with("public int run()"), "{}", run.signature);

    let swift = r#"/// Doc for Widget.
@MainActor
public struct Widget {
    /// Doc for run.
    public func run() -> Int { 0 }
}

// Plain note.
public struct Other {}
"#;
    let outline = items(Language::Swift, swift, false);
    assert_clean_signatures(&outline);
    let widget = item(&outline, "Widget");
    assert_eq!(widget.start, 1);
    assert!(widget.signature.ends_with("public struct Widget"), "{}", widget.signature);
    assert_eq!(item(&outline, "Widget.run").start, 4);
    assert_eq!(item(&outline, "Other").start, 9);
}

#[test]
fn python_decorators_attach_and_plain_comments_do_not() {
    let source = r#"# Plain note.
def plain() -> None:
    pass

@decorator
def decorated() -> None:
    pass
"#;
    let outline = items(Language::Python, source, false);
    assert_clean_signatures(&outline);

    assert_eq!(item(&outline, "plain").start, 2);
    let decorated = item(&outline, "decorated");
    assert_eq!(decorated.start, 5);
    assert_eq!(decorated.signature, "def decorated() -> None");
}
