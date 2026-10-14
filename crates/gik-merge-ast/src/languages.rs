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

    pub fn is_import_line(&self, line: &str) -> bool {
        let trimmed = line.trim();
        match self {
            Language::Rust => trimmed.starts_with("use ") || (trimmed.starts_with("pub use ")),
            Language::Python => {
                trimmed.starts_with("import ")
                    || (trimmed.starts_with("from ") && trimmed.contains(" import "))
            }
            Language::JavaScript | Language::TypeScript => {
                trimmed.starts_with("import ") || trimmed.starts_with("export * from ")
            }
            Language::Go => trimmed.starts_with("import "),
            Language::C | Language::Cpp => trimmed.starts_with("#include "),
            Language::Java => trimmed.starts_with("import "),
            Language::CSharp => trimmed.starts_with("using ") && !trimmed.contains('('),
            Language::Ruby => {
                trimmed.starts_with("require ") || trimmed.starts_with("require_relative ")
            }
            Language::Json => false,
        }
    }

    pub fn is_declaration_start(&self, line: &str) -> Option<(&'static str, String)> {
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('#') {
            return None;
        }

        match self {
            Language::Rust => {
                let decl_keywords = [
                    "fn ", "pub fn ", "pub(crate) fn ", "async fn ", "pub async fn ",
                    "struct ", "pub struct ", "enum ", "pub enum ",
                    "trait ", "pub trait ", "impl ", "type ", "pub type ",
                ];
                for kw in &decl_keywords {
                    if let Some(rest) = trimmed.strip_prefix(kw) {
                        let name = extract_ident(rest);
                        return Some((kw.trim(), name));
                    }
                }
                None
            }
            Language::Python => {
                if let Some(rest) = trimmed.strip_prefix("def ") {
                    Some(("def", extract_ident(rest)))
                } else if let Some(rest) = trimmed.strip_prefix("async def ") {
                    Some(("async def", extract_ident(rest)))
                } else if let Some(rest) = trimmed.strip_prefix("class ") {
                    Some(("class", extract_ident(rest)))
                } else {
                    None
                }
            }
            Language::JavaScript | Language::TypeScript => {
                let decl_keywords = [
                    "function ", "export function ", "export default function ",
                    "async function ", "export async function ",
                    "class ", "export class ", "export default class ",
                    "interface ", "export interface ", "type ", "export type ",
                    "enum ", "export enum ", "const ", "export const ",
                ];
                for kw in &decl_keywords {
                    if let Some(rest) = trimmed.strip_prefix(kw) {
                        let name = extract_ident(rest);
                        if !name.is_empty() {
                            return Some((kw.trim(), name));
                        }
                    }
                }
                None
            }
            Language::Go => {
                if let Some(rest) = trimmed.strip_prefix("func ") {
                    Some(("func", extract_ident(rest)))
                } else if let Some(rest) = trimmed.strip_prefix("type ") {
                    Some(("type", extract_ident(rest)))
                } else {
                    None
                }
            }
            Language::Java | Language::CSharp => {
                let decl_keywords = [
                    "public class ", "class ", "public interface ", "interface ",
                    "public enum ", "enum ", "public struct ", "struct ",
                    "public void ", "private void ", "protected void ",
                    "public async ", "private async ",
                ];
                for kw in &decl_keywords {
                    if let Some(rest) = trimmed.strip_prefix(kw) {
                        let name = extract_ident(rest);
                        if !name.is_empty() {
                            return Some((kw.trim(), name));
                        }
                    }
                }
                None
            }
            Language::C | Language::Cpp => {
                let decl_keywords = [
                    "struct ", "class ", "enum ", "union ", "typedef ", "template<",
                ];
                for kw in &decl_keywords {
                    if let Some(rest) = trimmed.strip_prefix(kw) {
                        let name = extract_ident(rest);
                        if !name.is_empty() {
                            return Some((kw.trim(), name));
                        }
                    }
                }
                None
            }
            Language::Ruby => {
                if let Some(rest) = trimmed.strip_prefix("def ") {
                    Some(("def", extract_ident(rest)))
                } else if let Some(rest) = trimmed.strip_prefix("class ") {
                    Some(("class", extract_ident(rest)))
                } else if let Some(rest) = trimmed.strip_prefix("module ") {
                    Some(("module", extract_ident(rest)))
                } else {
                    None
                }
            }
            Language::Json => None,
        }
    }
}

fn extract_ident(s: &str) -> String {
    let clean = s.trim_start();
    let mut ident = String::new();
    for ch in clean.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            ident.push(ch);
        } else {
            break;
        }
    }
    ident
}
