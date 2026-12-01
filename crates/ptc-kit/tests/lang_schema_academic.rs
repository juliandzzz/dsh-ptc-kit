use ptc_kit::format::render_outline;
use ptc_kit::lang::Language;
use ptc_kit::model::{FileOutline, NodeKind, OutlineOptions};
use ptc_kit::outline_source;

fn outline(language: Language, source: &str, opts: &OutlineOptions) -> FileOutline {
    outline_source("fixture", language, source, opts).expect("outline")
}

fn item<'a>(file: &'a FileOutline, name: &str) -> &'a ptc_kit::model::OutlineItem {
    file.items.iter().find(|item| item.name == name).unwrap_or_else(|| {
        panic!(
            "missing '{name}' in {:?}",
            file.items.iter().map(|item| &item.name).collect::<Vec<_>>()
        )
    })
}

fn names(file: &FileOutline) -> Vec<&str> {
    file.items.iter().map(|item| item.name.as_str()).collect()
}

const SQL_DDL: &str = r##"-- Core relational schema.
CREATE SCHEMA analytics;

CREATE TABLE IF NOT EXISTS public.users (
    id BIGSERIAL PRIMARY KEY,
    email TEXT NOT NULL UNIQUE,
    created_at TIMESTAMPTZ DEFAULT now()
);

CREATE OR REPLACE VIEW active_users AS
SELECT * FROM public.users WHERE active;

CREATE MATERIALIZED VIEW user_counts AS
SELECT count(*) FROM public.users;

CREATE TYPE mood AS ENUM ('happy', 'sad');

CREATE TYPE address AS (
  street text,
  city text
);

CREATE OR REPLACE FUNCTION add(a integer, b integer) RETURNS integer AS $$
BEGIN
  RETURN a + b;
END;
$$ LANGUAGE plpgsql;

CREATE UNIQUE INDEX idx_users_email ON public.users (email);

CREATE TRIGGER set_updated BEFORE UPDATE ON public.users
FOR EACH ROW EXECUTE FUNCTION touch_updated();
"##;

#[test]
fn sql_ddl_extracts_schema_objects_with_clean_spans() {
    let file = outline(Language::Sql, SQL_DDL, &OutlineOptions::default());
    assert_eq!(file.language, "sql");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        names(&file),
        vec![
            "analytics",
            "public.users",
            "active_users",
            "user_counts",
            "mood",
            "address",
            "add",
            "idx_users_email",
            "set_updated",
        ]
    );

    let schema = item(&file, "analytics");
    assert_eq!(schema.kind, NodeKind::Module);
    assert_eq!(schema.signature, "CREATE SCHEMA analytics");
    assert_eq!((schema.start, schema.end), (2, 2));
    assert!(schema.public);

    let users = item(&file, "public.users");
    assert_eq!(users.kind, NodeKind::Struct);
    assert_eq!(users.signature, "CREATE TABLE IF NOT EXISTS public.users");
    assert_eq!((users.start, users.end), (4, 8));
    assert_eq!(users.qualified_name, "public.users");

    let view = item(&file, "active_users");
    assert_eq!(view.kind, NodeKind::Type);
    assert_eq!(view.signature, "CREATE OR REPLACE VIEW active_users");
    assert_eq!((view.start, view.end), (10, 11));

    let materialized = item(&file, "user_counts");
    assert_eq!(materialized.kind, NodeKind::Type);
    assert_eq!(materialized.signature, "CREATE MATERIALIZED VIEW user_counts");
    assert_eq!((materialized.start, materialized.end), (13, 14));

    let mood = item(&file, "mood");
    assert_eq!(mood.kind, NodeKind::Enum);
    assert_eq!(mood.signature, "CREATE TYPE mood AS ENUM");
    assert_eq!((mood.start, mood.end), (16, 16));

    let address = item(&file, "address");
    assert_eq!(address.kind, NodeKind::Type);
    assert_eq!(address.signature, "CREATE TYPE address");
    assert_eq!((address.start, address.end), (18, 21));

    let function = item(&file, "add");
    assert_eq!(function.kind, NodeKind::Fn);
    assert_eq!(
        function.signature,
        "CREATE OR REPLACE FUNCTION add(a integer, b integer) RETURNS integer"
    );
    assert_eq!((function.start, function.end), (23, 27));

    let index = item(&file, "idx_users_email");
    assert_eq!(index.kind, NodeKind::Type);
    assert_eq!(index.signature, "CREATE UNIQUE INDEX idx_users_email ON public.users (email)");
    assert_eq!((index.start, index.end), (29, 29));

    let trigger = item(&file, "set_updated");
    assert_eq!(trigger.kind, NodeKind::Fn);
    assert_eq!(trigger.signature, "CREATE TRIGGER set_updated BEFORE UPDATE ON public.users");
    assert_eq!((trigger.start, trigger.end), (31, 32));

    // Columns and enum variants stay out unless fields are requested.
    assert!(file.items.iter().all(|item| item.kind != NodeKind::Field));

    let rendered = render_outline(&file);
    assert!(rendered.contains("CREATE TABLE IF NOT EXISTS public.users"));
    assert!(rendered.contains("CREATE TYPE mood AS ENUM"));
}

#[test]
fn sql_include_fields_adds_columns_and_enum_variants() {
    let opts = OutlineOptions { include_fields: true, ..Default::default() };
    let file = outline(Language::Sql, SQL_DDL, &opts);

    let id = item(&file, "id");
    assert_eq!(id.kind, NodeKind::Field);
    assert_eq!(id.signature, "id BIGSERIAL PRIMARY KEY");
    assert_eq!((id.start, id.end), (5, 5));
    assert_eq!(id.qualified_name, "public.users.id");
    assert_eq!(id.depth, 1);

    let created_at = item(&file, "created_at");
    assert_eq!(created_at.signature, "created_at TIMESTAMPTZ DEFAULT now()");
    assert_eq!((created_at.start, created_at.end), (7, 7));

    let happy = item(&file, "happy");
    assert_eq!(happy.kind, NodeKind::Field);
    assert_eq!(happy.signature, "'happy'");
    assert_eq!(happy.qualified_name, "mood.happy");

    let street = item(&file, "street");
    assert_eq!(street.signature, "street text");
    assert_eq!(street.qualified_name, "address.street");

    // Views, functions, indexes and triggers expose no field nodes.
    let view_fields = file
        .items
        .iter()
        .filter(|item| item.kind == NodeKind::Field && item.qualified_name.starts_with("active_users"))
        .count();
    assert_eq!(view_fields, 0);
}

const SQL_PROCEDURES: &str = r##"-- Archive maintenance.
CREATE OR REPLACE PROCEDURE analytics.archive_audit(
    cutoff date
)
LANGUAGE plpgsql
AS $$
BEGIN
    DELETE FROM public.audit_log WHERE created_at < cutoff;
END;
$$;

CREATE PROCEDURE noop() LANGUAGE sql AS SELECT 1;

CREATE TABLE audit_copy (id int);
"##;

#[test]
fn sql_procedures_are_scanned_past_the_missing_grammar_rule() {
    let file = outline(Language::Sql, SQL_PROCEDURES, &OutlineOptions::default());
    // The bundled grammar has no create_procedure production, so the statement
    // shows up as parse errors even though we still outline it.
    assert!(file.error_count > 0);

    let archive = item(&file, "analytics.archive_audit");
    assert_eq!(archive.kind, NodeKind::Fn);
    assert_eq!(
        archive.signature,
        "CREATE OR REPLACE PROCEDURE analytics.archive_audit(cutoff date)"
    );
    assert_eq!((archive.start, archive.end), (2, 10));

    let noop = item(&file, "noop");
    assert_eq!(noop.kind, NodeKind::Fn);
    assert_eq!(noop.signature, "CREATE PROCEDURE noop()");
    assert_eq!((noop.start, noop.end), (12, 12));

    // The dollar-quoted body is never mistaken for new statements, and all
    // objects are reported in document order.
    assert_eq!(names(&file), vec!["analytics.archive_audit", "noop", "audit_copy"]);
    let copy = item(&file, "audit_copy");
    assert_eq!(copy.kind, NodeKind::Struct);
    assert_eq!(copy.signature, "CREATE TABLE audit_copy");
    assert_eq!((copy.start, copy.end), (14, 14));
}

const PROTO: &str = r##"syntax = "proto3";

package acme.user.v1;

// A user account.
// Second doc line.
message User {
  option deprecated = false;
  string id = 1;
  repeated Phone phones = 2;
  map<string, string> labels = 3;

  message Phone {
    string number = 1;
  }

  enum PhoneKind {
    MOBILE = 0;
    HOME = 1;
  }

  oneof contact {
    string email = 4;
    string handle = 5;
  }
}

// Service doc.
service UserService {
  rpc GetUser (GetUserRequest) returns (User);
  rpc StreamUsers (stream GetUserRequest) returns (stream User) {
    option idempotency_level = NO_SIDE_EFFECTS;
  }
}

enum Status {
  UNKNOWN = 0;
}
"##;

#[test]
fn proto_extracts_package_messages_enums_and_services() {
    let file = outline(Language::Proto, PROTO, &OutlineOptions::default());
    assert_eq!(file.language, "proto");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        names(&file),
        vec![
            "acme.user.v1",
            "User",
            "Phone",
            "PhoneKind",
            "UserService",
            "GetUser",
            "StreamUsers",
            "Status",
        ]
    );

    let package = item(&file, "acme.user.v1");
    assert_eq!(package.kind, NodeKind::Module);
    assert_eq!(package.signature, "package acme.user.v1");
    assert_eq!((package.start, package.end), (3, 3));

    // Leading line comments are attached to the declaration.
    let user = item(&file, "User");
    assert_eq!(user.kind, NodeKind::Struct);
    assert_eq!(user.signature, "message User");
    assert_eq!((user.start, user.end), (5, 26));
    assert_eq!(user.depth, 0);

    let phone = item(&file, "Phone");
    assert_eq!(phone.kind, NodeKind::Struct);
    assert_eq!(phone.signature, "message Phone");
    assert_eq!((phone.start, phone.end), (13, 15));
    assert_eq!(phone.qualified_name, "User.Phone");
    assert_eq!(phone.depth, 1);

    let phone_kind = item(&file, "PhoneKind");
    assert_eq!(phone_kind.kind, NodeKind::Enum);
    assert_eq!(phone_kind.signature, "enum PhoneKind");
    assert_eq!((phone_kind.start, phone_kind.end), (17, 20));
    assert_eq!(phone_kind.parent.as_deref(), Some("User"));

    let service = item(&file, "UserService");
    assert_eq!(service.kind, NodeKind::Interface);
    assert_eq!(service.signature, "service UserService");
    assert_eq!((service.start, service.end), (28, 34));

    let get_user = item(&file, "GetUser");
    assert_eq!(get_user.kind, NodeKind::Method);
    assert_eq!(get_user.signature, "rpc GetUser (GetUserRequest) returns (User)");
    assert_eq!((get_user.start, get_user.end), (30, 30));
    assert_eq!(get_user.qualified_name, "UserService.GetUser");

    let stream = item(&file, "StreamUsers");
    assert_eq!(stream.kind, NodeKind::Method);
    assert_eq!(
        stream.signature,
        "rpc StreamUsers (stream GetUserRequest) returns (stream User)"
    );
    assert_eq!((stream.start, stream.end), (31, 33));

    let status = item(&file, "Status");
    assert_eq!(status.kind, NodeKind::Enum);
    assert_eq!((status.start, status.end), (36, 38));

    // Fields and enum variants are opt-in.
    assert!(file.items.iter().all(|item| item.kind != NodeKind::Field));
}

#[test]
fn proto_include_fields_adds_message_fields_oneofs_and_variants() {
    let opts = OutlineOptions { include_fields: true, ..Default::default() };
    let file = outline(Language::Proto, PROTO, &opts);

    let id = item(&file, "id");
    assert_eq!(id.kind, NodeKind::Field);
    assert_eq!(id.signature, "string id = 1");
    assert_eq!((id.start, id.end), (9, 9));
    assert_eq!(id.qualified_name, "User.id");

    assert_eq!(item(&file, "phones").signature, "repeated Phone phones = 2");
    assert_eq!(item(&file, "labels").signature, "map<string, string> labels = 3");

    let number = item(&file, "number");
    assert_eq!(number.qualified_name, "User.Phone.number");

    let mobile = item(&file, "MOBILE");
    assert_eq!(mobile.kind, NodeKind::Field);
    assert_eq!(mobile.signature, "MOBILE = 0");
    assert_eq!(mobile.qualified_name, "User.PhoneKind.MOBILE");

    let email = item(&file, "email");
    assert_eq!(email.kind, NodeKind::Field);
    assert_eq!(email.signature, "string email = 4");
    assert_eq!((email.start, email.end), (23, 23));
    assert_eq!(email.qualified_name, "User.email");

    assert_eq!(item(&file, "handle").signature, "string handle = 5");
}

const GRAPHQL: &str = r##"schema { query: Query }

"""
A user account.
"""
type User implements Node & Timestamped @key(fields: "id") {
  id: ID!
  name: String @deprecated(reason: "legacy")
  friends(first: Int = 10): [User!]!
}

interface Node {
  id: ID!
}

input UserFilter {
  name: String
  limit: Int = 20
}

enum Role {
  ADMIN
  USER
}

union SearchResult = User | Post

scalar DateTime

directive @auth(requires: Role = ADMIN) on OBJECT | FIELD_DEFINITION

type Query {
  user(id: ID!): User
}

query GetUser($id: ID!) {
  user(id: $id) { id name }
}

mutation CreateUser($input: UserFilter!) {
  createUser(input: $input) { id }
}

fragment UserFields on User {
  id
  name
}

query {
  ping
}

subscription OnUser {
  userChanged { id }
}
"##;

#[test]
fn graphql_extracts_type_system_and_named_operations() {
    let file = outline(Language::Graphql, GRAPHQL, &OutlineOptions::default());
    assert_eq!(file.language, "graphql");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        names(&file),
        vec![
            "User",
            "Node",
            "UserFilter",
            "Role",
            "SearchResult",
            "DateTime",
            "auth",
            "Query",
            "GetUser",
            "CreateUser",
            "UserFields",
            "OnUser",
        ]
    );

    let user = item(&file, "User");
    assert_eq!(user.kind, NodeKind::Struct);
    assert_eq!(
        user.signature,
        "type User implements Node & Timestamped @key(fields: \"id\")"
    );
    // The block description is part of the definition span.
    assert_eq!((user.start, user.end), (3, 10));

    let node = item(&file, "Node");
    assert_eq!(node.kind, NodeKind::Interface);
    assert_eq!(node.signature, "interface Node");
    assert_eq!((node.start, node.end), (12, 14));

    let filter = item(&file, "UserFilter");
    assert_eq!(filter.kind, NodeKind::Struct);
    assert_eq!(filter.signature, "input UserFilter");

    let role = item(&file, "Role");
    assert_eq!(role.kind, NodeKind::Enum);
    assert_eq!(role.signature, "enum Role");
    assert_eq!((role.start, role.end), (21, 24));

    let union = item(&file, "SearchResult");
    assert_eq!(union.kind, NodeKind::Type);
    assert_eq!(union.signature, "union SearchResult = User | Post");
    assert_eq!((union.start, union.end), (26, 26));

    let scalar = item(&file, "DateTime");
    assert_eq!(scalar.kind, NodeKind::Type);
    assert_eq!(scalar.signature, "scalar DateTime");

    let directive = item(&file, "auth");
    assert_eq!(directive.kind, NodeKind::Macro);
    assert_eq!(
        directive.signature,
        "directive @auth(requires: Role = ADMIN) on OBJECT | FIELD_DEFINITION"
    );

    let query = item(&file, "Query");
    assert_eq!(query.kind, NodeKind::Struct);
    assert_eq!(query.signature, "type Query");
    assert_eq!((query.start, query.end), (32, 34));

    let get_user = item(&file, "GetUser");
    assert_eq!(get_user.kind, NodeKind::Fn);
    assert_eq!(get_user.signature, "query GetUser($id: ID!)");
    assert_eq!((get_user.start, get_user.end), (36, 38));

    let create_user = item(&file, "CreateUser");
    assert_eq!(create_user.kind, NodeKind::Fn);
    assert_eq!(create_user.signature, "mutation CreateUser($input: UserFilter!)");
    assert_eq!((create_user.start, create_user.end), (40, 42));

    let fragment = item(&file, "UserFields");
    assert_eq!(fragment.kind, NodeKind::Fn);
    assert_eq!(fragment.signature, "fragment UserFields on User");
    assert_eq!((fragment.start, fragment.end), (44, 47));

    let subscription = item(&file, "OnUser");
    assert_eq!(subscription.kind, NodeKind::Fn);
    assert_eq!(subscription.signature, "subscription OnUser");
    assert_eq!((subscription.start, subscription.end), (53, 55));

    // The anonymous query operation must not be outlined.
    assert_eq!(file.items.iter().filter(|item| item.kind == NodeKind::Fn).count(), 4);

    assert!(file.items.iter().all(|item| item.kind != NodeKind::Field));
}

#[test]
fn graphql_include_fields_adds_type_input_and_enum_fields() {
    let opts = OutlineOptions { include_fields: true, ..Default::default() };
    let file = outline(Language::Graphql, GRAPHQL, &opts);

    let id = item(&file, "id");
    assert_eq!(id.kind, NodeKind::Field);
    assert_eq!(id.signature, "id: ID!");
    assert_eq!(id.qualified_name, "User.id");
    assert_eq!((id.start, id.end), (7, 7));

    let name = item(&file, "name");
    assert_eq!(name.signature, "name: String @deprecated(reason: \"legacy\")");

    let friends = item(&file, "friends");
    assert_eq!(friends.signature, "friends(first: Int = 10): [User!]!");

    let limit = item(&file, "limit");
    assert_eq!(limit.signature, "limit: Int = 20");
    assert_eq!(limit.qualified_name, "UserFilter.limit");

    let admin = item(&file, "ADMIN");
    assert_eq!(admin.kind, NodeKind::Field);
    assert_eq!(admin.qualified_name, "Role.ADMIN");

    let user_field = item(&file, "user");
    assert_eq!(user_field.signature, "user(id: ID!): User");
    assert_eq!(user_field.qualified_name, "Query.user");
}

const LATEX: &str = r##"\documentclass{article}
\newcommand{\R}{\mathbb{R}}
\renewcommand{\vec}[1]{\mathbf{#1}}
\DeclareMathOperator{\argmax}{arg\,max}
\newtheorem{thm}{Theorem}

\begin{document}
\part{Foundations}
\chapter{Introduction}
\section{Preliminaries}\label{sec:prelim}
\subsection{Notation}
Some text.
\subsubsection{Details}
\paragraph{Remark}
\begin{theorem}[Main Result]\label{thm:main}
Every set has a choice function.
\end{theorem}
\begin{proof}
Trivial.
\end{proof}
\begin{lemma}
A lemma.
\end{lemma}
\section{Results}
\label{sec:results}
Done.
\begin{example}
A sample.
\end{example}
\end{document}
"##;

#[test]
fn latex_extracts_nested_sections_theorems_and_macros() {
    let file = outline(Language::Latex, LATEX, &OutlineOptions::default());
    assert_eq!(file.language, "latex");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        names(&file),
        vec![
            "\\R",
            "\\vec",
            "\\argmax",
            "thm",
            "Foundations",
            "Introduction",
            "Preliminaries",
            "Notation",
            "Details",
            "Remark",
            "theorem (Main Result)",
            "proof",
            "lemma",
            "Results",
            "example",
        ]
    );

    let r = item(&file, "\\R");
    assert_eq!(r.kind, NodeKind::Macro);
    assert_eq!(r.signature, "\\newcommand{\\R}{\\mathbb{R}}");
    assert_eq!((r.start, r.end), (2, 2));

    let vec = item(&file, "\\vec");
    assert_eq!(vec.kind, NodeKind::Macro);
    assert_eq!(vec.signature, "\\renewcommand{\\vec}[1]{\\mathbf{#1}}");

    let argmax = item(&file, "\\argmax");
    assert_eq!(argmax.kind, NodeKind::Macro);
    assert_eq!(argmax.signature, "\\DeclareMathOperator{\\argmax}{arg\\,max}");

    let thm = item(&file, "thm");
    assert_eq!(thm.kind, NodeKind::Macro);
    assert_eq!(thm.signature, "\\newtheorem{thm}{Theorem}");

    let foundations = item(&file, "Foundations");
    assert_eq!(foundations.kind, NodeKind::Heading);
    assert_eq!(foundations.signature, "\\part{Foundations}");
    assert_eq!((foundations.start, foundations.end), (8, 29));
    assert_eq!(foundations.depth, 0);

    let intro = item(&file, "Introduction");
    assert_eq!(intro.signature, "\\chapter{Introduction}");
    assert_eq!((intro.start, intro.end), (9, 29));
    assert_eq!(intro.qualified_name, "Foundations > Introduction");

    let prelim = item(&file, "Preliminaries");
    assert_eq!(prelim.signature, "\\section{Preliminaries}\\label{sec:prelim}");
    assert_eq!((prelim.start, prelim.end), (10, 23));
    assert_eq!(prelim.qualified_name, "Foundations > Introduction > Preliminaries");

    let notation = item(&file, "Notation");
    assert_eq!(notation.qualified_name, "Foundations > Introduction > Preliminaries > Notation");
    assert_eq!((notation.start, notation.end), (11, 23));

    let details = item(&file, "Details");
    assert_eq!(details.depth, 4);
    assert_eq!((details.start, details.end), (13, 23));

    let remark = item(&file, "Remark");
    assert_eq!(remark.depth, 5);
    assert_eq!((remark.start, remark.end), (14, 23));

    let theorem = item(&file, "theorem (Main Result)");
    assert_eq!(theorem.kind, NodeKind::Theorem);
    assert_eq!(theorem.signature, "\\begin{theorem}[Main Result]\\label{thm:main}");
    assert_eq!((theorem.start, theorem.end), (15, 17));
    assert_eq!(
        theorem.qualified_name,
        "Foundations > Introduction > Preliminaries > Notation > Details > Remark > theorem (Main Result)"
    );

    let proof = item(&file, "proof");
    assert_eq!(proof.kind, NodeKind::Theorem);
    assert_eq!(proof.signature, "\\begin{proof}");
    assert_eq!((proof.start, proof.end), (18, 20));

    let lemma = item(&file, "lemma");
    assert_eq!(lemma.kind, NodeKind::Theorem);
    assert_eq!(lemma.signature, "\\begin{lemma}");
    assert_eq!((lemma.start, lemma.end), (21, 23));
    assert_eq!(lemma.parent.as_deref(), Some("Foundations > Introduction > Preliminaries > Notation > Details > Remark"));

    let results = item(&file, "Results");
    assert_eq!(results.kind, NodeKind::Heading);
    assert_eq!(results.signature, "\\section{Results}\\label{sec:results}");
    assert_eq!((results.start, results.end), (24, 29));
    assert_eq!(results.qualified_name, "Foundations > Introduction > Results");

    let example = item(&file, "example");
    assert_eq!(example.kind, NodeKind::Theorem);
    assert_eq!((example.start, example.end), (27, 29));
    assert_eq!(example.depth, 3);

    let rendered = render_outline(&file);
    assert!(rendered.contains("\\part{Foundations}"));
    assert!(rendered.contains("\\begin{theorem}[Main Result]\\label{thm:main}"));
}

#[test]
fn latex_depth_filter_keeps_only_top_level_sections() {
    let opts = OutlineOptions { max_depth: Some(0), ..Default::default() };
    let file = outline(Language::Latex, LATEX, &opts);
    assert_eq!(
        names(&file),
        vec!["\\R", "\\vec", "\\argmax", "thm", "Foundations"]
    );
}

const BIBTEX: &str = r##"@article{vaswani2017attention,
  title = {Attention Is All You Need},
  author = {Vaswani, Ashish and others},
  year = {2017}
}

@inproceedings{he2016deep,
  title={Deep Residual Learning for Image Recognition},
  author={He, Kaiming},
  year={2016},
}

@book{knuth1984,
  title = {The {\TeX}book},
  author = {Knuth, Donald E.},
  publisher = {Addison-Wesley},
  year = {1984}
}

@string{acm = "ACM"}

@misc{openai2024,
  note = {arXiv preprint},
  year = {2024}
}

@article{long_title_entry,
  title = {A Very Long Title That Keeps Going And Going Beyond The Sixty Character Budget},
  year = {2020}
}
"##;

#[test]
fn bibtex_extracts_entries_with_keys_and_truncated_titles() {
    let file = outline(Language::Bibtex, BIBTEX, &OutlineOptions::default());
    assert_eq!(file.language, "bibtex");
    assert_eq!(file.error_count, 0);
    assert_eq!(
        names(&file),
        vec![
            "vaswani2017attention",
            "he2016deep",
            "knuth1984",
            "openai2024",
            "long_title_entry",
        ]
    );

    let attention = item(&file, "vaswani2017attention");
    assert_eq!(attention.kind, NodeKind::Key);
    assert_eq!(
        attention.signature,
        "@article{vaswani2017attention} — Attention Is All You Need"
    );
    assert_eq!((attention.start, attention.end), (1, 5));
    assert!(attention.public);

    let resnet = item(&file, "he2016deep");
    assert_eq!(
        resnet.signature,
        "@inproceedings{he2016deep} — Deep Residual Learning for Image Recognition"
    );
    assert_eq!((resnet.start, resnet.end), (7, 11));

    let texbook = item(&file, "knuth1984");
    assert_eq!(texbook.signature, "@book{knuth1984} — The {\\TeX}book");
    assert_eq!((texbook.start, texbook.end), (13, 18));

    // Without a title the signature is just the entry header.
    let openai = item(&file, "openai2024");
    assert_eq!(openai.signature, "@misc{openai2024}");
    assert_eq!((openai.start, openai.end), (22, 25));

    // Long titles are truncated to the display budget.
    let long = item(&file, "long_title_entry");
    assert!(long.signature.starts_with("@article{long_title_entry} — A Very Long Title"));
    assert!(long.signature.ends_with('…'));
    let prefix_chars = "@article{long_title_entry} — ".chars().count();
    assert_eq!(long.signature.chars().count(), prefix_chars + 60);

    // @string blocks are not bibliography entries.
    assert!(!names(&file).contains(&"acm"));

    let rendered = render_outline(&file);
    assert!(rendered.contains("— Attention Is All You Need"));
}

#[test]
fn bibtex_include_fields_adds_entry_fields() {
    let opts = OutlineOptions { include_fields: true, ..Default::default() };
    let file = outline(Language::Bibtex, BIBTEX, &opts);

    let title = item(&file, "title");
    assert_eq!(title.kind, NodeKind::Field);
    assert_eq!(title.signature, "title = {Attention Is All You Need}");
    assert_eq!((title.start, title.end), (2, 2));
    assert_eq!(title.qualified_name, "vaswani2017attention.title");

    let author = item(&file, "author");
    assert_eq!(author.qualified_name, "vaswani2017attention.author");

    let note = item(&file, "note");
    assert_eq!(note.signature, "note = {arXiv preprint}");
    assert_eq!(note.qualified_name, "openai2024.note");

    assert_eq!(file.items.iter().filter(|item| item.kind == NodeKind::Field).count(), 14);
}
