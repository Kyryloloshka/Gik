use super::*;

fn doc(src: &str, lang: Language) -> SyntaxDoc {
    parse(src, lang).unwrap_or_else(|e| panic!("parse failed: {e}"))
}

fn keys(c: &Container) -> Vec<&str> {
    c.members.iter().map(|m| m.key.as_str()).collect()
}

const RUST_SRC: &str = "//! crate docs\n\nuse std::fmt;\nuse std::io::{self, Read};\n\n/// A thing.\n#[derive(Debug, Clone)]\npub struct Foo {\n    a: i32,\n}\n\nimpl Foo {\n    pub fn new() -> Self {\n        Foo { a: 1 }\n    }\n\n    // helper\n    fn get(&self) -> i32 { self.a }\n}\n\nimpl fmt::Display for Foo {\n    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { Ok(()) }\n}\n\nfn main() {}\n// trailing\n";
const PY_SRC: &str = "import os\nfrom a import b\n\n@decorator\ndef top(x):\n    return x\n\nclass A:\n    x = 1\n\n    def f(self):\n        pass\n\n    @staticmethod\n    def g():\n        pass\n\nprint(1)\n";
const TS_SRC: &str = "import { a } from './a';\n\nexport class A {\n  x = 1;\n  f() { return 1; }\n}\n\ninterface I {\n  a: number;\n}\n\nfunction top() {}\nconst k = 5;\n";
const GO_SRC: &str = "package main\n\nimport \"fmt\"\n\ntype A struct{}\n\nfunc (r *A) F() {}\n\nfunc main() {\n\tfmt.Println(1)\n}\n";
const JAVA_SRC: &str = "package a;\n\nimport b.C;\n\npublic class A {\n    int x;\n\n    void f() {}\n    void f(int a) {}\n}\n";

#[test]
fn round_trip_languages() {
    let cases = [
        (Language::Rust, RUST_SRC),
        (Language::Python, PY_SRC),
        (Language::TypeScript, TS_SRC),
        (Language::Go, GO_SRC),
        (Language::Java, JAVA_SRC),
        (Language::JavaScript, "class A { f() {} }\nfunction g() {}\n"),
        (Language::C, "#include <stdio.h>\nint main(void) { return 0; }\n"),
        (Language::Cpp, "#include <a>\nnamespace n {\nclass A {\n int x;\n void f() {}\n};\n}\ntemplate<class T> class B {};\n"),
        (Language::CSharp, "using System;\nnamespace N {\n  class A {\n    void F() {}\n  }\n}\n"),
        (Language::Ruby, "require 'x'\n\nclass A < B\n  def x; end\nend\n\nmodule M\n  X = 1\nend\n"),
        (Language::Rust, ""),
        (Language::Rust, "\n\n"),
        (Language::Python, "# only comment\n"),
    ];
    for (lang, src) in cases {
        let d = doc(src, lang);
        assert_eq!(d.root.render(), src, "round trip failed for {:?}", lang);
        assert_eq!(d.root.separators.len(), d.root.members.len() + 1);
    }
}

#[test]
fn rust_keys() {
    let d = doc(RUST_SRC, Language::Rust);
    assert_eq!(
        keys(&d.root),
        vec![
            "line_comment#0",
            "use_declaration:use std::fmt;",
            "use_declaration:use std::io::{self, Read};",
            "struct_item:Foo",
            "impl_item:Foo",
            "impl_item:fmt::Display for Foo",
            "function_item:main",
        ]
    );
}

#[test]
fn rust_inner_doc_comment_standalone_member() {
    let d = doc(RUST_SRC, Language::Rust);
    // `//! crate docs` is followed by a blank line, so it is not attached to `use`.
    assert_eq!(d.root.members[0].key, "line_comment#0");
    assert_eq!(d.root.members[1].key, "use_declaration:use std::fmt;");
}

#[test]
fn rust_impl_children() {
    let d = doc(RUST_SRC, Language::Rust);
    let imp = d.root.members.iter().find(|m| m.key == "impl_item:Foo").unwrap();
    let c = imp.children.as_ref().expect("impl is a container");
    assert_eq!(keys(&c.body), vec!["function_item:new", "function_item:get"]);
    assert!(c.body.members[1].text.starts_with("// helper"));
    assert_eq!(format!("{}{}{}", c.head, c.body.render(), c.tail), imp.text);
    assert!(c.head.ends_with('{') && c.tail.ends_with('}'));
}

#[test]
fn doc_comment_and_attribute_attach_to_struct() {
    let d = doc(RUST_SRC, Language::Rust);
    let s = d.root.members.iter().find(|m| m.key == "struct_item:Foo").unwrap();
    assert!(s.text.starts_with("/// A thing.\n#[derive(Debug, Clone)]\npub struct Foo"));
}

#[test]
fn python_class_nested_container_and_decorators() {
    let d = doc(PY_SRC, Language::Python);
    assert_eq!(
        keys(&d.root),
        vec![
            "import_statement:import os",
            "import_from_statement:from a import b",
            "function_definition:top",
            "class_definition:A",
            "expression_statement#0",
        ]
    );
    let top = &d.root.members[2];
    assert!(top.text.starts_with("@decorator\ndef top"));
    let cls = d.root.members[3].children.as_ref().expect("class is a container");
    assert_eq!(
        keys(&cls.body),
        vec!["expression_statement#0", "function_definition:f", "function_definition:g"]
    );
    assert!(cls.body.members[2].text.starts_with("@staticmethod"));
}

#[test]
fn duplicate_keys_are_suffixed() {
    let d = doc(JAVA_SRC, Language::Java);
    let cls = d.root.members.iter().find(|m| m.key == "class_declaration:A").unwrap();
    let body = &cls.children.as_ref().unwrap().body;
    assert_eq!(
        keys(body),
        vec!["field_declaration:x", "method_declaration:f", "method_declaration:f~1"]
    );
}

#[test]
fn go_and_ts_members() {
    let g = doc(GO_SRC, Language::Go);
    assert!(keys(&g.root).contains(&"function_declaration:main"));
    assert!(g.root.members.iter().any(|m| m.kind == "method_declaration" && m.key.ends_with("F")));
    let t = doc(TS_SRC, Language::TypeScript);
    let k = keys(&t.root);
    assert!(k.contains(&"class_declaration:A"), "{k:?}");
    assert!(k.contains(&"interface_declaration:I"), "{k:?}");
    let cls = t.root.members.iter().find(|m| m.key == "class_declaration:A").unwrap();
    assert!(cls.text.starts_with("export class A"));
    assert!(cls.children.is_some());
}

#[test]
fn has_errors_detects_broken_code() {
    assert!(has_errors("fn main( {", Language::Rust));
    assert!(has_errors("def f(:\n  pass\n", Language::Python));
    assert!(!has_errors(RUST_SRC, Language::Rust));
    assert!(parse("fn main( {", Language::Rust).is_err());
}

#[test]
fn fingerprint_ignores_whitespace() {
    let a = "fn f(x: i32) -> i32 {\n    let y = x + 1;\n    y\n}\n";
    let b = "fn f(x: i32)   ->  i32 {\n\t\tlet y = x +\n 1;\n   y }\n";
    let da = doc(a, Language::Rust);
    let db = doc(b, Language::Rust);
    assert_eq!(da.root.members[0].fingerprint, db.root.members[0].fingerprint);
    let dc = doc("fn f(x: i32) -> i32 { x }\n", Language::Rust);
    assert_ne!(da.root.members[0].fingerprint, dc.root.members[0].fingerprint);
}

#[test]
fn other_languages_nest_containers() {
    let cases = [
        (Language::Cpp, "namespace n {
class A {
 int x;
 void f() {}
};
}
", "namespace_definition:n", 1),
        (Language::CSharp, "namespace N {
  class A {
    void F() {}
  }
}
", "namespace_declaration:N", 1),
        (Language::Ruby, "class A < B
  def x; end
  def y; end
end
", "class:A", 2),
        (Language::Java, JAVA_SRC, "class_declaration:A", 3),
        (Language::JavaScript, "export class A {
  f() {}
}
", "class_declaration:A", 1),
    ];
    for (lang, src, key, n) in cases {
        let d = doc(src, lang);
        let m = d.root.members.iter().find(|m| m.key == key).unwrap_or_else(|| panic!("{lang:?}: no {key} in {:?}", keys(&d.root)));
        let c = m.children.as_ref().unwrap_or_else(|| panic!("{lang:?}: {key} not a container"));
        assert_eq!(c.body.members.len(), n, "{lang:?}");
        assert_eq!(d.root.render(), src);
    }
}

#[test]
fn json_is_unsupported() {
    assert!(matches!(parse("{}", Language::Json), Err(ParseError::Unsupported(_))));
}

fn fp(src: &str, lang: Language, idx: usize) -> String {
    doc(src, lang).root.members[idx].fingerprint.clone()
}

#[test]
fn fingerprint_is_structure_aware_for_python() {
    let a = "def f(x):
    if x:
        a
        b
";
    let b = "def f(x):
    if x:
        a
    b
";
    assert_ne!(fp(a, Language::Python, 0), fp(b, Language::Python, 0));
    // Same structure, different indent width.
    let c = "def f(x):
  if x:
    a
    b
";
    assert_eq!(fp(a, Language::Python, 0), fp(c, Language::Python, 0));
}

#[test]
fn fingerprint_reindented_rust_fn_equal() {
    let a = "fn f() {
    if x {
        g();
    }
}
";
    let b = "fn f() {
if x {
g();
}
}
";
    assert_eq!(fp(a, Language::Rust, 0), fp(b, Language::Rust, 0));
}

#[test]
fn fingerprint_preserves_string_literal_whitespace() {
    let a = "fn f() { g(\"hello \"); }
";
    let b = "fn f() { g(\"hello\"); }
";
    assert_ne!(fp(a, Language::Rust, 0), fp(b, Language::Rust, 0));
    let c = "x = \"hello \"
";
    let d = "x = \"hello\"
";
    assert_ne!(fp(c, Language::Python, 0), fp(d, Language::Python, 0));
}

#[test]
fn fingerprint_includes_absorbed_tokens() {
    let all = |src: &str, lang| {
        doc(src, lang).root.members.iter().map(|m| m.fingerprint.clone()).collect::<Vec<_>>().join("|")
    };
    assert_ne!(all("class A {}
", Language::TypeScript), all("class A {};
", Language::TypeScript));
    let semi = "interface I {
  a: number;
}
";
    let comma = "interface I {
  a: number,
}
";
    let body = |s: &str| {
        let d = doc(s, Language::TypeScript);
        let c = d.root.members[0].children.as_ref().unwrap();
        c.body.members[0].fingerprint.clone()
    };
    assert_ne!(body(semi), body(comma));
    assert_eq!(doc(comma, Language::TypeScript).root.render(), comma);
    // C++ trailing `;` after a class is absorbed into the member.
    let with = "class A {};
";
    let d = doc(with, Language::Cpp);
    assert_eq!(d.root.render(), with);
    assert!(d.root.members.iter().any(|m| m.fingerprint.contains(';')));
}

#[test]
fn ts_decorators_attach_to_following_member() {
    let src = "class A {
  @Input() name: string;
  @Dec() m() {}
  @Dec()
  n() {}
}
";
    let d = doc(src, Language::TypeScript);
    let body = &d.root.members[0].children.as_ref().unwrap().body;
    assert_eq!(body.members.len(), 3, "{:?}", keys(body));
    assert!(body.members[0].text.starts_with("@Input()"));
    assert!(body.members[1].text.starts_with("@Dec() m()"), "{:?}", body.members[1].text);
    assert!(body.members[1].key.contains("m"), "{}", body.members[1].key);
    assert!(body.members[2].text.starts_with("@Dec()
  n()"));
    assert_eq!(d.root.render(), src);
    let js = "class A {
  @Dec() m() {}
}
";
    let d = doc(js, Language::JavaScript);
    assert_eq!(d.root.members[0].children.as_ref().unwrap().body.members.len(), 1);
}

#[test]
fn rust_impl_keys_include_generics() {
    let src = "impl<T: A> X for Foo<T> {}
impl<T: B> X for Foo<T> {}
impl  <T:  A>  X for Foo<T> {}
";
    let d = doc(src, Language::Rust);
    let k = keys(&d.root);
    assert_ne!(k[0], k[1]);
    assert!(!k[1].contains('~') || k[0] != k[1]);
    assert!(k[2].ends_with("~1") && k[2].starts_with(k[0]), "{k:?}");
}

#[test]
fn cpp_qualified_names_are_full_keys() {
    let src = "void A::f() {}
void B::f() {}
int N::C::g(int a) { return a; }
";
    let d = doc(src, Language::Cpp);
    assert_eq!(
        keys(&d.root),
        vec!["function_definition:A::f", "function_definition:B::f", "function_definition:N::C::g"]
    );
}

#[test]
fn crlf_round_trip() {
    let rust = RUST_SRC.replace('\n', "\r\n");
    let d = doc(&rust, Language::Rust);
    assert_eq!(d.root.render(), rust);
    let imp = d.root.members.iter().find(|m| m.key == "impl_item:Foo").unwrap();
    assert!(imp.children.is_some());
    let py = PY_SRC.replace('\n', "\r\n");
    let d = doc(&py, Language::Python);
    assert_eq!(d.root.render(), py);
}

#[test]
fn python_class_leading_comment_attaches_to_first_method() {
    let src = "class A:  # header
    # about f
    def f(self):
        pass

    def g(self):
        pass
";
    let d = doc(src, Language::Python);
    assert_eq!(d.root.render(), src);
    let c = d.root.members[0].children.as_ref().unwrap();
    assert_eq!(keys(&c.body), vec!["function_definition:f", "function_definition:g"]);
    assert!(c.body.members[0].text.starts_with("# about f
    def f"));
    assert!(c.head.ends_with("# header"), "{:?}", c.head);
    // Blank-line separated comment stays a standalone member.
    let src2 = "class A:
    # lone

    def f(self):
        pass
";
    let d2 = doc(src2, Language::Python);
    assert_eq!(d2.root.render(), src2);
    let c2 = d2.root.members[0].children.as_ref().unwrap();
    assert_eq!(c2.body.members.len(), 2);
}
