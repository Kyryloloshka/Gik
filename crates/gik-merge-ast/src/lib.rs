//! Structure-aware (syntax tree) 3-way merge for source files.
//!
//! Pipeline: [`syntax`] parses a file with tree-sitter into a *member tree*,
//! [`align`] decides which members of base/ours/theirs are "the same" member,
//! [`merger`] merges the trees, and [`textmerge`] provides the line-based diff3
//! that is used for members modified on both sides.

pub mod align;
pub mod languages;
pub mod merger;
pub mod syntax;
pub mod textmerge;
