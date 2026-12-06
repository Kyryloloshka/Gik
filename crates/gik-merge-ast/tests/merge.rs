//! End-to-end tests of the structural 3-way merge.

use gik_merge_ast::languages::Language;
use gik_merge_ast::merger::{merge_3way, MergeOutcome};
use gik_merge_ast::syntax::has_errors;
use gik_merge_ast::textmerge::diff3;

fn resolved(base: &str, ours: &str, theirs: &str, lang: Language) -> String {
    match merge_3way(Some(base), ours, theirs, lang) {
        MergeOutcome::Resolved(s) => s,
        other => panic!("expected Resolved, got {other:?}"),
    }
}

/// Returns (merged_with_markers, reason).
fn conflict(base: &str, ours: &str, theirs: &str, lang: Language) -> (String, String) {
    match merge_3way(Some(base), ours, theirs, lang) {
        MergeOutcome::Conflict { merged_with_markers, reason, .. } => (merged_with_markers, reason),
        other => panic!("expected Conflict, got {other:?}"),
    }
}

fn pos(hay: &str, needle: &str) -> usize {
    hay.find(needle).unwrap_or_else(|| panic!("`{needle}` not found in:\n{hay}"))
}

#[test]
fn rust_adds_at_different_places() {
    let base = "fn x() {}\n\nfn y() {}\n";
    let ours = "fn a() {}\n\nfn x() {}\n\nfn y() {}\n";
    let theirs = "fn x() {}\n\nfn b() {}\n\nfn y() {}\n";
    let m = resolved(base, ours, theirs, Language::Rust);
    assert_eq!(m, "fn a() {}\n\nfn x() {}\n\nfn b() {}\n\nfn y() {}\n");
    assert!(!has_errors(&m, Language::Rust));
}

#[test]
fn rust_different_lines_of_same_fn_use_diff3() {
    let base = "fn f() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n    let d = 4;\n}\n";
    let ours = base.replace("let a = 1;", "let a = 10;");
    let theirs = base.replace("let d = 4;", "let d = 40;");
    let m = resolved(base, &ours, &theirs, Language::Rust);
    assert_eq!(m, "fn f() {\n    let a = 10;\n    let b = 2;\n    let c = 3;\n    let d = 40;\n}\n");
}

#[test]
fn rust_both_add_method_to_same_impl() {
    let base = "struct S;\n\nimpl S {\n    fn one(&self) {}\n}\n";
    let ours = "struct S;\n\nimpl S {\n    fn one(&self) {}\n\n    fn two(&self) {}\n}\n";
    let theirs = "struct S;\n\nimpl S {\n    fn one(&self) {}\n\n    fn three(&self) {}\n}\n";
    let m = resolved(base, ours, theirs, Language::Rust);
    assert_eq!(
        m,
        "struct S;\n\nimpl S {\n    fn one(&self) {}\n\n    fn two(&self) {}\n\n    fn three(&self) {}\n}\n"
    );
    assert!(!has_errors(&m, Language::Rust));
}

#[test]
fn rust_whitespace_only_change_yields_to_real_edit() {
    let base = "fn x() {\n    work();\n}\n\nfn y() {}\n";
    let ours = "fn y() {}\n\nfn x() {\n        work();\n}\n"; // reordered + reindented
    let theirs = "fn x() {\n    work();\n    more();\n}\n\nfn y() {}\n";
    let m = resolved(base, ours, theirs, Language::Rust);
    assert!(m.contains("more();"));
    assert_eq!(m.matches("fn x()").count(), 1);
}

#[test]
fn rust_same_line_changed_is_member_conflict() {
    let base = "fn a() {}\n\nfn f() {\n    let v = 1;\n}\n\nfn z() {}\n";
    let ours = base.replace("let v = 1;", "let v = 2;");
    let theirs = base.replace("let v = 1;", "let v = 3;");
    let (m, reason) = conflict(base, &ours, &theirs, Language::Rust);
    assert!(reason.contains("function_item:f"), "{reason}");
    assert!(m.contains("<<<<<<< ours") && m.contains("||||||| base") && m.contains(">>>>>>> theirs"));
    assert!(pos(&m, "fn a() {}") < pos(&m, "<<<<<<<"), "fn a stays outside markers:\n{m}");
    assert!(pos(&m, ">>>>>>> theirs") < pos(&m, "fn z() {}"), "fn z stays outside markers:\n{m}");
    assert_eq!(m.matches("<<<<<<<").count(), 1);
}

#[test]
fn rust_delete_vs_modify_conflicts() {
    let base = "fn a() {}\n\nfn f() { 1; }\n";
    let ours = "fn a() {}\n";
    let theirs = "fn a() {}\n\nfn f() { 2; }\n";
    let (m, reason) = conflict(base, ours, theirs, Language::Rust);
    assert!(reason.contains("function_item:f"));
    assert_eq!(
        m,
        "fn a() {}\n\n<<<<<<< ours\n||||||| base\nfn f() { 1; }\n=======\nfn f() { 2; }\n>>>>>>> theirs\n"
    );
}

#[test]
fn rust_nested_conflict_reason_has_path_and_other_members_merge() {
    let base = "impl S {\n    fn a() { 1 }\n    fn b() { 1 }\n}\n";
    let ours = "impl S {\n    fn a() { 2 }\n    fn b() { 1 }\n    fn o() {}\n}\n";
    let theirs = "impl S {\n    fn a() { 3 }\n    fn b() { 1 }\n}\n";
    let (m, reason) = conflict(base, ours, theirs, Language::Rust);
    assert!(reason.contains("impl_item:S > function_item:a"), "{reason}");
    assert!(m.contains("fn o() {}"));
}

#[test]
fn python_methods_added_to_same_class() {
    let base = "class A:\n    def one(self):\n        return 1\n";
    let ours = "class A:\n    def one(self):\n        return 1\n\n    def two(self):\n        return 2\n";
    let theirs = "class A:\n    def one(self):\n        return 1\n\n    def three(self):\n        return 3\n";
    let m = resolved(base, ours, theirs, Language::Python);
    assert_eq!(m.matches("class A").count(), 1);
    assert!(m.contains("def two") && m.contains("def three"));
    assert!(!has_errors(&m, Language::Python));
}

#[test]
fn typescript_imports_and_functions_on_both_sides() {
    let base = "import { a } from './a';\n\nexport function f() {\n  return a;\n}\n";
    let ours = "import { a } from './a';\nimport { b } from './b';\n\nexport function f() {\n  return a;\n}\n\nexport function g() {\n  return b;\n}\n";
    let theirs = "import { a } from './a';\nimport { c } from './c';\n\nexport function f() {\n  return a;\n}\n\nexport function h() {\n  return c;\n}\n";
    let m = resolved(base, ours, theirs, Language::TypeScript);
    for s in ["from './b'", "from './c'", "function g", "function h", "function f"] {
        assert!(m.contains(s), "missing {s}:\n{m}");
    }
    assert!(!has_errors(&m, Language::TypeScript));
}

#[test]
fn go_clean_merge() {
    let base = "package main\n\nfunc A() int {\n\treturn 1\n}\n";
    let ours = "package main\n\nfunc A() int {\n\treturn 1\n}\n\nfunc B() int {\n\treturn 2\n}\n";
    let theirs = "package main\n\nfunc A() int {\n\treturn 1\n}\n\nfunc C() int {\n\treturn 3\n}\n";
    let m = resolved(base, ours, theirs, Language::Go);
    assert!(m.contains("func B") && m.contains("func C") && m.contains("func A"));
    assert!(!has_errors(&m, Language::Go));
}

#[test]
fn java_clean_merge() {
    let base = "public class Foo {\n    int a() { return 1; }\n}\n";
    let ours = "public class Foo {\n    int a() { return 1; }\n\n    int b() { return 2; }\n}\n";
    let theirs = "public class Foo {\n    int a() { return 1; }\n\n    int c() { return 3; }\n}\n";
    let m = resolved(base, ours, theirs, Language::Java);
    assert_eq!(m.matches("class Foo").count(), 1);
    assert!(m.contains("int b()") && m.contains("int c()"));
    assert!(!has_errors(&m, Language::Java));
}

#[test]
fn broken_syntax_in_theirs_is_unsupported() {
    let base = "fn a() {}\n";
    let theirs = "fn a( {\n";
    assert!(matches!(merge_3way(Some(base), base, theirs, Language::Rust), MergeOutcome::Unsupported(_)));
    assert!(matches!(merge_3way(Some(theirs), base, base, Language::Rust), MergeOutcome::Unsupported(_)));
}

/// Headline case: both branches append a different function at the end of the file.
/// A line-based diff3 sees two insertions at the same spot and conflicts; the AST
/// merge sees two additions with different keys and keeps both.
#[test]
fn ast_resolves_where_line_merge_conflicts() {
    let base = "fn main() {}\n";
    let ours = "fn main() {}\n\nfn from_ours() {\n    1;\n}\n";
    let theirs = "fn main() {}\n\nfn from_theirs() {\n    2;\n}\n";
    assert!(diff3(base, ours, theirs).is_err(), "line merge should conflict");
    let m = resolved(base, ours, theirs, Language::Rust);
    assert_eq!(
        m,
        "fn main() {}\n\nfn from_ours() {\n    1;\n}\n\nfn from_theirs() {\n    2;\n}\n"
    );
    assert!(!has_errors(&m, Language::Rust));
}

#[test]
fn shifting_ordinal_keys_do_not_conflict() {
    // `expression_statement#n` keys shift when ours inserts a statement at the start.
    let base = "x();\ny();\nz();\n";
    let ours = "w();\nx();\ny();\nz();\n";
    let theirs = "x();\ny();\nz();\nq();\n";
    let m = resolved(base, ours, theirs, Language::JavaScript);
    for s in ["w();", "x();", "y();", "z();", "q();"] {
        assert_eq!(m.matches(s).count(), 1, "{s} in:\n{m}");
    }
}

#[test]
fn edited_import_on_both_sides_conflicts_instead_of_duplicating() {
    let base = "use a::{b, c};\n\nfn m() {}\n";
    let ours = "use a::{b, c, d};\n\nfn m() {}\n";
    let theirs = "use a::{b, c, e};\n\nfn m() {}\n";
    let (m, _) = conflict(base, ours, theirs, Language::Rust);
    assert!(m.contains("<<<<<<< ours"));
}

#[test]
fn no_base_adds_distinct_members() {
    let ours = "fn a() {}\n";
    let theirs = "fn b() {}\n";
    match merge_3way(None, ours, theirs, Language::Rust) {
        MergeOutcome::Resolved(m) => assert!(m.contains("fn a") && m.contains("fn b")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn identical_edits_and_one_sided_deletion() {
    let base = "fn a() {}\n\nfn b() {}\n\nfn c() {}\n";
    let ours = "fn a() {}\n\nfn c() {}\n"; // deletes b
    let theirs = "fn a() {}\n\nfn b() {}\n\nfn c() {}\n"; // unchanged
    let m = resolved(base, ours, theirs, Language::Rust);
    assert!(!m.contains("fn b"));
    assert!(m.contains("fn a") && m.contains("fn c"));
}

#[test]
fn trailing_comment_edits_in_separators_are_kept() {
    // The trailing comment after the last fn lives in a separator slot.
    let base = "fn a() {}\n";
    let ours = "fn a() {}\n// ours note\n";
    let theirs = "fn a() {}\n\nfn t() {}\n";
    let m = resolved(base, ours, theirs, Language::Rust);
    assert_eq!(m, "fn a() {}\n// ours note\n\nfn t() {}\n");
}

#[test]
fn trailing_comment_from_theirs_is_kept_when_ours_appends_fn() {
    let base = "fn a() {}\n";
    let ours = "fn a() {}\n\nfn o() {}\n";
    let theirs = "fn a() {}\n// theirs note\n";
    let m = resolved(base, ours, theirs, Language::Rust);
    assert_eq!(m, "fn a() {}\n// theirs note\n\nfn o() {}\n");
}

#[test]
fn both_edit_same_gap_differently_conflicts_not_drops() {
    let base = "fn a() {}\n\nfn b() {}\n";
    let ours = "fn a() {}\n// one\nfn b() {}\n";
    let theirs = "fn a() {}\n// two\nfn b() {}\n";
    let (m, _) = conflict(base, ours, theirs, Language::Rust);
    assert!(m.contains("// one") && m.contains("// two"), "{m}");
}

// Ordering: ours' additions come first, then theirs' (both append at the end).
#[test]
fn both_append_ours_first_then_theirs() {
    let base = "fn a() {}\n";
    let ours = "fn a() {}\n\nfn o1() {}\n\nfn o2() {}\n";
    let theirs = "fn a() {}\n\nfn t1() {}\n\nfn t2() {}\n";
    let m = resolved(base, ours, theirs, Language::Rust);
    assert_eq!(m, "fn a() {}\n\nfn o1() {}\n\nfn o2() {}\n\nfn t1() {}\n\nfn t2() {}\n");
}

#[test]
fn removed_import_not_paired_with_unrelated_additions() {
    let base = "use alpha::A;\nuse beta::B;\n\nfn m() {}\n";
    let ours = "use beta::B;\nuse gamma::C;\n\nfn m() {}\n";
    let theirs = "use beta::B;\nuse delta::D;\n\nfn m() {}\n";
    let m = resolved(base, ours, theirs, Language::Rust);
    assert_eq!(m, "use beta::B;\nuse gamma::C;\nuse delta::D;\n\nfn m() {}\n");
}

#[test]
fn deep_nesting_does_not_overflow_stack() {
    let depth = 3000;
    let nested = |inner: &str| format!("fn f() {{ {}{}{} }}\n", "{ ".repeat(depth), inner, " }".repeat(depth));
    let base = nested("1;");
    let out = merge_3way(Some(&base), &nested("2;"), &base, Language::Rust);
    // Either resolved or unsupported is fine; it just must not crash.
    assert!(matches!(out, MergeOutcome::Resolved(_) | MergeOutcome::Unsupported(_)));
}

#[test]
fn json_keeps_key_order_indent_and_newline() {
    let base = "{\n    \"scripts\": {\"a\": 1},\n    \"dependencies\": {\"x\": 1}\n}\n";
    let ours = "{\n    \"scripts\": {\"a\": 1},\n    \"dependencies\": {\"x\": 2}\n}\n";
    let theirs = "{\n    \"dependencies\": {\"x\": 1},\n    \"scripts\": {\"a\": 1},\n    \"name\": \"n\"\n}\n";
    let merged = resolved(base, ours, theirs, Language::Json);
    assert!(pos(&merged, "\"scripts\"") < pos(&merged, "\"dependencies\""));
    assert!(pos(&merged, "\"dependencies\"") < pos(&merged, "\"name\""));
    assert!(merged.contains("\n    \"dependencies\""), "4-space indent: {merged}");
    assert!(merged.contains("\"x\": 2"));
    assert!(merged.ends_with("}\n"));
}

#[test]
fn json_keeps_tabs_and_missing_trailing_newline() {
    let base = "{\n\t\"a\": 1\n}";
    let theirs = "{\n\t\"a\": 1,\n\t\"b\": 2\n}\n";
    assert_eq!(resolved(base, base, theirs, Language::Json), "{\n\t\"a\": 1,\n\t\"b\": 2\n}");
}

#[test]
fn json_keeps_crlf() {
    let base = "{\r\n  \"a\": 1\r\n}\r\n";
    let theirs = "{\r\n  \"a\": 1,\r\n  \"b\": 2\r\n}\r\n";
    assert_eq!(resolved(base, base, theirs, Language::Json), theirs);
}

#[test]
fn json_unparseable_side_is_unsupported() {
    let ok = "{\"a\": 1}\n";
    let jsonc = "{\n  // c\n  \"a\": 1\n}\n";
    for (b, o, t) in [(ok, jsonc, ok), (ok, ok, jsonc), (jsonc, ok, ok)] {
        assert!(matches!(
            merge_3way(Some(b), o, t, Language::Json),
            MergeOutcome::Unsupported(_)
        ));
    }
}

#[test]
fn json_conflict_uses_crlf_markers() {
    let base = "{\r\n  \"a\": 1\r\n}\r\n";
    let ours = "{\r\n  \"a\": 2\r\n}\r\n";
    let theirs = "{\r\n  \"a\": 3\r\n}\r\n";
    let (m, _) = conflict(base, ours, theirs, Language::Json);
    assert!(m.starts_with("<<<<<<< ours\r\n"));
    assert!(!m.replace("\r\n", "").contains('\n'));
}

#[test]
fn rust_conflict_markers_use_crlf() {
    let base = "fn x() {\r\n    1\r\n}\r\n";
    let ours = "fn x() {\r\n    2\r\n}\r\n";
    let theirs = "fn x() {\r\n    3\r\n}\r\n";
    let (m, _) = conflict(base, ours, theirs, Language::Rust);
    assert!(m.contains("<<<<<<< ours\r\n"), "{m:?}");
    assert!(!m.replace("\r\n", "").contains('\n'), "{m:?}");
}

/// Regression: alignment/assembly used to be quadratic in the number of members
/// (20k top-level fns took ~7 s in release). Must stay roughly linear.
#[test]
fn large_container_merges_in_linear_time() {
    fn fn_src(i: usize, v: &str) -> String {
        format!("fn f{i}(x: i32) -> i32 {{\n    let y = x + {i};\n    y * {v}\n}}\n")
    }
    let n = 20_000;
    let join = |edit: &dyn Fn(usize) -> &'static str, extra: &str| {
        let mut s = (0..n).map(|i| fn_src(i, edit(i))).collect::<Vec<_>>().join("\n");
        s.push_str(extra);
        s
    };
    let base = join(&|_| "0", "");
    let ours = join(&|i| if i % 10 == 0 { "1" } else { "0" }, "\nfn ours_new() {}\n");
    let theirs = join(&|i| if i % 10 == 5 { "2" } else { "0" }, "\nfn theirs_new() {}\n");
    let start = std::time::Instant::now();
    let merged = resolved(&base, &ours, &theirs, Language::Rust);
    let elapsed = start.elapsed();
    assert!(merged.contains("fn ours_new") && merged.contains("fn theirs_new"));
    assert!(pos(&merged, "fn ours_new") < pos(&merged, "fn theirs_new"));
    assert!(elapsed.as_secs_f64() < 6.0, "20k-fn merge took {elapsed:?} (quadratic regression?)");
}
