//! Formal-language extractors.
//!
//! Coq and Isabelle use bounded Rust scanners because no mature tree-sitter
//! grammar covers their extensible surface syntax. TLA+ and SMT-LIB2 use their
//! pinned tree-sitter grammars through the static grammar registry.

pub mod coq;
pub mod isabelle;
pub mod smtlib;
pub mod tla_plus;
