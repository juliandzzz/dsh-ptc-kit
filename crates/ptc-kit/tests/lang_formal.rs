//! Focused integration tests for the formal-language extractors.

use std::path::Path;

use ptc_kit::lang::Language;
use ptc_kit::model::{FileOutline, NodeKind, OutlineItem, OutlineOptions};
use ptc_kit::outline_source;
use ptc_kit::patch::{EditOpSpec, FileStageSpec, StageRequest, stage_patch};

const COQ_SAMPLE: &str = r#"(* leading comment with fake theorem hidden : True. *)
Require Import Coq.Init.Logic.

Section Algebra.
  Variable A : Type.
  Variable op : A -> A -> A.

  (* nested (* theorem should_not_match : True. *) comment *)
  Definition double (x : A) : A := op x x.

  Theorem comm (x y : A) : op x y = op y x.
  Proof.
    intros.
    (* Qed. inside comment must not end the proof. *)
    admit.
  Admitted.

  Record Pair := {
    left : A;
    right : A
  }.

  Inductive color :=
    | red : color
    | blue : color.

  Module Inner.
    Definition secret : nat := 0.
  End Inner.
End Algebra.

Definition outside := 1.
"#;

const ISABELLE_SAMPLE: &str = r#"theory Demo
  imports Main "HOL-Library.FuncSet"
begin

section ‹Basic definitions›

definition double :: "nat ⇒ nat" where
  "double n = n + n"

lemma double_zero [simp]: "double 0 = 0"
proof -
  have "double 0 = 0 + 0" by simp
  then show ?thesis by simp
qed

text ‹A comment with lemma fake: "P" inside.›

locale my_locale =
  fixes x :: nat
  assumes positive: "x > 0"
begin

lemma locale_lemma: "x ≥ 0"
proof -
  from positive show ?thesis by simp
qed

end

datatype 'a tree = Leaf | Node "'a tree" "'a" "'a tree"

record point =
  px :: nat
  py :: nat

end
"#;

const TLA_SAMPLE: &str = r#"---- MODULE Counter ----
EXTENDS Naturals

CONSTANT N
VARIABLE x

Init == x = 0
Next == x' = (x + 1) % N

RECURSIVE Fact(_)
Fact(n) == IF n = 0 THEN 1 ELSE n * Fact(n - 1)

THEOREM Safety == Init /\ [Next]_x => TypeInvariant
<1>1. Init => TypeInvariant
  <1>2. TypeInvariant /\ [Next]_x => TypeInvariant'
  <1>qed. QED

LOCAL Definition == x = 0
Alias == INSTANCE Other

(* comment with THEOREM Fake == TRUE *)
===="#;

const SMT_SAMPLE: &str = r#"; leading comment with (define-fun fake () Bool true)
(set-logic QF_UFLIA)
(set-option :produce-models true)

(declare-sort U 0)
(declare-const c U)
(declare-fun f (U Int) Bool)

(define-fun g ((x Int) (y Int)) Int (+ x y))
(define-const k Int 5)
(define-sort Pair (A B) (Array A B))

(declare-datatype Color ((red) (green) (blue)))

(declare-datatypes ((List 1)) ((par (T) ((nil) (cons (head T) (tail (List T)))))))

(declare-datatypes
  ((Tree 1) (Forest 1))
  ((par (T) ((leaf) (node (children (Forest T)))))
   (par (T) ((empty) (cons (tree (Tree T)) (rest (Forest T)))))))

(define-funs-rec
  ((even ((n Int)) Bool)
   (odd ((n Int)) Bool))
  ((= n 0)
   (not (even n))))

(assert (= (g 1 2) 3))
(check-sat)
"#;

fn find<'a>(file: &'a FileOutline, name: &str) -> &'a OutlineItem {
    file.items
        .iter()
        .find(|item| item.name == name)
        .unwrap_or_else(|| {
            panic!(
                "missing item '{name}' in {:?}",
                file.items.iter().map(|item| &item.name).collect::<Vec<_>>()
            )
        })
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

#[test]
fn coq_extracts_nested_sections_modules_records_and_proofs() {
    let file = outline_source(
        "Algebra.v",
        Language::Coq,
        COQ_SAMPLE,
        &OutlineOptions {
            include_fields: true,
            ..Default::default()
        },
    )
    .expect("coq outline");
    assert_eq!(file.language, "coq");
    assert_eq!(file.total_lines, 32);
    assert_eq!(file.error_count, 0);

    let section = find(&file, "Algebra");
    assert_eq!(section.kind, NodeKind::Module);
    assert_eq!((section.start, section.end), (4, 30));

    let variable = find(&file, "A");
    assert_eq!(variable.kind, NodeKind::Const);
    assert_eq!(variable.qualified_name, "Algebra.A");

    let double = find(&file, "double");
    assert_eq!(double.kind, NodeKind::Fn);
    assert_eq!((double.start, double.end), (9, 9));
    assert_eq!(double.signature, "Definition double (x : A) : A");

    let theorem = find(&file, "comm");
    assert_eq!(theorem.kind, NodeKind::Theorem);
    assert_eq!(theorem.qualified_name, "Algebra.comm");
    assert_eq!((theorem.start, theorem.end), (11, 16));
    assert_eq!(
        theorem.signature,
        "Theorem comm (x y : A) : op x y = op y x"
    );

    let pair = find(&file, "Pair");
    assert_eq!(pair.kind, NodeKind::Struct);
    assert_eq!((pair.start, pair.end), (18, 21));
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Algebra.Pair.left")
    );
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Algebra.Pair.right")
    );

    let color = find(&file, "color");
    assert_eq!(color.kind, NodeKind::Enum);
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Algebra.color.red")
    );
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Algebra.color.blue")
    );

    let inner = find(&file, "Inner");
    assert_eq!(inner.qualified_name, "Algebra.Inner");
    assert_eq!((inner.start, inner.end), (27, 29));
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Algebra.Inner.secret")
    );

    assert!(
        !file
            .items
            .iter()
            .any(|item| item.name == "should_not_match")
    );
    let outside = find(&file, "outside");
    assert_eq!(outside.qualified_name, "outside");
}

#[test]
fn coq_skips_strings_and_survives_malformed_input() {
    let strings_source = r#"Definition msg := "a. b". Definition next := 2."#;
    let file = outline_source(
        "Strings.v",
        Language::Coq,
        strings_source,
        &OutlineOptions::default(),
    )
    .expect("string outline");
    let names: Vec<&str> = file.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, vec!["msg", "next"]);
    assert_eq!(file.items[0].end, 1);

    let broken = "Definition good := 1.\nTheorem no_proof : True.\nDefinition after := 2.\n(* unclosed comment\nTheorem hidden : True.\n";
    let file = outline_source(
        "Broken.v",
        Language::Coq,
        broken,
        &OutlineOptions::default(),
    )
    .expect("malformed coq outline");
    assert_eq!(file.error_count, 0);
    let names: Vec<&str> = file.items.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, vec!["good", "no_proof", "after"]);
    assert_eq!(find(&file, "no_proof").end, 2);
}

#[test]
fn isabelle_extracts_theory_locale_proofs_and_datatype_fields() {
    let file = outline_source(
        "Demo.thy",
        Language::Isabelle,
        ISABELLE_SAMPLE,
        &OutlineOptions {
            include_fields: true,
            ..Default::default()
        },
    )
    .expect("isabelle outline");
    assert_eq!(file.language, "isabelle");
    assert_eq!(file.total_lines, 36);
    assert_eq!(file.error_count, 0);

    let theory = find(&file, "Demo");
    assert_eq!(theory.kind, NodeKind::Module);
    assert_eq!((theory.start, theory.end), (1, 36));

    let heading = find(&file, "Basic definitions");
    assert_eq!(heading.kind, NodeKind::Heading);
    assert_eq!(heading.start, 5);

    let double = find(&file, "double");
    assert_eq!(double.kind, NodeKind::Fn);
    assert_eq!((double.start, double.end), (7, 8));
    assert_eq!(double.signature, "definition double :: \"nat ⇒ nat\"");

    let theorem = find(&file, "double_zero");
    assert_eq!(theorem.kind, NodeKind::Theorem);
    assert_eq!((theorem.start, theorem.end), (10, 14));
    assert_eq!(
        theorem.signature,
        "lemma double_zero [simp]: \"double 0 = 0\""
    );

    let locale = find(&file, "my_locale");
    assert_eq!(locale.kind, NodeKind::Module);
    assert_eq!((locale.start, locale.end), (18, 28));

    let locale_lemma = find(&file, "locale_lemma");
    assert_eq!(locale_lemma.qualified_name, "Demo.my_locale.locale_lemma");
    assert_eq!((locale_lemma.start, locale_lemma.end), (23, 26));

    let tree = find(&file, "tree");
    assert_eq!(tree.kind, NodeKind::Enum);
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Demo.tree.Leaf")
    );
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Demo.tree.Node")
    );

    let point = find(&file, "point");
    assert_eq!(point.kind, NodeKind::Struct);
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Demo.point.px")
    );
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Demo.point.py")
    );

    assert!(!file.items.iter().any(|item| item.name == "fake"));
}

#[test]
fn isabelle_handles_cartouches_and_unclosed_comments() {
    let broken = r#"theory Broken
begin
lemma unclosed: "P"
proof -
  show ?thesis sorry
(* unclosed comment
end
"#;
    let file = outline_source(
        "Broken.thy",
        Language::Isabelle,
        broken,
        &OutlineOptions::default(),
    )
    .expect("malformed isabelle outline");
    assert_eq!(file.error_count, 0);
    let lemma = find(&file, "unclosed");
    assert_eq!(lemma.kind, NodeKind::Theorem);
    assert_eq!(lemma.start, 3);
    assert!(lemma.end >= 5);
    assert_eq!(find(&file, "Broken").end, lemma.end);
}

#[test]
fn tla_plus_extracts_modules_definitions_and_proof_spans() {
    let file = outline_source(
        "Counter.tla",
        Language::TlaPlus,
        TLA_SAMPLE,
        &OutlineOptions::default(),
    )
    .expect("tla outline");
    assert_eq!(file.language, "tla");
    assert_eq!(file.error_count, 0);
    assert_eq!(file.total_lines, 22);

    let module = find(&file, "Counter");
    assert_eq!(module.kind, NodeKind::Module);
    assert_eq!((module.start, module.end), (1, 22));
    assert_eq!(module.signature, "MODULE Counter");

    assert_eq!(find(&file, "N").kind, NodeKind::Const);
    assert_eq!(find(&file, "x").kind, NodeKind::Field);
    assert_eq!(find(&file, "Init").kind, NodeKind::Fn);
    assert_eq!(find(&file, "Next").kind, NodeKind::Fn);

    let theorem = find(&file, "Safety");
    assert_eq!(theorem.kind, NodeKind::Theorem);
    assert_eq!((theorem.start, theorem.end), (13, 16));
    assert_eq!(theorem.signature, "THEOREM Safety");

    let local = find(&file, "Definition");
    assert_eq!(local.qualified_name, "Counter.Definition");
    assert!(!local.public);
    assert_eq!(local.start, 18);

    let alias = find(&file, "Alias");
    assert_eq!(alias.kind, NodeKind::Module);
    assert_eq!(alias.qualified_name, "Counter.Alias");
    assert!(!file.items.iter().any(|item| item.name == "Other"));
}

#[test]
fn smtlib2_extracts_declarations_datatypes_and_recursive_functions() {
    let file = outline_source(
        "model.smt2",
        Language::SmtLib2,
        SMT_SAMPLE,
        &OutlineOptions::default(),
    )
    .expect("smt outline");
    assert_eq!(file.language, "smt2");
    assert_eq!(file.error_count, 0);

    assert_eq!(find(&file, "U").kind, NodeKind::Type);
    assert_eq!(find(&file, "c").kind, NodeKind::Const);
    assert_eq!(find(&file, "f").kind, NodeKind::Fn);
    assert_eq!(find(&file, "g").kind, NodeKind::Fn);
    assert_eq!(find(&file, "k").kind, NodeKind::Const);
    assert_eq!(find(&file, "Pair").kind, NodeKind::Type);
    let tree_forest = find(&file, "Tree, Forest");
    assert_eq!(tree_forest.kind, NodeKind::Module);
    assert_eq!((tree_forest.start, tree_forest.end), (17, 20));
    assert_eq!(file.items.iter().filter(|item| item.start == 17).count(), 1);
    assert!(
        !file
            .items
            .iter()
            .any(|item| item.name == "Tree" || item.name == "Forest")
    );

    let mutual = find(&file, "even, odd");
    assert_eq!(mutual.kind, NodeKind::Module);
    assert_eq!((mutual.start, mutual.end), (22, 26));
    assert_eq!(file.items.iter().filter(|item| item.start == 22).count(), 1);
    assert!(
        !file
            .items
            .iter()
            .any(|item| item.name == "even" || item.name == "odd")
    );

    let color = find(&file, "Color");
    assert_eq!(color.kind, NodeKind::Enum);
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Color.red")
    );
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Color.green")
    );
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "Color.blue")
    );

    let list = find(&file, "List");
    assert_eq!(list.kind, NodeKind::Enum);
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "List.nil")
    );
    assert!(
        file.items
            .iter()
            .any(|item| item.qualified_name == "List.cons")
    );

    assert!(!file.items.iter().any(|item| item.name == "fake"));
    assert!(!file.items.iter().any(|item| item.name == "assert"));
    assert!(!file.items.iter().any(|item| item.name == "check-sat"));

    let legacy = "(declare-datatypes (T) ((List nil (cons (hd T) (tl List))) (Tree leaf (node (children Tree)))))";
    let legacy = outline_source(
        "legacy.smt2",
        Language::SmtLib2,
        legacy,
        &OutlineOptions::default(),
    )
    .expect("legacy datatype outline");
    let group = find(&legacy, "List, Tree");
    assert_eq!(group.kind, NodeKind::Module);
    assert_eq!(
        legacy.items.iter().filter(|item| item.start == 1).count(),
        1
    );
}

#[test]
fn smtlib2_survives_malformed_input() {
    let broken = "(declare-const ok Bool)\n(declare-fun broken (\n";
    let file = outline_source(
        "broken.smt2",
        Language::SmtLib2,
        broken,
        &OutlineOptions::default(),
    )
    .expect("malformed smt outline");
    assert!(file.error_count > 0);
    assert_eq!(find(&file, "ok").kind, NodeKind::Const);
}

fn spec(path: &str, content: &str, op: EditOpSpec) -> FileStageSpec {
    FileStageSpec {
        path: path.to_string(),
        disk_path: None,
        text: Some(content.to_string()),
        ops: vec![op],
    }
}

fn symbol(symbol: &str, lines: &[&str]) -> EditOpSpec {
    EditOpSpec::Symbol {
        symbol: symbol.to_string(),
        lines: strings(lines),
    }
}

#[test]
fn symbol_patch_uses_the_same_formal_outline_nodes() {
    let coq = COQ_SAMPLE;
    let response = stage_patch(&StageRequest {
        files: vec![spec(
            "Algebra.v",
            coq,
            symbol("Algebra.comm", &["Theorem comm : True."]),
        )],
    });
    assert!(response.ok, "{response:?}");
    let after = response.files[0]
        .after_content
        .as_deref()
        .expect("coq after content");
    assert!(after.contains("Theorem comm : True."));
    assert!(!after.contains("Admitted."));
    assert!(!after.contains("Qed. inside comment"));

    let response = stage_patch(&StageRequest {
        files: vec![spec(
            "Demo.thy",
            ISABELLE_SAMPLE,
            symbol(
                "Demo.my_locale.locale_lemma",
                &["lemma locale_lemma: \"x ≥ 0\""],
            ),
        )],
    });
    assert!(response.ok, "{response:?}");
    let after = response.files[0]
        .after_content
        .as_deref()
        .expect("isabelle after content");
    assert!(after.contains("lemma locale_lemma: \"x ≥ 0\""));
    assert!(!after.contains("from positive"));

    let response = stage_patch(&StageRequest {
        files: vec![spec(
            "Counter.tla",
            TLA_SAMPLE,
            symbol("Safety", &["THEOREM Safety == TRUE"]),
        )],
    });
    assert!(response.ok, "{response:?}");
    let after = response.files[0]
        .after_content
        .as_deref()
        .expect("tla after content");
    assert!(after.contains("THEOREM Safety == TRUE"));
    assert!(!after.contains("<1>qed"));

    let response = stage_patch(&StageRequest {
        files: vec![spec(
            "model.smt2",
            SMT_SAMPLE,
            symbol("g", &[("(define-fun g ((x Int) (y Int)) Int 0)")]),
        )],
    });
    assert!(response.ok, "{response:?}");
    let after = response.files[0]
        .after_content
        .as_deref()
        .expect("smt after content");
    assert!(after.contains("(define-fun g ((x Int) (y Int)) Int 0)"));
    assert!(!after.contains("(+ x y)"));

    let response = stage_patch(&StageRequest {
        files: vec![spec(
            "model.smt2",
            SMT_SAMPLE,
            symbol("even", &["(define-fun even ((n Int)) Bool true)"]),
        )],
    });
    assert!(
        !response.ok,
        "a sibling in a shared define-funs-rec must not be patchable alone"
    );

    let response = stage_patch(&StageRequest {
        files: vec![spec(
            "model.smt2",
            SMT_SAMPLE,
            symbol(
                "Tree",
                &["(declare-datatypes ((Tree 1)) ((par (T) ((leaf)))))"],
            ),
        )],
    });
    assert!(
        !response.ok,
        "a sibling in a shared declare-datatypes must not be patchable alone"
    );
}

#[test]
fn formal_extensions_are_detected() {
    for (path, language, code) in [
        ("Proof.v", Language::Coq, "coq"),
        ("Theory.thy", Language::Isabelle, "isabelle"),
        ("Spec.tla", Language::TlaPlus, "tla"),
        ("Model.smt2", Language::SmtLib2, "smt2"),
    ] {
        assert_eq!(Language::from_path(Path::new(path)), Some(language));
        assert_eq!(language.code(), code);
    }
}

#[test]
fn tla_plus_survives_malformed_input() {
    let broken = "---- MODULE Broken ----\nVARIABLE x\nInit == x =\n====";
    let file = outline_source(
        "Broken.tla",
        Language::TlaPlus,
        broken,
        &OutlineOptions::default(),
    )
    .expect("malformed tla outline");
    assert_eq!(file.language, "tla");
    assert!(file.error_count > 0);
}
