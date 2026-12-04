//! Tree-sitter based syntax layer.
//!
//! Parses a source file into a *member tree*: an ordered list of members
//! (top-level items, class/impl members, ...) separated by the exact original
//! whitespace, so the file can be rebuilt byte-for-byte via [`Container::render`].

use crate::languages::Language;
use std::cell::Cell;
use std::collections::HashMap;
use tree_sitter::Node;

/// A parsed source file.
#[derive(Debug, Clone)]
pub struct SyntaxDoc {
    /// The original source text.
    pub source: String,
    /// The file-level container.
    pub root: Container,
}

/// An ordered list of members with the exact text between them.
///
/// `separators.len() == members.len() + 1`; `separators[0]` precedes the first
/// member and the last separator holds all trailing content.
#[derive(Debug, Clone, Default)]
pub struct Container {
    pub members: Vec<Member>,
    pub separators: Vec<String>,
}

/// One item in a [`Container`] (function, struct, import, method, ...).
#[derive(Debug, Clone)]
pub struct Member {
    /// Identity used to match members across versions, e.g. `function_item:main`.
    pub key: String,
    /// Tree-sitter node kind of the (unwrapped) declaration.
    pub kind: String,
    /// Exact source text, including attached leading comments/attributes/decorators.
    pub text: String,
    /// Whitespace-insensitive token fingerprint of `text`.
    pub fingerprint: String,
    /// Present when the member is itself a container (class, impl, mod, ...).
    pub children: Option<Box<ContainerMember>>,
}

/// The inside of a container member: `text == head + body.render() + tail`.
#[derive(Debug, Clone)]
pub struct ContainerMember {
    /// Text from the member start up to (not including) the whitespace before the first child.
    pub head: String,
    /// The nested members.
    pub body: Container,
    /// Text after the last child's trailing whitespace through the end of the member.
    pub tail: String,
}

/// Why a document could not be turned into a member tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The language has no tree-sitter grammar.
    Unsupported(String),
    /// The source contains syntax errors (or the parser failed).
    SyntaxError(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Unsupported(m) | ParseError::SyntaxError(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ParseError {}

impl Container {
    /// Rebuilds the source text: `sep[0] + m0 + sep[1] + ... + sep[n]`.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for (i, m) in self.members.iter().enumerate() {
            out.push_str(self.separators.get(i).map(String::as_str).unwrap_or(""));
            out.push_str(&m.render());
        }
        out.push_str(
            self.separators
                .get(self.members.len())
                .map(String::as_str)
                .unwrap_or(""),
        );
        out
    }
}

impl Member {
    /// Renders the member: rebuilt from children when it is a container, else `text`.
    pub fn render(&self) -> String {
        match &self.children {
            Some(c) => format!("{}{}{}", c.head, c.body.render(), c.tail),
            None => self.text.clone(),
        }
    }
}

/// Parses `source` into a member tree. Fails on syntax errors.
pub fn parse(source: &str, lang: Language) -> Result<SyntaxDoc, ParseError> {
    let tree = parse_tree(source, lang)?;
    let root = tree.root_node();
    if root.has_error() {
        return Err(ParseError::SyntaxError(format!(
            "{} source contains syntax errors",
            lang.name()
        )));
    }
    let b = Builder {
        src: source,
        lang,
        span_error: Cell::new(false),
    };
    let container = b.build_container(root, 0, source.len(), &[]);
    if b.span_error.get() {
        return Err(ParseError::SyntaxError("internal span error".into()));
    }
    Ok(SyntaxDoc {
        source: source.to_string(),
        root: container,
    })
}

/// True if the source has ERROR/MISSING nodes. Languages without a grammar return false.
pub fn has_errors(source: &str, lang: Language) -> bool {
    match parse_tree(source, lang) {
        Ok(tree) => tree.root_node().has_error(),
        Err(ParseError::Unsupported(_)) => false,
        Err(ParseError::SyntaxError(_)) => true,
    }
}

fn parse_tree(source: &str, lang: Language) -> Result<tree_sitter::Tree, ParseError> {
    let ts = lang
        .ts_language()
        .ok_or_else(|| ParseError::Unsupported(format!("{} has no tree-sitter grammar", lang.name())))?;
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&ts)
        .map_err(|e| ParseError::Unsupported(format!("grammar load failed: {e}")))?;
    parser
        .parse(source, None)
        .ok_or_else(|| ParseError::SyntaxError("parser produced no tree".into()))
}

/// Collapses all whitespace runs to single spaces.
fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_comment(n: Node) -> bool {
    n.kind().contains("comment")
}

/// Nodes that attach to the following member.
fn is_attachable(n: Node) -> bool {
    is_comment(n) || matches!(n.kind(), "attribute_item" | "decorator")
}

/// Nodes whose exact text is significant (whitespace inside is not insignificant).
fn is_exact_text(n: Node) -> bool {
    let k = n.kind();
    k.contains("string")
        || k.contains("char_literal")
        || k.contains("character")
        || k.contains("heredoc")
        || k.contains("regex")
        || k.contains("raw_literal")
}

/// Appends a structure-aware, whitespace-insensitive serialization of `n`:
/// named inner nodes become `(kind child ...)`, leaf tokens their exact text,
/// comments their whitespace-normalized text. Text not covered by any child
/// (other than whitespace) is kept as well.
fn serialize(n: Node, src: &str, out: &mut String) {
    let text = src.get(n.byte_range()).unwrap_or("");
    if is_comment(n) {
        out.push_str(&normalize_ws(text));
    } else if n.child_count() == 0 || is_exact_text(n) {
        out.push_str(text);
    } else {
        let named = n.is_named();
        if named {
            out.push('(');
            out.push_str(n.kind());
        }
        let mut first = !named;
        let mut pos = n.start_byte();
        let sep = |out: &mut String, first: &mut bool| {
            if !*first {
                out.push(' ');
            }
            *first = false;
        };
        let mut cur = n.walk();
        for c in n.children(&mut cur) {
            let gap = src.get(pos..c.start_byte()).unwrap_or("");
            if !gap.trim().is_empty() {
                sep(out, &mut first);
                out.push_str(&normalize_ws(gap));
            }
            sep(out, &mut first);
            serialize(c, src, out);
            pos = c.end_byte();
        }
        let gap = src.get(pos..n.end_byte()).unwrap_or("");
        if !gap.trim().is_empty() {
            sep(out, &mut first);
            out.push_str(&normalize_ws(gap));
        }
        if named {
            out.push(')');
        }
    }
}

/// A member before its text/children are materialised.
struct Span<'t> {
    start: usize,
    end: usize,
    /// Attached leading nodes, trailing same-line comments and absorbed `;`/`,` tokens.
    extra: Vec<Node<'t>>,
    main: Node<'t>,
}

struct Builder<'a> {
    src: &'a str,
    lang: Language,
    /// Set when a span did not map onto valid source text (reported by `parse`).
    span_error: Cell<bool>,
}

impl<'a> Builder<'a> {
    fn text(&self, start: usize, end: usize) -> &'a str {
        match self.src.get(start..end) {
            Some(t) => t,
            None => {
                debug_assert!(false, "invalid span {start}..{end}");
                self.span_error.set(true);
                ""
            }
        }
    }

    fn node_text(&self, n: Node) -> &'a str {
        self.text(n.start_byte(), n.end_byte())
    }

    /// Splits the named children of `parent` into member spans.
    /// `lead` are comments outside `parent` that attach to its first member.
    fn spans<'t>(&self, parent: Node<'t>, lead: &[Node<'t>]) -> Vec<Span<'t>> {
        let mut spans: Vec<Span<'t>> = Vec::new();
        let mut pending: Vec<Node<'t>> = lead.to_vec();
        let mut cur = parent.walk();
        for child in parent.children(&mut cur) {
            if !child.is_named() {
                // A `;` or `,` directly after a member (C/C++ `class A {};`,
                // interface `a: number;`) belongs to it.
                if matches!(child.kind(), ";" | ",") && pending.is_empty() {
                    if let Some(last) = spans.last_mut() {
                        if self.text(last.end, child.start_byte()).trim().is_empty() {
                            last.end = child.end_byte();
                            last.extra.push(child);
                        }
                    }
                }
                continue;
            }
            // Pending leading nodes separated by a blank line stand alone.
            if let Some(prev) = pending.last() {
                if self.blank_line_between(prev.end_byte(), child.start_byte()) {
                    self.flush(&mut pending, &mut spans);
                }
            }
            if is_attachable(child) {
                // Same-line trailing comment of the previous member.
                if pending.is_empty() && is_comment(child) {
                    if let Some(last) = spans.last_mut() {
                        if last.main.end_position().row == child.start_position().row
                            && !self.text(last.end, child.start_byte()).contains('\n')
                        {
                            last.end = child.end_byte();
                            last.extra.push(child);
                            continue;
                        }
                    }
                }
                pending.push(child);
                continue;
            }
            let start = pending.first().map(|n| n.start_byte()).unwrap_or(child.start_byte());
            spans.push(Span {
                start,
                end: child.end_byte(),
                extra: std::mem::take(&mut pending),
                main: child,
            });
        }
        // Trailing pending nodes stay in the following separator/tail.
        spans
    }

    fn flush<'t>(&self, pending: &mut Vec<Node<'t>>, spans: &mut Vec<Span<'t>>) {
        for n in pending.drain(..) {
            spans.push(Span {
                start: n.start_byte(),
                end: n.end_byte(),
                extra: Vec::new(),
                main: n,
            });
        }
    }

    fn blank_line_between(&self, a: usize, b: usize) -> bool {
        // Some grammars include the line's `\n` in the comment node itself.
        let own = usize::from(self.text(a.saturating_sub(1), a) == "\n");
        self.text(a, b).matches('\n').count() + own >= 2
    }

    /// Builds the container whose members are the named children of `parent`.
    /// `[start, end)` is the region the container's separators must cover.
    fn build_container<'t>(&self, parent: Node<'t>, start: usize, end: usize, lead: &[Node<'t>]) -> Container {
        let spans = self.spans(parent, lead);
        let mut c = Container::default();
        let mut prev_end = start;
        let mut counters: HashMap<String, usize> = HashMap::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        for sp in &spans {
            c.separators.push(self.text(prev_end, sp.start).to_string());
            c.members.push(self.build_member(sp, &mut counters, &mut seen));
            prev_end = sp.end;
        }
        c.separators.push(self.text(prev_end, end).to_string());
        c
    }

    fn build_member(
        &self,
        sp: &Span,
        counters: &mut HashMap<String, usize>,
        seen: &mut HashMap<String, usize>,
    ) -> Member {
        let text = self.text(sp.start, sp.end).to_string();
        let mut nodes: Vec<Node> = sp.extra.clone();
        nodes.push(sp.main);
        nodes.sort_by_key(|n| n.start_byte());
        let mut fingerprint = String::new();
        for (i, n) in nodes.iter().enumerate() {
            if i > 0 {
                fingerprint.push(' ');
            }
            serialize(*n, self.src, &mut fingerprint);
        }

        let inner = self.unwrap(sp.main);
        let kind = inner.kind().to_string();
        let base_key = if let Some(norm) = self.import_text(sp.main, inner) {
            format!("{kind}:{norm}")
        } else if let Some(name) = self.name_of(inner) {
            format!("{kind}:{name}")
        } else {
            let n = counters.entry(kind.clone()).or_insert(0);
            let key = format!("{kind}#{n}");
            *n += 1;
            key
        };
        let dup = seen.entry(base_key.clone()).or_insert(0);
        let key = if *dup == 0 {
            base_key
        } else {
            format!("{base_key}~{dup}")
        };
        *dup += 1;

        let children = self.container_children(sp, inner);
        Member {
            key,
            kind,
            text,
            fingerprint,
            children,
        }
    }

    /// Splits a container-kind member into head / nested members / tail.
    fn container_children(&self, sp: &Span, inner: Node) -> Option<Box<ContainerMember>> {
        if !self.lang.container_kinds().contains(&inner.kind()) {
            return None;
        }
        let body_node = inner.child_by_field_name("body")?;
        // Python: a comment on the first line(s) of the body is a child of the
        // class node, before the `block`; attach it to the first member unless
        // it sits on the header line.
        let mut lead: Vec<Node> = Vec::new();
        let mut header_row = None;
        let mut w = inner.walk();
        for c in inner.children(&mut w) {
            if c.start_byte() >= body_node.start_byte() {
                break;
            }
            if is_comment(c) {
                if header_row.is_some_and(|r| c.start_position().row > r) {
                    lead.push(c);
                }
            } else {
                header_row = Some(c.end_position().row);
            }
        }
        let spans = self.spans(body_node, &lead);
        let first = spans.first()?;
        let last = spans.last()?;
        if first.start < sp.start || last.end > sp.end {
            return None;
        }
        let head_full = self.text(sp.start, first.start);
        let head = head_full.trim_end();
        let tail_full = self.text(last.end, sp.end);
        let tail = tail_full.trim_start();
        let region_start = sp.start + head.len();
        let region_end = last.end + (tail_full.len() - tail.len());
        let body = self.build_container(body_node, region_start, region_end, &lead);
        Some(Box::new(ContainerMember {
            head: head.to_string(),
            body,
            tail: tail.to_string(),
        }))
    }

    /// Looks through wrapper nodes (decorators, `export`, `template<>`).
    fn unwrap<'t>(&self, n: Node<'t>) -> Node<'t> {
        let mut cur = n;
        loop {
            let next = match cur.kind() {
                "decorated_definition" => cur.child_by_field_name("definition"),
                "export_statement" => cur.child_by_field_name("declaration"),
                "template_declaration" => {
                    let mut w = cur.walk();
                    let last = cur.named_children(&mut w).filter(|c| !is_comment(*c)).last();
                    last
                }
                _ => None,
            };
            match next {
                Some(x) => cur = x,
                None => return cur,
            }
        }
    }

    /// Normalized text for import-like members.
    fn import_text(&self, outer: Node, inner: Node) -> Option<String> {
        let is_import = self.lang.import_kinds().contains(&inner.kind())
            || (outer.kind() == "export_statement" && outer.child_by_field_name("source").is_some())
            || (self.lang == Language::Ruby
                && inner.kind() == "call"
                && inner.child_by_field_name("receiver").is_none()
                && inner
                    .child_by_field_name("method")
                    .map(|m| matches!(self.node_text(m), "require" | "require_relative" | "load"))
                    .unwrap_or(false));
        is_import.then(|| normalize_ws(self.node_text(outer)))
    }

    /// The declared name of a node, if it has one.
    fn name_of(&self, n: Node) -> Option<String> {
        match (self.lang, n.kind()) {
            (Language::Rust, "impl_item") => {
                let ty = normalize_ws(self.node_text(n.child_by_field_name("type")?));
                let generics = n
                    .child_by_field_name("type_parameters")
                    .map(|g| normalize_ws(self.node_text(g)))
                    .unwrap_or_default();
                let head = match n.child_by_field_name("trait") {
                    Some(t) => format!("{} for {}", normalize_ws(self.node_text(t)), ty),
                    None => ty,
                };
                return Some(format!("{generics}{}{head}", if generics.is_empty() { "" } else { " " }));
            }
            (Language::Go, "method_declaration") => {
                let name = self.node_text(n.child_by_field_name("name")?);
                let recv = n.child_by_field_name("receiver").and_then(|r| {
                    let mut w = r.walk();
                    let first = r.named_children(&mut w).next();
                    first.and_then(|p| p.child_by_field_name("type"))
                });
                return Some(match recv {
                    Some(t) => format!("{}.{}", self.node_text(t).trim_start_matches('*'), name),
                    None => name.to_string(),
                });
            }
            _ => {}
        }
        if let Some(name) = n.child_by_field_name("name") {
            return Some(normalize_ws(self.node_text(name)));
        }
        // C/C++/Java style: descend through `declarator` fields.
        let mut cur = n;
        let mut descended = false;
        while let Some(d) = cur.child_by_field_name("declarator") {
            cur = d;
            descended = true;
            // C++ `A::f`: key on the full qualified name.
            if cur.kind() == "qualified_identifier" {
                return Some(normalize_ws(self.node_text(cur)));
            }
            if let Some(name) = cur.child_by_field_name("name") {
                return Some(normalize_ws(self.node_text(name)));
            }
        }
        if descended {
            return Some(normalize_ws(self.node_text(cur)));
        }
        // Wrapper declarations (Go type/var/const, JS `const`, C# fields).
        self.name_in_children(n, 2)
    }

    fn name_in_children(&self, n: Node, depth: usize) -> Option<String> {
        if depth == 0 {
            return None;
        }
        let mut w = n.walk();
        for c in n.named_children(&mut w) {
            if matches!(
                c.kind(),
                "type_spec" | "const_spec" | "var_spec" | "variable_declarator" | "variable_declaration"
            ) {
                if let Some(name) = c.child_by_field_name("name") {
                    return Some(normalize_ws(self.node_text(name)));
                }
                if let Some(r) = self.name_in_children(c, depth - 1) {
                    return Some(r);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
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
}
