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

fn assert_span(items: &[OutlineItem], qualified: &str, start: usize, end: usize) {
    let found = item(items, qualified);
    assert_eq!((found.start, found.end), (start, end), "{qualified} span");
}

fn assert_sig(items: &[OutlineItem], qualified: &str, signature: &str) {
    assert_eq!(item(items, qualified).signature, signature, "{qualified} signature");
}

const KOTLIN_SAMPLE: &str = r#"package com.shop.core

import kotlin.math.max

private const val VERSION = "1.0"

/** Order lifecycle state. */
enum class Status(val code: Int) {
    NEW(0),
    DONE(1);

    fun label(): String = name.lowercase()
}

sealed class Event {
    data class Created(val id: Long) : Event()
    object Closed : Event()
}

/** Service contract. */
interface Repository {
    fun find(id: Long): Order?
    fun save(order: Order)
}

@Deprecated("use Repository")
class InMemoryRepository(private val items: MutableList<Order> = mutableListOf()) : Repository, AutoCloseable {
    companion object {
        const val MAX_SIZE = 100
    }

    private var counter: Int = 0
    internal val name: String = "memory"

    override fun find(id: Long): Order? = items.firstOrNull { it.id == id }

    private fun prune() {
        if (items.size > MAX_SIZE) items.clear()
    }

    override fun close() {}
}

object Registry {
    private val entries = mutableMapOf<String, Repository>()

    fun register(key: String, repo: Repository) {
        entries[key] = repo
    }
}

typealias OrderMap = Map<Long, Order>

fun main(args: Array<String>) {
    println(args.size)
}

internal fun helper() = 1
"#;

#[test]
fn kotlin_classes_objects_members_and_visibility() {
    let outline = items(Language::Kotlin, KOTLIN_SAMPLE, false);
    assert_eq!(
        names(&outline),
        vec![
            "VERSION",
            "Status",
            "Status.label",
            "Event",
            "Event.Created",
            "Event.Closed",
            "Repository",
            "Repository.find",
            "Repository.save",
            "InMemoryRepository",
            "InMemoryRepository.Companion",
            "InMemoryRepository.Companion.MAX_SIZE",
            "InMemoryRepository.find",
            "InMemoryRepository.prune",
            "InMemoryRepository.close",
            "Registry",
            "Registry.register",
            "OrderMap",
            "main",
            "helper",
        ]
    );

    assert_kind_public(&outline, "VERSION", NodeKind::Const, false);
    assert_kind_public(&outline, "Status", NodeKind::Enum, true);
    assert_kind_public(&outline, "Status.label", NodeKind::Method, true);
    assert_kind_public(&outline, "Event", NodeKind::Class, true);
    assert_kind_public(&outline, "Event.Created", NodeKind::Struct, true);
    assert_kind_public(&outline, "Event.Closed", NodeKind::Module, true);
    assert_kind_public(&outline, "Repository", NodeKind::Interface, true);
    assert_kind_public(&outline, "Repository.find", NodeKind::Method, true);
    assert_kind_public(&outline, "InMemoryRepository", NodeKind::Class, true);
    assert_kind_public(&outline, "InMemoryRepository.Companion", NodeKind::Module, true);
    assert_kind_public(&outline, "InMemoryRepository.Companion.MAX_SIZE", NodeKind::Const, true);
    assert_kind_public(&outline, "InMemoryRepository.prune", NodeKind::Method, false);
    assert_kind_public(&outline, "Registry", NodeKind::Module, true);
    assert_kind_public(&outline, "OrderMap", NodeKind::Type, true);
    assert_kind_public(&outline, "main", NodeKind::Fn, true);
    assert_kind_public(&outline, "helper", NodeKind::Fn, false);

    // Spans absorb the KDoc and the annotation line, and stop at the closing brace.
    assert_span(&outline, "Status", 7, 13);
    assert_span(&outline, "Repository", 20, 24);
    assert_span(&outline, "InMemoryRepository", 26, 42);
    assert_span(&outline, "InMemoryRepository.Companion", 28, 30);
    assert_span(&outline, "helper", 58, 58);

    assert_sig(&outline, "VERSION", "private const val VERSION = \"1.0\"");
    assert_sig(&outline, "Status", "enum class Status(val code: Int)");
    assert_sig(&outline, "Status.label", "fun label(): String");
    assert_sig(&outline, "Event", "sealed class Event");
    assert_sig(&outline, "Event.Created", "data class Created(val id: Long) : Event()");
    assert_sig(&outline, "Event.Closed", "object Closed : Event()");
    assert_sig(&outline, "Repository", "interface Repository");
    assert_sig(&outline, "Repository.find", "fun find(id: Long): Order?");
    assert_sig(&outline, "Repository.save", "fun save(order: Order)");
    assert_sig(
        &outline,
        "InMemoryRepository",
        "class InMemoryRepository(private val items: MutableList<Order> = mutableListOf()) : Repository, AutoCloseable",
    );
    assert_sig(&outline, "InMemoryRepository.Companion", "companion object");
    assert_sig(&outline, "InMemoryRepository.Companion.MAX_SIZE", "const val MAX_SIZE = 100");
    assert_sig(&outline, "Registry.register", "fun register(key: String, repo: Repository)");
    assert_sig(&outline, "OrderMap", "typealias OrderMap = Map<Long, Order>");
    assert_sig(&outline, "main", "fun main(args: Array<String>)");
    assert_sig(&outline, "helper", "internal fun helper()");

    // `const val` is always listed; plain properties follow `include_fields`.
    let with_fields = items(Language::Kotlin, KOTLIN_SAMPLE, true);
    assert_kind_public(&with_fields, "InMemoryRepository.counter", NodeKind::Field, false);
    assert_kind_public(&with_fields, "InMemoryRepository.name", NodeKind::Field, false);
    assert_kind_public(&with_fields, "Registry.entries", NodeKind::Field, false);
    assert_kind_public(&with_fields, "Status.NEW", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Status.DONE", NodeKind::Field, true);
    assert_eq!(with_fields.len(), outline.len() + 5);
    assert_span(&with_fields, "InMemoryRepository.counter", 32, 32);

    let public_only = public_items(Language::Kotlin, KOTLIN_SAMPLE);
    assert!(!names(&public_only).contains(&"VERSION"));
    assert!(!names(&public_only).contains(&"InMemoryRepository.prune"));
    assert!(!names(&public_only).contains(&"helper"));
    assert!(names(&public_only).contains(&"InMemoryRepository.Companion.MAX_SIZE"));
}

const SCALA_SAMPLE: &str = r#"package com.shop.core

import scala.collection.mutable

/** Service contract. */
trait Repository[A]:
  def find(id: Long): Option[A]
  def save(item: A): Unit

object Registry:
  private val entries = mutable.Map.empty[String, Repository[?]]

  def register(key: String, repo: Repository[?]): Unit =
    entries(key) = repo

enum Color(val code: Int):
  case Red extends Color(0)
  case Green extends Color(1)

final case class Order(id: Long, total: Double) extends Serializable:
  def label: String = "ORD"

class MemoryRepository extends Repository[Order]:
  private var counter: Int = 0

  override def find(id: Long): Option[Order] = None

  protected def prune(): Unit = ()

type OrderMap = Map[Long, Order]

@deprecated("legacy", "1.0")
def legacyHelper(x: Int): Int = x + 1

val MaxSize: Int = 100
var counter: Int = 0
"#;

#[test]
fn scala_traits_objects_enums_and_top_level_defs() {
    let outline = items(Language::Scala, SCALA_SAMPLE, false);
    assert_eq!(
        names(&outline),
        vec![
            "com.shop.core",
            "Repository",
            "Repository.find",
            "Repository.save",
            "Registry",
            "Registry.register",
            "Color",
            "Order",
            "Order.label",
            "MemoryRepository",
            "MemoryRepository.find",
            "MemoryRepository.prune",
            "OrderMap",
            "legacyHelper",
            "MaxSize",
            "counter",
        ]
    );

    assert_kind_public(&outline, "com.shop.core", NodeKind::Module, true);
    assert_kind_public(&outline, "Repository", NodeKind::Trait, true);
    assert_kind_public(&outline, "Repository.find", NodeKind::Method, true);
    assert_kind_public(&outline, "Registry", NodeKind::Module, true);
    assert_kind_public(&outline, "Registry.register", NodeKind::Method, true);
    assert_kind_public(&outline, "Color", NodeKind::Enum, true);
    assert_kind_public(&outline, "Order", NodeKind::Class, true);
    assert_kind_public(&outline, "Order.label", NodeKind::Method, true);
    assert_kind_public(&outline, "MemoryRepository", NodeKind::Class, true);
    assert_kind_public(&outline, "MemoryRepository.prune", NodeKind::Method, false);
    assert_kind_public(&outline, "OrderMap", NodeKind::Type, true);
    assert_kind_public(&outline, "legacyHelper", NodeKind::Fn, true);
    assert_kind_public(&outline, "MaxSize", NodeKind::Const, true);
    assert_kind_public(&outline, "counter", NodeKind::Field, true);

    assert_span(&outline, "com.shop.core", 1, 1);
    assert_span(&outline, "Repository", 5, 8);
    assert_span(&outline, "Registry", 10, 14);
    assert_span(&outline, "MemoryRepository", 23, 28);
    assert_span(&outline, "legacyHelper", 32, 33);

    assert_sig(&outline, "com.shop.core", "package com.shop.core");
    assert_sig(&outline, "Repository", "trait Repository[A]");
    assert_sig(&outline, "Repository.find", "def find(id: Long): Option[A]");
    assert_sig(&outline, "Registry", "object Registry");
    assert_sig(
        &outline,
        "Registry.register",
        "def register(key: String, repo: Repository[?]): Unit",
    );
    assert_sig(&outline, "Color", "enum Color(val code: Int)");
    assert_sig(
        &outline,
        "Order",
        "final case class Order(id: Long, total: Double) extends Serializable",
    );
    assert_sig(&outline, "Order.label", "def label: String");
    assert_sig(&outline, "MemoryRepository", "class MemoryRepository extends Repository[Order]");
    assert_sig(&outline, "MemoryRepository.prune", "protected def prune(): Unit");
    assert_sig(&outline, "OrderMap", "type OrderMap = Map[Long, Order]");
    assert_sig(&outline, "legacyHelper", "def legacyHelper(x: Int): Int");
    assert_sig(&outline, "MaxSize", "val MaxSize: Int = 100");
    assert_sig(&outline, "counter", "var counter: Int = 0");

    let with_fields = items(Language::Scala, SCALA_SAMPLE, true);
    assert_kind_public(&with_fields, "Registry.entries", NodeKind::Field, false);
    assert_kind_public(&with_fields, "Color.Red", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Color.Green", NodeKind::Field, true);
    assert_kind_public(&with_fields, "MemoryRepository.counter", NodeKind::Field, false);
    assert_eq!(with_fields.len(), outline.len() + 4);
    assert_span(&with_fields, "Registry.entries", 11, 11);
    assert_sig(&with_fields, "Color.Red", "case Red extends Color(0)");

    let public_only = public_items(Language::Scala, SCALA_SAMPLE);
    assert!(!names(&public_only).contains(&"MemoryRepository.prune"));
    assert!(names(&public_only).contains(&"Registry.register"));
}

const SCALA_BLOCK_SAMPLE: &str = r#"package com.shop.legacy {
  abstract class Base {
    def run(): Unit
  }

  object Util {
    def twice(x: Int): Int = x * 2
  }
}
"#;

#[test]
fn scala_block_package_nests_its_members() {
    let outline = items(Language::Scala, SCALA_BLOCK_SAMPLE, false);
    assert_eq!(
        names(&outline),
        vec![
            "com.shop.legacy",
            "com.shop.legacy.Base",
            "com.shop.legacy.Base.run",
            "com.shop.legacy.Util",
            "com.shop.legacy.Util.twice",
        ]
    );
    assert_kind_public(&outline, "com.shop.legacy", NodeKind::Module, true);
    assert_kind_public(&outline, "com.shop.legacy.Base", NodeKind::Class, true);
    assert_kind_public(&outline, "com.shop.legacy.Base.run", NodeKind::Method, true);
    assert_kind_public(&outline, "com.shop.legacy.Util", NodeKind::Module, true);
    assert_kind_public(&outline, "com.shop.legacy.Util.twice", NodeKind::Method, true);
    assert_span(&outline, "com.shop.legacy", 1, 9);
    assert_span(&outline, "com.shop.legacy.Base", 2, 4);
    assert_sig(&outline, "com.shop.legacy.Base", "abstract class Base");
}

const RUBY_SAMPLE: &str = r#"# frozen_string_literal: true
require "json"

DEFAULT_LIMIT = 50

# Handles orders.
module Shop
  class NotFound < StandardError
  end

  class Order
    attr_reader :id

    def initialize(id)
      @id = id
    end

    def self.build(attrs)
      new(attrs[:id])
    end

    private

    def secret
      42
    end
  end

  def self.version
    "1.0"
  end
end

class Shop::Repository < Object
  def find(id)
    nil
  end
end

task :build do
  puts "build"
end

namespace :db do
  desc "Migrate the database"
  task :migrate do
  end
end

def top_level_helper(x)
  x * 2
end
"#;

#[test]
fn ruby_modules_classes_methods_and_rake_dsl() {
    let outline = items(Language::Ruby, RUBY_SAMPLE, false);
    assert_eq!(
        names(&outline),
        vec![
            "DEFAULT_LIMIT",
            "Shop",
            "Shop::NotFound",
            "Shop::Order",
            "Shop::Order::initialize",
            "Shop::Order::build",
            "Shop::Order::secret",
            "Shop::version",
            "Shop::Repository",
            "Shop::Repository::find",
            "build",
            "db",
            "db::migrate",
            "top_level_helper",
        ]
    );

    assert_kind_public(&outline, "DEFAULT_LIMIT", NodeKind::Const, true);
    assert_kind_public(&outline, "Shop", NodeKind::Module, true);
    assert_kind_public(&outline, "Shop::NotFound", NodeKind::Class, true);
    assert_kind_public(&outline, "Shop::Order", NodeKind::Class, true);
    assert_kind_public(&outline, "Shop::Order::initialize", NodeKind::Method, true);
    assert_kind_public(&outline, "Shop::Order::build", NodeKind::Fn, true);
    assert_kind_public(&outline, "Shop::Order::secret", NodeKind::Method, false);
    assert_kind_public(&outline, "Shop::version", NodeKind::Fn, true);
    assert_kind_public(&outline, "Shop::Repository", NodeKind::Class, true);
    assert_kind_public(&outline, "Shop::Repository::find", NodeKind::Method, true);
    assert_kind_public(&outline, "build", NodeKind::Fn, true);
    assert_kind_public(&outline, "db", NodeKind::Module, true);
    assert_kind_public(&outline, "db::migrate", NodeKind::Fn, true);
    assert_kind_public(&outline, "top_level_helper", NodeKind::Fn, true);

    // The `#` comment above `module Shop` documents it; `desc` documents the task below it.
    assert_span(&outline, "Shop", 6, 32);
    assert_span(&outline, "Shop::NotFound", 8, 9);
    assert_span(&outline, "Shop::Order", 11, 27);
    assert_span(&outline, "Shop::Order::secret", 24, 26);
    assert_span(&outline, "db", 44, 48);
    assert_span(&outline, "db::migrate", 45, 47);
    assert_span(&outline, "build", 40, 42);

    assert_sig(&outline, "Shop", "module Shop");
    assert_sig(&outline, "Shop::NotFound", "class NotFound < StandardError");
    assert_sig(&outline, "Shop::Order::initialize", "def initialize(id)");
    assert_sig(&outline, "Shop::Order::build", "def self.build(attrs)");
    assert_sig(&outline, "Shop::Repository", "class Shop::Repository < Object");
    assert_sig(&outline, "build", "task :build");
    assert_sig(&outline, "db", "namespace :db");
    assert_sig(&outline, "db::migrate", "task :migrate");
    assert_sig(&outline, "top_level_helper", "def top_level_helper(x)");

    let public_only = public_items(Language::Ruby, RUBY_SAMPLE);
    assert!(!names(&public_only).contains(&"Shop::Order::secret"));
    assert!(names(&public_only).contains(&"Shop::Order::build"));
}

const PHP_SAMPLE: &str = r#"<?php
declare(strict_types=1);

namespace Shop\Core;

use Shop\Contracts\Repo;

const VERSION = "1.0";

/** Order status. */
enum Status {
    case New;
    case Done;
}

interface Repository
{
    public function find(int $id): ?Order;
}

trait Loggable
{
    public function log(string $msg): void
    {
    }
}

abstract class Base
{
    protected const TABLE = "orders";
    public static int $count = 0;
    private ?string $name = null;

    abstract public function table(): string;
}

/** Concrete repository. */
#[Attribute]
final class MemoryRepository extends Base implements Repo
{
    use Loggable;

    public const KIND = "memory";

    private array $items = [];

    public function __construct(private int $limit = 10)
    {
    }

    public function find(int $id): ?Order
    {
        return null;
    }

    protected function inner(): void
    {
    }

    private function secret(): void
    {
    }
}

function shop_helper(int $x): int
{
    return $x + 1;
}
"#;

#[test]
fn php_namespace_types_members_and_visibility() {
    let outline = items(Language::Php, PHP_SAMPLE, false);
    assert_eq!(
        names(&outline),
        vec![
            "Shop\\Core",
            "VERSION",
            "Status",
            "Repository",
            "Repository::find",
            "Loggable",
            "Loggable::log",
            "Base",
            "Base::TABLE",
            "Base::table",
            "MemoryRepository",
            "MemoryRepository::KIND",
            "MemoryRepository::__construct",
            "MemoryRepository::find",
            "MemoryRepository::inner",
            "MemoryRepository::secret",
            "shop_helper",
        ]
    );

    assert_kind_public(&outline, "Shop\\Core", NodeKind::Module, true);
    assert_kind_public(&outline, "VERSION", NodeKind::Const, true);
    assert_kind_public(&outline, "Status", NodeKind::Enum, true);
    assert_kind_public(&outline, "Repository", NodeKind::Interface, true);
    assert_kind_public(&outline, "Repository::find", NodeKind::Method, true);
    assert_kind_public(&outline, "Loggable", NodeKind::Trait, true);
    assert_kind_public(&outline, "Loggable::log", NodeKind::Method, true);
    assert_kind_public(&outline, "Base", NodeKind::Class, true);
    assert_kind_public(&outline, "Base::TABLE", NodeKind::Const, false);
    assert_kind_public(&outline, "Base::table", NodeKind::Method, true);
    assert_kind_public(&outline, "MemoryRepository", NodeKind::Class, true);
    assert_kind_public(&outline, "MemoryRepository::KIND", NodeKind::Const, true);
    assert_kind_public(&outline, "MemoryRepository::__construct", NodeKind::Method, true);
    assert_kind_public(&outline, "MemoryRepository::inner", NodeKind::Method, false);
    assert_kind_public(&outline, "MemoryRepository::secret", NodeKind::Method, false);
    assert_kind_public(&outline, "shop_helper", NodeKind::Fn, true);

    // The PHPDoc and the `#[Attribute]` line belong to the class span.
    assert_span(&outline, "Status", 10, 14);
    assert_span(&outline, "Base", 28, 35);
    assert_span(&outline, "MemoryRepository", 37, 63);
    assert_span(&outline, "Base::TABLE", 30, 30);
    assert_span(&outline, "shop_helper", 65, 68);

    assert_sig(&outline, "Shop\\Core", "namespace Shop\\Core");
    assert_sig(&outline, "VERSION", "const VERSION = \"1.0\"");
    assert_sig(&outline, "Status", "enum Status");
    assert_sig(&outline, "Repository::find", "public function find(int $id): ?Order");
    assert_sig(&outline, "Loggable", "trait Loggable");
    assert_sig(&outline, "Loggable::log", "public function log(string $msg): void");
    assert_sig(&outline, "Base", "abstract class Base");
    assert_sig(&outline, "Base::TABLE", "protected const TABLE = \"orders\"");
    assert_sig(&outline, "Base::table", "abstract public function table(): string");
    assert_sig(
        &outline,
        "MemoryRepository",
        "final class MemoryRepository extends Base implements Repo",
    );
    assert_sig(&outline, "MemoryRepository::KIND", "public const KIND = \"memory\"");
    assert_sig(
        &outline,
        "MemoryRepository::__construct",
        "public function __construct(private int $limit = 10)",
    );
    assert_sig(&outline, "MemoryRepository::secret", "private function secret(): void");
    assert_sig(&outline, "shop_helper", "function shop_helper(int $x): int");

    let with_fields = items(Language::Php, PHP_SAMPLE, true);
    assert_kind_public(&with_fields, "Status::New", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Status::Done", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Base::count", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Base::name", NodeKind::Field, false);
    assert_kind_public(&with_fields, "MemoryRepository::items", NodeKind::Field, false);
    assert_eq!(with_fields.len(), outline.len() + 5);

    let public_only = public_items(Language::Php, PHP_SAMPLE);
    assert!(!names(&public_only).contains(&"Base::TABLE"));
    assert!(!names(&public_only).contains(&"MemoryRepository::secret"));
    assert!(names(&public_only).contains(&"Base::table"));
}

const PHP_BLOCK_SAMPLE: &str = r#"<?php
namespace Shop\Legacy {
    class Old {
        public function run(): void
        {
        }
    }
}

namespace Shop\Other {
    function thing() {}
}
"#;

#[test]
fn php_braced_namespace_nests_its_members() {
    let outline = items(Language::Php, PHP_BLOCK_SAMPLE, false);
    assert_eq!(
        names(&outline),
        vec![
            "Shop\\Legacy",
            "Shop\\Legacy::Old",
            "Shop\\Legacy::Old::run",
            "Shop\\Other",
            "Shop\\Other::thing",
        ]
    );
    assert_span(&outline, "Shop\\Legacy", 2, 8);
    assert_span(&outline, "Shop\\Legacy::Old", 3, 7);
    assert_kind_public(&outline, "Shop\\Legacy::Old::run", NodeKind::Method, true);
    assert_kind_public(&outline, "Shop\\Other::thing", NodeKind::Fn, true);
}

const LUA_SAMPLE: &str = r#"local M = {}

M.VERSION = "1.0"

--- Look up an order.
function M.find(id)
  return nil
end

function M:save(order)
  return true
end

M.helper = function(x)
  return x + 1
end

local function internal(x)
  return x
end

function global_fn(a, b)
  return a + b
end

local Utils = {}
Utils.shared = true

return M
"#;

#[test]
fn lua_functions_tables_and_methods() {
    let outline = items(Language::Lua, LUA_SAMPLE, false);
    assert_eq!(
        names(&outline),
        vec![
            "M",
            "M.VERSION",
            "M.find",
            "M:save",
            "M.helper",
            "internal",
            "global_fn",
            "Utils",
            "Utils.shared",
        ]
    );

    assert_kind_public(&outline, "M", NodeKind::Module, false);
    assert_kind_public(&outline, "M.VERSION", NodeKind::Const, true);
    assert_kind_public(&outline, "M.find", NodeKind::Fn, true);
    assert_kind_public(&outline, "M:save", NodeKind::Method, true);
    assert_kind_public(&outline, "M.helper", NodeKind::Fn, true);
    assert_kind_public(&outline, "internal", NodeKind::Fn, false);
    assert_kind_public(&outline, "global_fn", NodeKind::Fn, true);
    assert_kind_public(&outline, "Utils", NodeKind::Module, false);
    assert_kind_public(&outline, "Utils.shared", NodeKind::Const, true);

    assert_span(&outline, "M", 1, 1);
    assert_span(&outline, "M.find", 6, 8);
    assert_span(&outline, "M:save", 10, 12);
    assert_span(&outline, "M.helper", 14, 16);
    assert_span(&outline, "internal", 18, 20);
    assert_span(&outline, "Utils", 26, 26);

    assert_sig(&outline, "M", "local M = {}");
    assert_sig(&outline, "M.VERSION", "M.VERSION = \"1.0\"");
    assert_sig(&outline, "M.find", "function M.find(id)");
    assert_sig(&outline, "M:save", "function M:save(order)");
    assert_sig(&outline, "M.helper", "M.helper = function(x)");
    assert_sig(&outline, "internal", "local function internal(x)");
    assert_sig(&outline, "global_fn", "function global_fn(a, b)");
    assert_sig(&outline, "Utils", "local Utils = {}");
    assert_sig(&outline, "Utils.shared", "Utils.shared = true");

    let public_only = public_items(Language::Lua, LUA_SAMPLE);
    assert!(!names(&public_only).contains(&"M"));
    assert!(!names(&public_only).contains(&"internal"));
    assert!(names(&public_only).contains(&"M:save"));
}

const DART_SAMPLE: &str = r#"library shop.core;

import "dart:async";

const int maxItems = 100;
final String appName = "shop";

/// Status of an order.
enum Status {
  pending,
  done,
}

typedef OrderId = int;

mixin Loggable {
  void log(String message) {}
}

extension OrderLabel on Order {
  String get label => "ORD";
}

abstract class Repository {
  Future<Order?> find(int id);
}

class Order with Loggable {
  static const String prefix = "ORD";
  final int id;
  int _count = 0;

  Order(this.id);

  Order.empty() : id = 0;

  String get name => "ORD";

  set name(String value) {}

  String describe() => "order";

  String _secret() => "hidden";
}

class MemoryRepository implements Repository {
  @override
  Future<Order?> find(int id) async => null;
}

void main() {
  print(appName);
}
"#;

#[test]
fn dart_classes_mixins_extensions_and_members() {
    let outline = items(Language::Dart, DART_SAMPLE, false);
    assert_eq!(
        names(&outline),
        vec![
            "maxItems",
            "appName",
            "Status",
            "OrderId",
            "Loggable",
            "Loggable.log",
            "OrderLabel",
            "OrderLabel.label",
            "Repository",
            "Repository.find",
            "Order",
            "Order.Order",
            "Order.empty",
            "Order.name",
            "Order.name",
            "Order.describe",
            "Order._secret",
            "MemoryRepository",
            "MemoryRepository.find",
            "main",
        ]
    );

    assert_kind_public(&outline, "maxItems", NodeKind::Const, true);
    assert_kind_public(&outline, "appName", NodeKind::Const, true);
    assert_kind_public(&outline, "Status", NodeKind::Enum, true);
    assert_kind_public(&outline, "OrderId", NodeKind::Type, true);
    assert_kind_public(&outline, "Loggable", NodeKind::Trait, true);
    assert_kind_public(&outline, "Loggable.log", NodeKind::Method, true);
    assert_kind_public(&outline, "OrderLabel", NodeKind::Impl, true);
    assert_kind_public(&outline, "OrderLabel.label", NodeKind::Method, true);
    assert_kind_public(&outline, "Repository", NodeKind::Class, true);
    assert_kind_public(&outline, "Repository.find", NodeKind::Method, true);
    assert_kind_public(&outline, "Order", NodeKind::Class, true);
    assert_kind_public(&outline, "Order.Order", NodeKind::Method, true);
    assert_kind_public(&outline, "Order.empty", NodeKind::Method, true);
    assert_kind_public(&outline, "Order._secret", NodeKind::Method, false);
    assert_kind_public(&outline, "MemoryRepository", NodeKind::Class, true);
    assert_kind_public(&outline, "main", NodeKind::Fn, true);

    // `///` docs attach to the enum, and `@override` attaches to the method below it.
    assert_span(&outline, "Status", 8, 12);
    assert_span(&outline, "Order", 28, 44);
    assert_span(&outline, "MemoryRepository", 46, 49);
    assert_span(&outline, "MemoryRepository.find", 47, 48);

    assert_sig(&outline, "maxItems", "const int maxItems = 100");
    assert_sig(&outline, "appName", "final String appName = \"shop\"");
    assert_sig(&outline, "Status", "enum Status");
    assert_sig(&outline, "OrderId", "typedef OrderId = int");
    assert_sig(&outline, "Loggable", "mixin Loggable");
    assert_sig(&outline, "Loggable.log", "void log(String message)");
    assert_sig(&outline, "OrderLabel", "extension OrderLabel on Order");
    assert_sig(&outline, "OrderLabel.label", "String get label");
    assert_sig(&outline, "Repository", "abstract class Repository");
    assert_sig(&outline, "Repository.find", "Future<Order?> find(int id)");
    assert_sig(&outline, "Order", "class Order with Loggable");
    assert_sig(&outline, "Order.Order", "Order(this.id)");
    assert_sig(&outline, "Order.empty", "Order.empty() : id = 0");
    assert_sig(&outline, "Order.describe", "String describe()");
    assert_sig(&outline, "main", "void main()");

    let with_fields = items(Language::Dart, DART_SAMPLE, true);
    assert_kind_public(&with_fields, "Status.pending", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Status.done", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Order.prefix", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Order.id", NodeKind::Field, true);
    assert_kind_public(&with_fields, "Order._count", NodeKind::Field, false);
    assert_eq!(with_fields.len(), outline.len() + 5);
    assert_span(&with_fields, "Order.id", 30, 30);

    let public_only = public_items(Language::Dart, DART_SAMPLE);
    assert!(!names(&public_only).contains(&"Order._secret"));
    assert!(names(&public_only).contains(&"Order.describe"));
}
