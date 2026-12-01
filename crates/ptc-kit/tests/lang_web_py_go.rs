//! Outline and symbol coverage for the TypeScript/TSX/JavaScript, Python, and Go extractors.

use ptc_kit::lang::Language;
use ptc_kit::model::{NodeKind, OutlineItem, OutlineOptions};
use ptc_kit::outline_source;

fn outline(lang: Language, source: &str, opts: &OutlineOptions) -> Vec<OutlineItem> {
    outline_source(&format!("fixture.{}", lang.code()), lang, source, opts)
        .expect("outline")
        .items
}

fn qualified_names(items: &[OutlineItem]) -> Vec<&str> {
    items
        .iter()
        .map(|item| item.qualified_name.as_str())
        .collect()
}

fn item<'a>(items: &'a [OutlineItem], qualified: &str) -> &'a OutlineItem {
    items
        .iter()
        .find(|item| item.qualified_name == qualified)
        .unwrap_or_else(|| panic!("missing {qualified} in {:?}", qualified_names(items)))
}

fn line_of(source: &str, needle: &str) -> usize {
    source
        .lines()
        .position(|line| line.contains(needle))
        .map(|index| index + 1)
        .unwrap_or_else(|| panic!("missing line {needle}"))
}

const TS_SOURCE: &str = r#"export interface BreakerOptions {
    failureThreshold: number;
    method(a: string): void;
}

export type State = "CLOSED" | "OPEN";

export const enum Mode { Fast, Slow }

export const MAX_RETRIES = 3;
export const HUGE = {
    a: 1,
    b: 2,
};

export const guard = (value: number): boolean => value > 0;

export function open(name: string): void {}

@Injectable()
export class Breaker extends Base implements Guard {
    static count = 0;
    private state: State = "CLOSED";
    #secret = 1;

    constructor(private readonly name: string) {
        super();
    }

    public async probe(id: string): Promise<boolean> {
        return true;
    }

    private reset(): void {}

    get open(): boolean { return true; }
}

export namespace Internal {
    export const LIMIT = 10;
    export interface Shape { radius: number; }
    export function build(): Shape { return { radius: 1 }; }
}

function localHelper() {}
"#;

const TSX_SOURCE: &str = r#"import React from "react";

export interface Props { title: string; }

export function Card({ title }: Props) {
    return <div className="card"><h1>{title}</h1></div>;
}

export const Badge = ({ text }: Props) => <span>{text}</span>;

export default class Panel extends React.Component<Props> {
    render() { return <section />; }
}
"#;

const JS_SOURCE: &str = r#"export class Store {
    count = 0;
    #secret = 1;
    constructor() {}
    get value() { return this.count; }
    set value(v) { this.count = v; }
    static reset() {}
    #priv() {}
}

export function makeStore() { return new Store(); }

export const useStore = () => ({ value: 0 });
export const VERSION = "1.0.0";
let counter = 0;
var legacy = function () {};

const obj = { key: 1, method() {} };
"#;

const PY_SOURCE: &str = r#"import os

MAX_RETRIES = 3
API_URL: str = "https://example.com"
lower_name = 1
_SECRET = "x"

@pytest.fixture(scope="module")
def fixture_fn():
    yield 1

async def async_fn(a, b=1, *args, **kwargs):
    return a

@dataclass
class Point(Base):
    x: int = 0
    _cache: dict = {}

    def __init__(self, x: int) -> None:
        self.x = x

    @property
    def norm(self) -> float:
        return abs(self.x)

    @staticmethod
    @lru_cache(maxsize=None)
    def build(x: int) -> "Point":
        return Point(x)

    def _helper(self):
        pass

    class Inner:
        def method(self):
            pass

def outer():
    def inner():
        pass
"#;

const GO_SOURCE: &str = r#"package dispatcher

const MaxQueue = 128

const (
    minRetry = 1
    defaultName = "worker"
)

var DefaultTimeout = 5

type Task struct {
    ID string
    priority int
    metadata.Meta
}

type Handler interface {
    Handle(task Task) error
    io.Closer
}

type ID string
type Alias = Task

func NewTask(id string) *Task { return &Task{ID: id} }

func (t *Task) Run() error { return nil }

func (d *Dispatcher) serve(id int) {}
"#;

const GO_GENERIC_SOURCE: &str = r#"package p

type Pair[T any] struct { A, B T }

func (p *Pair[T]) Swap() {}
"#;

const TS_AMBIENT_SOURCE: &str = r#"export declare function sigFn(a: string): void;

export default class DefaultWidget {
    render(): void {}
}

export const local = function named(x: number) { return x; };
const inc = (n: number) => n + 1;

export abstract class Shape {
    abstract area(): number;
    protected abstract compute(x: number): void;
}

declare module "ext" {
    export function extFn(): void;
}
"#;

#[test]
fn typescript_outline_covers_declarations_and_visibility() {
    let items = outline(Language::TypeScript, TS_SOURCE, &OutlineOptions::default());
    assert_eq!(
        qualified_names(&items),
        vec![
            "BreakerOptions",
            "BreakerOptions.method",
            "State",
            "Mode",
            "MAX_RETRIES",
            "HUGE",
            "guard",
            "open",
            "Breaker",
            "Breaker.constructor",
            "Breaker.probe",
            "Breaker.reset",
            "Breaker.open",
            "Internal",
            "Internal.LIMIT",
            "Internal.Shape",
            "Internal.build",
            "localHelper",
        ]
    );

    let options = item(&items, "BreakerOptions");
    assert_eq!(options.kind, NodeKind::Interface);
    assert!(options.public);
    assert_eq!(options.signature, "export interface BreakerOptions");
    assert_eq!((options.start, options.end), (1, 4));

    let state = item(&items, "State");
    assert_eq!(state.kind, NodeKind::Type);
    assert_eq!(state.signature, r#"export type State = "CLOSED" | "OPEN""#);

    assert_eq!(item(&items, "Mode").kind, NodeKind::Enum);
    assert_eq!(
        item(&items, "MAX_RETRIES").signature,
        "export const MAX_RETRIES = 3"
    );
    // Multi-line object initialisers are elided from constant signatures.
    assert_eq!(item(&items, "HUGE").kind, NodeKind::Const);
    assert_eq!(item(&items, "HUGE").signature, "export const HUGE");

    let guard = item(&items, "guard");
    assert_eq!(guard.kind, NodeKind::Fn);
    assert!(guard.public);
    assert_eq!(
        guard.signature,
        "export const guard = (value: number): boolean => …"
    );

    assert_eq!(item(&items, "open").kind, NodeKind::Fn);
    assert_eq!(
        item(&items, "open").signature,
        "export function open(name: string): void"
    );

    let class = item(&items, "Breaker");
    assert_eq!(class.kind, NodeKind::Class);
    assert_eq!(
        class.signature,
        "export class Breaker extends Base implements Guard"
    );
    // The class decorator is inside the slice even though it is not in the signature.
    assert_eq!(class.start, line_of(TS_SOURCE, "@Injectable()"));
    assert_eq!(class.end, line_of(TS_SOURCE, "get open(): boolean") + 1);

    assert_eq!(item(&items, "Breaker.constructor").kind, NodeKind::Method);
    assert!(item(&items, "Breaker.constructor").public);
    assert!(item(&items, "Breaker.probe").public);
    assert_eq!(
        item(&items, "Breaker.probe").signature,
        "public async probe(id: string): Promise<boolean>"
    );
    assert!(!item(&items, "Breaker.reset").public);
    assert_eq!(
        item(&items, "Breaker.open").signature,
        "get open(): boolean"
    );

    assert_eq!(item(&items, "Internal").kind, NodeKind::Module);
    assert_eq!(
        item(&items, "Internal").signature,
        "export namespace Internal"
    );
    assert_eq!(item(&items, "Internal.LIMIT").kind, NodeKind::Const);
    assert_eq!(item(&items, "Internal.Shape").kind, NodeKind::Interface);

    assert!(!item(&items, "localHelper").public);
    assert!(!item(&items, "localHelper").signature.is_empty());
    assert!(
        !items.iter().any(|item| item.kind == NodeKind::Field),
        "fields are opt-in: {:?}",
        qualified_names(&items)
    );
}

#[test]
fn typescript_include_fields_and_public_only() {
    let with_fields = OutlineOptions {
        include_fields: true,
        ..Default::default()
    };
    let items = outline(Language::TypeScript, TS_SOURCE, &with_fields);

    let threshold = item(&items, "BreakerOptions.failureThreshold");
    assert_eq!(threshold.kind, NodeKind::Field);
    assert_eq!(threshold.signature, "failureThreshold: number");

    let count = item(&items, "Breaker.count");
    assert_eq!(count.kind, NodeKind::Field);
    assert_eq!(count.signature, "static count = 0");
    assert!(count.public);

    let state = item(&items, "Breaker.state");
    assert_eq!(state.kind, NodeKind::Field);
    assert_eq!(state.signature, r#"private state: State = "CLOSED""#);
    assert!(!state.public);
    assert!(!item(&items, "Breaker.#secret").public);
    assert_eq!(item(&items, "Mode.Fast").kind, NodeKind::Field);
    assert_eq!(item(&items, "Internal.Shape.radius").kind, NodeKind::Field);

    let public_only = OutlineOptions {
        public_only: true,
        ..Default::default()
    };
    let public_items = outline(Language::TypeScript, TS_SOURCE, &public_only);
    assert_eq!(
        qualified_names(&public_items),
        vec![
            "BreakerOptions",
            "BreakerOptions.method",
            "State",
            "Mode",
            "MAX_RETRIES",
            "HUGE",
            "guard",
            "open",
            "Breaker",
            "Breaker.constructor",
            "Breaker.probe",
            "Breaker.open",
            "Internal",
            "Internal.LIMIT",
            "Internal.Shape",
            "Internal.build",
        ]
    );

    let public_fields = OutlineOptions {
        public_only: true,
        include_fields: true,
        ..Default::default()
    };
    let public_field_items = outline(Language::TypeScript, TS_SOURCE, &public_fields);
    let public_field_names = qualified_names(&public_field_items);
    assert!(public_field_names.contains(&"Breaker.count"));
    assert!(public_field_names.contains(&"Mode.Fast"));
    assert!(!public_field_names.contains(&"Breaker.state"));
    assert!(!public_field_names.contains(&"Breaker.#secret"));
}

#[test]
fn typescript_ambient_declarations_and_default_exports() {
    let items = outline(
        Language::TypeScript,
        TS_AMBIENT_SOURCE,
        &OutlineOptions::default(),
    );
    assert_eq!(
        qualified_names(&items),
        vec![
            "sigFn",
            "DefaultWidget",
            "DefaultWidget.render",
            "local",
            "inc",
            "Shape",
            "Shape.area",
            "Shape.compute",
            "ext",
            "ext.extFn",
        ]
    );

    let sig_fn = item(&items, "sigFn");
    assert_eq!(sig_fn.kind, NodeKind::Fn);
    assert!(sig_fn.public);
    assert_eq!(
        sig_fn.signature,
        "export declare function sigFn(a: string): void"
    );
    assert_eq!((sig_fn.start, sig_fn.end), (1, 1));

    let widget = item(&items, "DefaultWidget");
    assert_eq!(widget.kind, NodeKind::Class);
    assert_eq!(widget.signature, "export default class DefaultWidget");

    assert_eq!(
        item(&items, "local").signature,
        "export const local = function named(x: number)"
    );
    let inc = item(&items, "inc");
    assert_eq!(inc.kind, NodeKind::Fn);
    assert!(!inc.public);
    assert_eq!(inc.signature, "const inc = (n: number) => …");

    assert_eq!(
        item(&items, "Shape.area").signature,
        "abstract area(): number"
    );
    let compute = item(&items, "Shape.compute");
    assert_eq!(
        compute.signature,
        "protected abstract compute(x: number): void"
    );
    assert!(!compute.public);

    let ambient_module = item(&items, "ext");
    assert_eq!(ambient_module.kind, NodeKind::Module);
    assert_eq!(ambient_module.signature, "declare module \"ext\"");
    assert_eq!(item(&items, "ext.extFn").kind, NodeKind::Fn);
    assert!(item(&items, "ext.extFn").public);
}

#[test]
fn tsx_outline_handles_components_and_jsx() {
    let with_fields = OutlineOptions {
        include_fields: true,
        ..Default::default()
    };
    let file = outline_source("component.tsx", Language::Tsx, TSX_SOURCE, &with_fields)
        .expect("tsx outline");
    assert_eq!(file.language, "tsx");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        qualified_names(&file.items),
        vec![
            "Props",
            "Props.title",
            "Card",
            "Badge",
            "Panel",
            "Panel.render"
        ]
    );

    let card = item(&file.items, "Card");
    assert_eq!(card.kind, NodeKind::Fn);
    assert!(card.public);
    assert_eq!(card.signature, "export function Card({ title }: Props)");
    assert_eq!((card.start, card.end), (5, 7));

    let badge = item(&file.items, "Badge");
    assert_eq!(badge.kind, NodeKind::Fn);
    assert_eq!(
        badge.signature,
        "export const Badge = ({ text }: Props) => …"
    );

    assert_eq!(
        item(&file.items, "Panel").signature,
        "export default class Panel extends React.Component<Props>"
    );
    assert_eq!(item(&file.items, "Panel.render").kind, NodeKind::Method);
}

#[test]
fn javascript_outline_distinguishes_methods_fields_and_consts() {
    let items = outline(Language::JavaScript, JS_SOURCE, &OutlineOptions::default());
    assert_eq!(
        qualified_names(&items),
        vec![
            "Store",
            "Store.constructor",
            "Store.value",
            "Store.value",
            "Store.reset",
            "Store.#priv",
            "makeStore",
            "useStore",
            "VERSION",
            "counter",
            "legacy",
            "obj",
        ]
    );

    let store = item(&items, "Store");
    assert_eq!(store.kind, NodeKind::Class);
    assert_eq!(store.signature, "export class Store");
    assert_eq!((store.start, store.end), (1, 9));

    let accessors: Vec<&OutlineItem> = items
        .iter()
        .filter(|item| item.qualified_name == "Store.value")
        .collect();
    assert_eq!(accessors.len(), 2);
    assert_eq!(accessors[0].signature, "get value()");
    assert_eq!(accessors[1].signature, "set value(v)");

    assert!(!item(&items, "Store.#priv").public);
    assert!(item(&items, "Store.reset").public);

    assert_eq!(item(&items, "makeStore").kind, NodeKind::Fn);
    let use_store = item(&items, "useStore");
    assert_eq!(use_store.kind, NodeKind::Fn);
    assert_eq!(use_store.signature, "export const useStore = () => …");

    let version = item(&items, "VERSION");
    assert_eq!(version.kind, NodeKind::Const);
    assert_eq!(version.signature, r#"export const VERSION = "1.0.0""#);

    assert_eq!(item(&items, "counter").signature, "let counter = 0");
    assert!(!item(&items, "counter").public);

    let legacy = item(&items, "legacy");
    assert_eq!(legacy.kind, NodeKind::Fn);
    assert!(!legacy.public);
    assert_eq!(legacy.signature, "var legacy = function ()");

    // Object literals are elided from constant signatures.
    assert_eq!(item(&items, "obj").signature, "const obj");
    assert!(!item(&items, "obj").public);

    let with_fields = OutlineOptions {
        include_fields: true,
        ..Default::default()
    };
    let field_items = outline(Language::JavaScript, JS_SOURCE, &with_fields);
    let count = item(&field_items, "Store.count");
    assert_eq!(count.kind, NodeKind::Field);
    assert_eq!(count.signature, "count = 0");
    assert!(count.public);
    let secret = item(&field_items, "Store.#secret");
    assert_eq!(secret.kind, NodeKind::Field);
    assert!(!secret.public);
}

#[test]
fn python_outline_handles_decorators_nested_classes_and_constants() {
    let items = outline(Language::Python, PY_SOURCE, &OutlineOptions::default());
    assert_eq!(
        qualified_names(&items),
        vec![
            "MAX_RETRIES",
            "API_URL",
            "_SECRET",
            "fixture_fn",
            "async_fn",
            "Point",
            "Point.__init__",
            "Point.norm",
            "Point.build",
            "Point._helper",
            "Point.Inner",
            "Point.Inner.method",
            "outer",
        ]
    );
    assert!(!items.iter().any(|item| item.name == "lower_name"));

    let retries = item(&items, "MAX_RETRIES");
    assert_eq!(retries.kind, NodeKind::Const);
    assert_eq!(retries.signature, "MAX_RETRIES = 3");
    assert!(retries.public);
    assert_eq!(
        item(&items, "API_URL").signature,
        r#"API_URL: str = "https://example.com""#
    );
    assert!(!item(&items, "_SECRET").public);

    // Decorators belong to the slice; the signature stays the readable def header.
    let fixture = item(&items, "fixture_fn");
    assert_eq!(fixture.kind, NodeKind::Fn);
    assert_eq!(fixture.signature, "def fixture_fn()");
    assert_eq!(fixture.start, line_of(PY_SOURCE, "@pytest.fixture"));
    assert_eq!(fixture.end, line_of(PY_SOURCE, "yield 1"));

    assert_eq!(
        item(&items, "async_fn").signature,
        "async def async_fn(a, b=1, *args, **kwargs)"
    );

    let point = item(&items, "Point");
    assert_eq!(point.kind, NodeKind::Class);
    assert_eq!(point.signature, "class Point(Base)");
    assert_eq!(point.start, line_of(PY_SOURCE, "@dataclass"));
    assert_eq!(point.end, line_of(PY_SOURCE, "            pass"));

    let init = item(&items, "Point.__init__");
    assert_eq!(init.kind, NodeKind::Method);
    assert!(init.public);
    assert_eq!(init.signature, "def __init__(self, x: int) -> None");
    assert_eq!(
        item(&items, "Point.norm").signature,
        "def norm(self) -> float"
    );
    assert_eq!(
        item(&items, "Point.build").signature,
        r#"def build(x: int) -> "Point""#
    );
    assert!(!item(&items, "Point._helper").public);

    assert_eq!(item(&items, "Point.Inner").kind, NodeKind::Class);
    assert_eq!(item(&items, "Point.Inner.method").kind, NodeKind::Method);
    // Functions nested inside function bodies are not outlined.
    assert!(
        !items
            .iter()
            .any(|item| item.qualified_name.starts_with("outer."))
    );

    let with_fields = OutlineOptions {
        include_fields: true,
        ..Default::default()
    };
    let field_items = outline(Language::Python, PY_SOURCE, &with_fields);
    let x = item(&field_items, "Point.x");
    assert_eq!(x.kind, NodeKind::Field);
    assert_eq!(x.signature, "x: int = 0");
    assert!(x.public);
    assert!(!item(&field_items, "Point._cache").public);
}

#[test]
fn python_public_only_filters_private_names() {
    let public_only = OutlineOptions {
        public_only: true,
        ..Default::default()
    };
    let public_items = outline(Language::Python, PY_SOURCE, &public_only);
    let names = qualified_names(&public_items);
    assert_eq!(
        names,
        vec![
            "MAX_RETRIES",
            "API_URL",
            "fixture_fn",
            "async_fn",
            "Point",
            "Point.__init__",
            "Point.norm",
            "Point.build",
            "Point.Inner",
            "Point.Inner.method",
            "outer",
        ]
    );
}

#[test]
fn go_outline_covers_types_methods_and_bindings() {
    let items = outline(Language::Go, GO_SOURCE, &OutlineOptions::default());
    assert_eq!(
        qualified_names(&items),
        vec![
            "MaxQueue",
            "minRetry",
            "defaultName",
            "DefaultTimeout",
            "Task",
            "Handler",
            "Handler.Handle",
            "ID",
            "Alias",
            "NewTask",
            "Task.Run",
            "Dispatcher.serve",
        ]
    );

    let max_queue = item(&items, "MaxQueue");
    assert_eq!(max_queue.kind, NodeKind::Const);
    assert_eq!(max_queue.signature, "MaxQueue = 128");
    assert!(max_queue.public);
    assert_eq!(item(&items, "minRetry").signature, "minRetry = 1");
    assert!(!item(&items, "minRetry").public);
    assert!(!item(&items, "defaultName").public);
    assert_eq!(
        item(&items, "DefaultTimeout").signature,
        "DefaultTimeout = 5"
    );

    let task = item(&items, "Task");
    assert_eq!(task.kind, NodeKind::Struct);
    assert_eq!(task.signature, "type Task struct");
    assert_eq!((task.start, task.end), (12, 16));
    assert!(!items.iter().any(|item| item.kind == NodeKind::Field));

    let handler = item(&items, "Handler");
    assert_eq!(handler.kind, NodeKind::Interface);
    assert_eq!(handler.signature, "type Handler interface");
    assert_eq!((handler.start, handler.end), (18, 21));
    let handle = item(&items, "Handler.Handle");
    assert_eq!(handle.kind, NodeKind::Method);
    assert_eq!(handle.signature, "Handle(task Task) error");
    assert!(handle.public);

    let id = item(&items, "ID");
    assert_eq!(id.kind, NodeKind::Type);
    assert_eq!(id.signature, "type ID string");
    assert_eq!(item(&items, "Alias").signature, "type Alias = Task");

    let new_task = item(&items, "NewTask");
    assert_eq!(new_task.kind, NodeKind::Fn);
    assert_eq!(new_task.signature, "func NewTask(id string) *Task");

    let run = item(&items, "Task.Run");
    assert_eq!(run.kind, NodeKind::Method);
    assert_eq!(run.signature, "func (t *Task) Run() error");
    assert!(run.public);
    assert_eq!(run.start, line_of(GO_SOURCE, "func (t *Task) Run()"));

    let serve = item(&items, "Dispatcher.serve");
    assert_eq!(serve.signature, "func (d *Dispatcher) serve(id int)");
    assert!(!serve.public);
}

#[test]
fn go_include_fields_and_generic_receivers() {
    let with_fields = OutlineOptions {
        include_fields: true,
        ..Default::default()
    };
    let items = outline(Language::Go, GO_SOURCE, &with_fields);

    let id = item(&items, "Task.ID");
    assert_eq!(id.kind, NodeKind::Field);
    assert_eq!(id.signature, "ID string");
    assert!(id.public);
    assert!(!item(&items, "Task.priority").public);

    let meta = item(&items, "Task.Meta");
    assert_eq!(meta.signature, "metadata.Meta");
    assert!(meta.public);

    let closer = item(&items, "Handler.Closer");
    assert_eq!(closer.kind, NodeKind::Field);
    assert_eq!(closer.signature, "io.Closer");

    let generic = outline(Language::Go, GO_GENERIC_SOURCE, &with_fields);
    assert_eq!(
        qualified_names(&generic),
        vec!["Pair", "Pair.A", "Pair.B", "Pair.Swap"]
    );
    assert_eq!(item(&generic, "Pair").signature, "type Pair[T any] struct");
    assert_eq!(item(&generic, "Pair.A").signature, "A, B T");
    assert_eq!(
        item(&generic, "Pair.Swap").signature,
        "func (p *Pair[T]) Swap()"
    );
}

#[test]
fn go_public_only_uses_exported_capitalisation() {
    let public_only = OutlineOptions {
        public_only: true,
        ..Default::default()
    };
    let public_items = outline(Language::Go, GO_SOURCE, &public_only);
    let names = qualified_names(&public_items);
    assert_eq!(
        names,
        vec![
            "MaxQueue",
            "DefaultTimeout",
            "Task",
            "Handler",
            "Handler.Handle",
            "ID",
            "Alias",
            "NewTask",
            "Task.Run",
        ]
    );
}

#[test]
fn outline_source_reports_language_and_clean_parse() {
    let cases: [(Language, &str, &str); 5] = [
        (Language::TypeScript, "fixture.ts", TS_AMBIENT_SOURCE),
        (Language::Tsx, "fixture.tsx", TSX_SOURCE),
        (Language::JavaScript, "fixture.js", JS_SOURCE),
        (Language::Python, "fixture.py", PY_SOURCE),
        (Language::Go, "fixture.go", GO_SOURCE),
    ];
    for (language, path, source) in cases {
        let file = outline_source(path, language, source, &OutlineOptions::default())
            .unwrap_or_else(|error| panic!("{path}: {error}"));
        assert_eq!(file.language, language.code());
        assert_eq!(file.error_count, 0, "{path} should parse cleanly");
        assert_eq!(file.total_lines, source.lines().count());
        assert!(!file.items.is_empty(), "{path} should produce items");
        for item in &file.items {
            assert!(!item.name.is_empty(), "{path}: empty name");
            assert!(
                !item.signature.is_empty(),
                "{path}: {}",
                item.qualified_name
            );
            assert_eq!(
                item.signature.lines().count(),
                1,
                "{path}: {}",
                item.qualified_name
            );
            assert!(item.start >= 1, "{path}: {}", item.qualified_name);
            assert!(item.end >= item.start, "{path}: {}", item.qualified_name);
            assert!(
                item.end <= file.total_lines,
                "{path}: {}",
                item.qualified_name
            );
        }
    }
}
