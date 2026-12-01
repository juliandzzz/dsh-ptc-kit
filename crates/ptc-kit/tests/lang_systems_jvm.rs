use std::path::Path;

use ptc_kit::lang::Language;
use ptc_kit::model::{NodeKind, OutlineItem, OutlineOptions};
use ptc_kit::outline_source;

fn items(language: Language, source: &str, include_fields: bool) -> Vec<OutlineItem> {
    let options = OutlineOptions {
        include_fields,
        ..Default::default()
    };
    outline_source("test", language, source, &options)
        .expect("outline")
        .items
}

fn public_items(language: Language, source: &str) -> Vec<OutlineItem> {
    let options = OutlineOptions {
        public_only: true,
        ..Default::default()
    };
    outline_source("test", language, source, &options)
        .expect("outline")
        .items
}

fn names(items: &[OutlineItem]) -> Vec<&str> {
    items.iter().map(|item| item.qualified_name.as_str()).collect()
}

fn item<'a>(items: &'a [OutlineItem], qualified: &str) -> &'a OutlineItem {
    items
        .iter()
        .find(|item| item.qualified_name == qualified)
        .unwrap_or_else(|| panic!("missing {qualified}; have {:?}", names(items)))
}

fn assert_kind_public(items: &[OutlineItem], qualified: &str, kind: NodeKind, public: bool) {
    let found = item(items, qualified);
    assert_eq!(found.kind, kind, "{qualified} kind");
    assert_eq!(found.public, public, "{qualified} public");
}

#[test]
fn c_types_macros_and_linkage() {
    let source = r#"#define MAX(a, b) ((a) > (b) ? (a) : (b))
#define VERSION 3
typedef struct Point { int x; int y; } Point;
typedef enum { RED, GREEN } Color;
typedef unsigned long ulong_t;
static int helper(int x) { return x + 1; }
int shared_lookup(const char *name);
struct Forward;
"#;
    let outline = items(Language::C, source, false);
    assert_eq!(
        names(&outline),
        vec!["MAX", "VERSION", "Point", "Color", "ulong_t", "helper", "shared_lookup"]
    );
    assert_kind_public(&outline, "MAX", NodeKind::Macro, true);
    assert_kind_public(&outline, "VERSION", NodeKind::Macro, true);
    assert_kind_public(&outline, "Point", NodeKind::Struct, true);
    assert_kind_public(&outline, "Color", NodeKind::Enum, true);
    assert_kind_public(&outline, "ulong_t", NodeKind::Type, true);
    assert_kind_public(&outline, "helper", NodeKind::Fn, false);
    assert_kind_public(&outline, "shared_lookup", NodeKind::Fn, true);
    assert_eq!(item(&outline, "helper").start, 6);
    assert_eq!(item(&outline, "helper").end, 6);

    let with_fields = items(Language::C, source, true);
    assert_kind_public(&with_fields, "Point::x", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Point::y", NodeKind::Field, true);
    assert_eq!(item(&with_fields, "Point::x").start, 3);

    let public_only = public_items(Language::C, source);
    assert_eq!(
        names(&public_only),
        vec!["MAX", "VERSION", "Point", "Color", "ulong_t", "shared_lookup"]
    );
}

#[test]
fn cpp_namespaces_access_specifiers_and_prototypes() {
    let source = r#"namespace engine {
class Widget : public Base {
public:
    Widget();
    ~Widget();
    void draw(int scale) const;
    static Widget make();
    int operator+(const Widget &other) const;
    template <typename T>
    T cast() const { return T{}; }
protected:
    void protect();
private:
    int value_;
    struct Impl { int slot; };
};
struct Config { int width; int height; };
enum class Mode { Fast, Safe };
union Value { int i; float f; };
}
template <typename T>
class Box {
    T item;
};
template <typename T>
T clamp(T value) { return value; }
using Alias = engine::Widget;
typedef void (*Callback)(int);
#define LIMIT 16
int engine::free_fn(int x) { return x; }
char *cursor_name(int x);
int (*handler)(int);
int &reference_name(int x);
"#;
    let outline = items(Language::Cpp, source, false);
    assert_eq!(
        names(&outline),
        vec![
            "engine",
            "engine::Widget",
            "engine::Widget::Widget",
            "engine::Widget::~Widget",
            "engine::Widget::draw",
            "engine::Widget::make",
            "engine::Widget::operator+",
            "engine::Widget::cast",
            "engine::Widget::protect",
            "engine::Widget::Impl",
            "engine::Config",
            "engine::Mode",
            "engine::Value",
            "Box",
            "clamp",
            "Alias",
            "Callback",
            "LIMIT",
            "engine::free_fn",
            "cursor_name",
            "reference_name",
        ]
    );
    assert_kind_public(&outline, "engine", NodeKind::Module, true);
    assert_kind_public(&outline, "engine::Widget", NodeKind::Class, true);
    assert_kind_public(&outline, "engine::Widget::Widget", NodeKind::Method, true);
    assert_kind_public(&outline, "engine::Widget::~Widget", NodeKind::Method, true);
    assert_kind_public(&outline, "engine::Widget::draw", NodeKind::Method, true);
    assert_eq!(item(&outline, "engine::Widget::draw").signature, "void draw(int scale) const");
    assert_kind_public(&outline, "engine::Widget::make", NodeKind::Method, true);
    assert_kind_public(&outline, "engine::Widget::operator+", NodeKind::Method, true);
    assert_kind_public(&outline, "engine::Widget::protect", NodeKind::Method, false);
    assert_kind_public(&outline, "engine::Widget::Impl", NodeKind::Struct, false);
    assert_kind_public(&outline, "engine::Value", NodeKind::Struct, true);
    assert_kind_public(&outline, "engine::free_fn", NodeKind::Method, true);
    assert_kind_public(&outline, "cursor_name", NodeKind::Fn, true);
    assert_eq!(item(&outline, "cursor_name").signature, "char *cursor_name(int x)");
    assert_kind_public(&outline, "reference_name", NodeKind::Fn, true);
    assert_eq!(item(&outline, "reference_name").signature, "int &reference_name(int x)");
    // Function-pointer variables are fields, not functions.
    assert!(!names(&outline).contains(&"handler"));

    let with_fields = items(Language::Cpp, source, true);
    assert_kind_public(&with_fields, "engine::Widget::value_", NodeKind::Field, false);
    assert_eq!(item(&with_fields, "engine::Widget::value_").signature, "int value_");
    assert_kind_public(&with_fields, "engine::Widget::Impl::slot", NodeKind::Field, true);
    assert_kind_public(&with_fields, "engine::Config::width", NodeKind::Field, true);
    assert_kind_public(&with_fields, "engine::Mode::Fast", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Box::item", NodeKind::Field, false);

    let public_only = public_items(Language::Cpp, source);
    assert!(!names(&public_only).contains(&"engine::Widget::protect"));
    assert!(!names(&public_only).contains(&"engine::Widget::value_"));
    assert!(names(&public_only).contains(&"engine::Widget::make"));
}

#[test]
fn cpp_templates_keep_header_and_span() {
    let source = r#"template <typename T>
class Box {
    T item;
};
template <typename T>
T clamp(T value) { return value; }
template <typename T>
T identity(T value);
"#;
    let outline = items(Language::Cpp, source, false);
    assert_eq!(names(&outline), vec!["Box", "clamp", "identity"]);
    assert_eq!(item(&outline, "Box").signature, "template <typename T> class Box");
    assert_eq!(item(&outline, "Box").start, 1);
    assert_eq!(item(&outline, "Box").end, 4);
    assert_eq!(item(&outline, "clamp").signature, "template <typename T> T clamp(T value)");
    assert_eq!(item(&outline, "clamp").start, 5);
    assert_eq!(item(&outline, "identity").start, 7);
    assert_kind_public(&outline, "Box", NodeKind::Class, true);
    assert_kind_public(&outline, "clamp", NodeKind::Fn, true);
}

#[test]
fn cpp_header_prototypes() {
    let source = r#"#pragma once
namespace net {
int connect(const char *host, int port);
}

class Session {
public:
    explicit Session(int fd);
    int fd() const;
    static Session *create();
};
"#;
    assert_eq!(Language::from_path(Path::new("include/net.h")), Some(Language::Cpp));
    let outline = items(Language::Cpp, source, false);
    assert_eq!(
        names(&outline),
        vec!["net", "net::connect", "Session", "Session::Session", "Session::fd", "Session::create"]
    );
    assert_kind_public(&outline, "net::connect", NodeKind::Fn, true);
    assert_eq!(item(&outline, "net::connect").signature, "int connect(const char *host, int port)");
    assert_kind_public(&outline, "Session::create", NodeKind::Method, true);
}

#[test]
fn csharp_types_members_and_visibility() {
    let source = r#"namespace Shop.Core;

public interface IShape
{
    double Area();
    string Name { get; }
}

public record Point(int X, int Y);

public enum Color { Red, Green }

public delegate void Handler(int code);

public class Widget : IShape
{
    private int _id;
    private string _label;
    public int Size { get; set; }
    public string Name => _label;
    private int Secret { get; set; }

    public Widget(int id) { _id = id; }
    ~Widget() { }
    public double Area() => 0;
    protected void Grow() { }
    private void Hidden() { }
    public class Nested { }
}
"#;
    let outline = items(Language::CSharp, source, false);
    assert_eq!(
        names(&outline),
        vec![
            "Shop.Core",
            "Shop.Core.IShape",
            "Shop.Core.IShape.Area",
            "Shop.Core.IShape.Name",
            "Shop.Core.Point",
            "Shop.Core.Color",
            "Shop.Core.Handler",
            "Shop.Core.Widget",
            "Shop.Core.Widget.Size",
            "Shop.Core.Widget.Name",
            "Shop.Core.Widget.Widget",
            "Shop.Core.Widget.~Widget",
            "Shop.Core.Widget.Area",
            "Shop.Core.Widget.Grow",
            "Shop.Core.Widget.Hidden",
            "Shop.Core.Widget.Nested",
        ]
    );
    assert_kind_public(&outline, "Shop.Core", NodeKind::Module, true);
    assert_eq!(item(&outline, "Shop.Core").start, 1);
    assert_eq!(item(&outline, "Shop.Core").end, 29);
    assert_kind_public(&outline, "Shop.Core.IShape", NodeKind::Interface, true);
    assert_kind_public(&outline, "Shop.Core.IShape.Area", NodeKind::Method, true);
    assert_kind_public(&outline, "Shop.Core.IShape.Name", NodeKind::Field, true);
    assert_kind_public(&outline, "Shop.Core.Point", NodeKind::Class, true);
    assert_eq!(item(&outline, "Shop.Core.Point").signature, "public record Point(int X, int Y)");
    assert_kind_public(&outline, "Shop.Core.Color", NodeKind::Enum, true);
    assert_kind_public(&outline, "Shop.Core.Handler", NodeKind::Type, true);
    assert_kind_public(&outline, "Shop.Core.Widget", NodeKind::Class, true);
    assert_kind_public(&outline, "Shop.Core.Widget.Grow", NodeKind::Method, true);
    assert_kind_public(&outline, "Shop.Core.Widget.Hidden", NodeKind::Method, false);
    assert_kind_public(&outline, "Shop.Core.Widget.~Widget", NodeKind::Method, false);
    assert_kind_public(&outline, "Shop.Core.Widget.Nested", NodeKind::Class, true);
    assert_eq!(item(&outline, "Shop.Core.Widget.Size").signature, "public int Size");

    let with_fields = items(Language::CSharp, source, true);
    assert_kind_public(&with_fields, "Shop.Core.Widget._id", NodeKind::Field, false);
    assert_kind_public(&with_fields, "Shop.Core.Widget._label", NodeKind::Field, false);
    assert_kind_public(&with_fields, "Shop.Core.Widget.Secret", NodeKind::Field, false);
    assert_kind_public(&with_fields, "Shop.Core.Color.Red", NodeKind::Field, true);

    let public_only = public_items(Language::CSharp, source);
    assert!(!names(&public_only).contains(&"Shop.Core.Widget.Hidden"));
    assert!(!names(&public_only).contains(&"Shop.Core.Widget.~Widget"));
    assert!(names(&public_only).contains(&"Shop.Core.Widget.Grow"));
}

#[test]
fn csharp_block_namespace() {
    let source = r#"namespace Legacy
{
    internal class Old
    {
        internal void Run() {}
        public void Exposed() {}
    }
}
"#;
    let outline = items(Language::CSharp, source, false);
    assert_eq!(&names(&outline), &["Legacy", "Legacy.Old", "Legacy.Old.Run", "Legacy.Old.Exposed"]);
    assert_kind_public(&outline, "Legacy.Old", NodeKind::Class, false);
    assert_kind_public(&outline, "Legacy.Old.Run", NodeKind::Method, false);
    assert_kind_public(&outline, "Legacy.Old.Exposed", NodeKind::Method, true);
}

#[test]
fn java_types_members_and_visibility() {
    let source = r#"package com.shop;

public class Order {
    private int id;
    public static final String PREFIX = "ORD";
    protected double total;

    public Order(int id) { this.id = id; }

    public int area() { return 0; }

    protected void settle() {}

    private void secret() {}

    public interface Listener { void onChange(); }

    public enum State { NEW, DONE }

    public record Line(int qty) { public Line { } }

    public @interface Marker { String value(); }
}
"#;
    let outline = items(Language::Java, source, false);
    assert_eq!(
        names(&outline),
        vec![
            "Order",
            "Order.Order",
            "Order.area",
            "Order.settle",
            "Order.secret",
            "Order.Listener",
            "Order.Listener.onChange",
            "Order.State",
            "Order.Line",
            "Order.Line.Line",
            "Order.Marker",
            "Order.Marker.value",
        ]
    );
    assert_kind_public(&outline, "Order", NodeKind::Class, true);
    assert_eq!(item(&outline, "Order").start, 3);
    assert_eq!(item(&outline, "Order").end, 23);
    assert_kind_public(&outline, "Order.Order", NodeKind::Method, true);
    assert_kind_public(&outline, "Order.area", NodeKind::Method, true);
    assert_kind_public(&outline, "Order.settle", NodeKind::Method, true);
    assert_kind_public(&outline, "Order.secret", NodeKind::Method, false);
    assert_kind_public(&outline, "Order.Listener", NodeKind::Interface, true);
    assert_kind_public(&outline, "Order.Listener.onChange", NodeKind::Method, true);
    assert_kind_public(&outline, "Order.State", NodeKind::Enum, true);
    assert_kind_public(&outline, "Order.Line", NodeKind::Class, true);
    assert_kind_public(&outline, "Order.Line.Line", NodeKind::Method, true);
    assert_kind_public(&outline, "Order.Marker", NodeKind::Interface, true);
    assert_kind_public(&outline, "Order.Marker.value", NodeKind::Method, true);

    let with_fields = items(Language::Java, source, true);
    assert_kind_public(&with_fields, "Order.id", NodeKind::Field, false);
    assert_kind_public(&with_fields, "Order.PREFIX", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Order.total", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Order.State.NEW", NodeKind::Field, true);
    assert_eq!(item(&with_fields, "Order.PREFIX").signature, "public static final String PREFIX = \"ORD\"");

    let public_only = public_items(Language::Java, source);
    assert!(!names(&public_only).contains(&"Order.secret"));
    assert!(names(&public_only).contains(&"Order.settle"));
}

#[test]
fn swift_types_protocols_and_extensions() {
    let source = r#"public protocol Shape {
    var name: String { get }
    func area() -> Double
}

public struct Point {
    public var x: Int
    var y: Int
    public func distance() -> Double { 0 }
}

final class Widget: Shape {
    public init() {}
    deinit {}
    public func area() -> Double { 0 }
    private func helper() {}
    public var name: String { "widget" }
    struct Inner { }
}

public actor Worker {
    func run() {}
}

public enum Color {
    case red
    case green
}

extension Point {
    func inverted() -> Point { self }
}

typealias Identifier = String

open class OpenBase {
    open func hook() {}
}
"#;
    let outline = items(Language::Swift, source, false);
    assert_eq!(
        names(&outline),
        vec![
            "Shape",
            "Shape.area",
            "Point",
            "Point.distance",
            "Widget",
            "Widget.init",
            "Widget.deinit",
            "Widget.area",
            "Widget.helper",
            "Widget.Inner",
            "Worker",
            "Worker.run",
            "Color",
            "Point",
            "Point.inverted",
            "Identifier",
            "OpenBase",
            "OpenBase.hook",
        ]
    );
    assert_kind_public(&outline, "Shape", NodeKind::Trait, true);
    assert_eq!(item(&outline, "Shape").signature, "public protocol Shape");
    assert_kind_public(&outline, "Shape.area", NodeKind::Method, true);
    assert_kind_public(&outline, "Point", NodeKind::Struct, true);
    assert_kind_public(&outline, "Point.distance", NodeKind::Method, true);
    assert_kind_public(&outline, "Widget", NodeKind::Class, false);
    assert_kind_public(&outline, "Widget.init", NodeKind::Method, true);
    assert_kind_public(&outline, "Widget.deinit", NodeKind::Method, false);
    assert_kind_public(&outline, "Widget.area", NodeKind::Method, true);
    assert_kind_public(&outline, "Widget.helper", NodeKind::Method, false);
    assert_kind_public(&outline, "Widget.Inner", NodeKind::Struct, false);
    assert_eq!(item(&outline, "Widget").start, 12);
    assert_eq!(item(&outline, "Widget").end, 19);
    assert_kind_public(&outline, "Worker", NodeKind::Class, true);
    assert_kind_public(&outline, "Color", NodeKind::Enum, true);
    let extension = outline
        .iter()
        .find(|node| node.kind == NodeKind::Impl)
        .expect("extension outline");
    assert_eq!(extension.name, "Point");
    assert_eq!(extension.qualified_name, "Point");
    assert_eq!(extension.signature, "extension Point");
    assert_kind_public(&outline, "Point.inverted", NodeKind::Method, false);
    assert_kind_public(&outline, "Identifier", NodeKind::Type, false);
    assert_eq!(item(&outline, "Identifier").signature, "typealias Identifier = String");
    assert_kind_public(&outline, "OpenBase", NodeKind::Class, true);
    assert_kind_public(&outline, "OpenBase.hook", NodeKind::Method, true);

    let with_fields = items(Language::Swift, source, true);
    assert_kind_public(&with_fields, "Shape.name", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Point.x", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Point.y", NodeKind::Field, false);
    assert_kind_public(&with_fields, "Widget.name", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Color.red", NodeKind::Field, true);

    let public_only = public_items(Language::Swift, source);
    assert!(!names(&public_only).contains(&"Widget.helper"));
    assert!(!names(&public_only).contains(&"Identifier"));
    assert!(names(&public_only).contains(&"Shape.area"));
    assert!(names(&public_only).contains(&"Widget.init"));
}

#[test]
fn cpp_extern_c_block() {
    let source = r#"extern "C" {
void c_api(void);
int c_version(void);
}"#;
    let outline = items(Language::Cpp, source, false);
    assert_eq!(names(&outline), vec!["c_api", "c_version"]);
    assert_kind_public(&outline, "c_api", NodeKind::Fn, true);
    assert_kind_public(&outline, "c_version", NodeKind::Fn, true);
}

#[test]
fn cpp_anonymous_namespace() {
    let source = r#"namespace {
int anon_helper(int x);
}

namespace named {
int named_fn();
}
"#;
    let outline = items(Language::Cpp, source, false);
    assert_eq!(
        names(&outline),
        vec![
            "(anonymous)",
            "(anonymous)::anon_helper",
            "named",
            "named::named_fn",
        ]
    );
    assert_kind_public(&outline, "(anonymous)::anon_helper", NodeKind::Fn, true);
    assert_kind_public(&outline, "named::named_fn", NodeKind::Fn, true);
}

#[test]
fn csharp_structs_and_record_structs() {
    let source = r#"public struct Vec2 {
    public int X;
    public int Y;
}

public record struct Pair(int A, int B);
"#;
    let outline = items(Language::CSharp, source, false);
    assert_eq!(names(&outline), vec!["Vec2", "Pair"]);
    assert_kind_public(&outline, "Vec2", NodeKind::Struct, true);
    assert_kind_public(&outline, "Pair", NodeKind::Struct, true);
    assert_eq!(item(&outline, "Pair").signature, "public record struct Pair(int A, int B)");

    let with_fields = items(Language::CSharp, source, true);
    assert_kind_public(&with_fields, "Vec2.X", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Vec2.Y", NodeKind::Field, true);
}
