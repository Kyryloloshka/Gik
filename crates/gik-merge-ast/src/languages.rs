#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Go,
    C,
    Cpp,
    Java,
    CSharp,
    Ruby,
    Json,
}

impl Language {
    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_lowercase().as_str() {
            "rust" | "rs" => Some(Language::Rust),
            "python" | "py" => Some(Language::Python),
            "javascript" | "js" | "jsx" | "mjs" | "cjs" => Some(Language::JavaScript),
            "typescript" | "ts" | "tsx" | "mts" | "cts" => Some(Language::TypeScript),
            "go" | "golang" => Some(Language::Go),
            "c" | "h" => Some(Language::C),
            "cpp" | "c++" | "cc" | "cxx" | "hpp" => Some(Language::Cpp),
            "java" => Some(Language::Java),
            "csharp" | "c#" | "cs" => Some(Language::CSharp),
            "ruby" | "rb" => Some(Language::Ruby),
            "json" => Some(Language::Json),
            _ => None,
        }
    }

    pub fn id(&self) -> &'static str {
        match self {
            Language::Rust => "rust",
            Language::Python => "python",
            Language::JavaScript => "javascript",
            Language::TypeScript => "typescript",
            Language::Go => "go",
            Language::C => "c",
            Language::Cpp => "cpp",
            Language::Java => "java",
            Language::CSharp => "csharp",
            Language::Ruby => "ruby",
            Language::Json => "json",
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Language::Rust => "Rust",
            Language::Python => "Python",
            Language::JavaScript => "JavaScript",
            Language::TypeScript => "TypeScript",
            Language::Go => "Go",
            Language::C => "C",
            Language::Cpp => "C++",
            Language::Java => "Java",
            Language::CSharp => "C#",
            Language::Ruby => "Ruby",
            Language::Json => "JSON",
        }
    }

    pub fn ts_language(&self) -> Option<tree_sitter::Language> {
        Some(match self {
            Language::Rust => tree_sitter_rust::LANGUAGE.into(),
            Language::Python => tree_sitter_python::LANGUAGE.into(),
            Language::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Language::Go => tree_sitter_go::LANGUAGE.into(),
            Language::C => tree_sitter_c::LANGUAGE.into(),
            Language::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Language::Java => tree_sitter_java::LANGUAGE.into(),
            Language::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Language::Ruby => tree_sitter_ruby::LANGUAGE.into(),
            Language::Json => return None,
        })
    }

    /// Node kinds whose body is split into nested members (class/impl/module-like).
    pub fn container_kinds(&self) -> &'static [&'static str] {
        match self {
            Language::Rust => &["impl_item", "trait_item", "mod_item"],
            Language::Python => &["class_definition"],
            Language::JavaScript => &["class_declaration"],
            Language::TypeScript => &[
                "class_declaration",
                "abstract_class_declaration",
                "interface_declaration",
            ],
            Language::Java => &["class_declaration", "interface_declaration"],
            Language::CSharp => &[
                "class_declaration",
                "interface_declaration",
                "struct_declaration",
                "namespace_declaration",
            ],
            Language::Cpp => &["class_specifier", "struct_specifier", "namespace_definition"],
            Language::Ruby => &["class", "module"],
            Language::C | Language::Go | Language::Json => &[],
        }
    }

    /// Node kinds that are import-like: keyed by their normalized text, not a name.
    pub fn import_kinds(&self) -> &'static [&'static str] {
        match self {
            Language::Rust => &["use_declaration"],
            Language::Python => &["import_statement", "import_from_statement", "future_import_statement"],
            Language::JavaScript | Language::TypeScript => &["import_statement"],
            Language::Go => &["import_declaration", "package_clause"],
            Language::C | Language::Cpp => &["preproc_include"],
            Language::Java => &["import_declaration", "package_declaration"],
            Language::CSharp => &["using_directive"],
            Language::Ruby | Language::Json => &[],
        }
    }
}
