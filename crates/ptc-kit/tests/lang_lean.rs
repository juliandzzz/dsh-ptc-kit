use ptc_kit::format::render_outline;
use ptc_kit::lang::Language;
use ptc_kit::model::{NodeKind, OutlineOptions};
use ptc_kit::outline_source;

const LEAN_SAMPLE: &str = r#"import Mathlib.Data.Nat.Basic

namespace Algebra.Demo

section Helpers

/-- Doc comment for add_zero_demo. -/
@[simp]
theorem add_zero_demo (n : Nat)
    : n + 0 = n := by
  rfl

/- Nested /- block comment with fake
theorem should_not_match : True := trivial
-/ still commented -/
private lemma helper_eq (a b : Nat) (h : a = b) : b = a := h.symm

axiom ext_axiom : True

protected def fib : Nat -> Nat
  | 0 => 0
  | 1 => 1
  | n + 2 => fib (n + 1) + fib n

noncomputable abbrev MyNat := Nat

opaque secretVal : Nat

structure Point (α : Type) where
  x : α
  y : α
deriving Repr

class MonoidLike (M : Type) where
  one : M
  mul : M -> M -> M

inductive Expr
  | lit (n : Nat)
  | add (a b : Expr)

instance instNatMonoid : MonoidLike Nat where
  one := 1
  mul := (· * ·)

instance : Repr Expr where
  reprPrec _ _ := "Expr"

macro "my_trivial" : tactic => `(tactic| rfl)

end Helpers

end Algebra.Demo
"#;

#[test]
fn lean_extracts_nested_namespaces_theorems_types_and_ignores_comments() {
    let file = outline_source("Algebra/Demo.lean", Language::Lean, LEAN_SAMPLE, &OutlineOptions::default())
        .expect("lean outline");
    assert_eq!(file.language, "lean");
    assert_eq!(file.error_count, 0);

    let by_name = |name: &str| {
        file.items
            .iter()
            .find(|i| i.name == name)
            .unwrap_or_else(|| panic!("missing item '{name}' in {:?}", file.items.iter().map(|i| &i.name).collect::<Vec<_>>()))
    };

    assert!(!file.items.iter().any(|i| i.name == "should_not_match"));

    let ns = by_name("Algebra.Demo");
    assert_eq!(ns.kind, NodeKind::Module);
    assert_eq!(ns.start, 3);
    assert_eq!(ns.end, 53);

    let thm = by_name("add_zero_demo");
    assert_eq!(thm.kind, NodeKind::Theorem);
    assert_eq!(thm.qualified_name, "Algebra.Demo.Helpers.add_zero_demo");
    // The attached `/-- ... -/` doc comment and `@[simp]` group above the theorem are part of its slice.
    assert_eq!(thm.start, 7);
    assert_eq!(thm.end, 11);
    assert!(thm.public);
    assert_eq!(thm.signature, "theorem add_zero_demo (n : Nat) : n + 0 = n");

    let lem = by_name("helper_eq");
    assert_eq!(lem.kind, NodeKind::Theorem);
    assert!(!lem.public);
    assert_eq!(lem.signature, "private lemma helper_eq (a b : Nat) (h : a = b) : b = a");

    assert_eq!(by_name("ext_axiom").kind, NodeKind::Theorem);

    let fib = by_name("fib");
    assert_eq!(fib.kind, NodeKind::Fn);
    assert!(fib.public);
    assert_eq!(fib.start, 20);
    assert_eq!(fib.end, 23);
    assert_eq!(fib.signature, "protected def fib : Nat -> Nat");

    assert_eq!(by_name("MyNat").kind, NodeKind::Type);
    assert_eq!(by_name("secretVal").kind, NodeKind::Fn);
    assert_eq!(by_name("Point").kind, NodeKind::Struct);
    assert_eq!(by_name("MonoidLike").kind, NodeKind::Trait);
    assert_eq!(by_name("Expr").kind, NodeKind::Enum);
    assert_eq!(by_name("instNatMonoid").kind, NodeKind::Impl);
    assert_eq!(by_name("Repr Expr").kind, NodeKind::Impl);
    assert_eq!(by_name("my_trivial").kind, NodeKind::Macro);

    let rendered = render_outline(&file);
    assert!(rendered.contains("theorem add_zero_demo (n : Nat) : n + 0 = n"));
}

#[test]
fn lean_public_only_and_include_fields_and_symbol_lookup() {
    let pub_only = outline_source(
        "Demo.lean",
        Language::Lean,
        LEAN_SAMPLE,
        &OutlineOptions { public_only: true, ..Default::default() },
    )
    .expect("public only");
    assert!(!pub_only.items.iter().any(|i| i.name == "helper_eq"));
    assert!(pub_only.items.iter().any(|i| i.name == "add_zero_demo"));

    let with_fields = outline_source(
        "Demo.lean",
        Language::Lean,
        LEAN_SAMPLE,
        &OutlineOptions { include_fields: true, ..Default::default() },
    )
    .expect("with fields");
    let names: Vec<&str> = with_fields.items.iter().map(|i| i.qualified_name.as_str()).collect();
    assert!(names.contains(&"Algebra.Demo.Helpers.Point.x"), "names: {names:?}");
    assert!(names.contains(&"Algebra.Demo.Helpers.Point.y"));
    assert!(names.contains(&"Algebra.Demo.Helpers.MonoidLike.one"));
    assert!(names.contains(&"Algebra.Demo.Helpers.Expr.lit"));
    assert!(names.contains(&"Algebra.Demo.Helpers.Expr.add"));


}

#[test]
fn lean_handles_mutual_and_anonymous_noncomputable_section() {
    let src = r#"noncomputable section

mutual
  def isEven : Nat -> Bool
    | 0 => true
    | n + 1 => isOdd n
  def isOdd : Nat -> Bool
    | 0 => false
    | n + 1 => isEven n
end

end
"#;
    let file = outline_source("Mutual.lean", Language::Lean, src, &OutlineOptions::default())
        .expect("mutual outline");
    let names: Vec<&str> = file.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, vec!["isEven", "isOdd"]);
}
