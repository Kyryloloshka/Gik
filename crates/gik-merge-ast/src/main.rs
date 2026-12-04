pub mod languages;
pub mod merger;
pub mod parser;
pub mod syntax;

use clap::{Parser, Subcommand};
use languages::Language;
use merger::{merge_3way, MergeOutcome};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

#[derive(Parser)]
#[command(name = "gik-merge-ast")]
#[command(version = "0.1.0", about = "AST-aware syntax tree 3-way merge helper for Gik")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// List supported languages
    #[arg(long)]
    list_langs: bool,
}

#[derive(Subcommand)]
enum Commands {
    /// Perform 3-way merge from JSON input on stdin
    Merge {
        /// Target programming language (e.g. rust, python, typescript, etc.)
        #[arg(long)]
        lang: String,
    },
}

#[derive(Debug, Deserialize)]
struct AstMergeRequest {
    #[allow(dead_code)]
    pub path: String,
    pub language: String,
    pub base: Option<String>,
    pub ours: String,
    pub theirs: String,
}

#[derive(Debug, Serialize)]
struct AstMergeResponse {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ours: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theirs: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

fn main() {
    let cli = Cli::parse();

    if cli.list_langs {
        println!("Supported languages in gik-merge-ast:");
        let all_langs = [
            Language::Rust,
            Language::Python,
            Language::JavaScript,
            Language::TypeScript,
            Language::Go,
            Language::C,
            Language::Cpp,
            Language::Java,
            Language::CSharp,
            Language::Ruby,
            Language::Json,
        ];
        for l in all_langs {
            println!("  - {:<12} ({})", l.id(), l.name());
        }
        return;
    }

    match cli.command {
        Some(Commands::Merge { lang }) => {
            let mut input = String::new();
            if let Err(e) = io::stdin().read_to_string(&mut input) {
                emit_error(&format!("Failed to read stdin: {}", e));
                return;
            }

            let req: AstMergeRequest = match serde_json::from_str(&input) {
                Ok(r) => r,
                Err(e) => {
                    emit_error(&format!("Invalid JSON request: {}", e));
                    return;
                }
            };

            let target_lang = match Language::from_id(&lang).or_else(|| Language::from_id(&req.language)) {
                Some(l) => l,
                None => {
                    emit_unsupported(&format!("Language '{}' is not supported by AST merge", lang));
                    return;
                }
            };

            let outcome = merge_3way(req.base.as_deref(), &req.ours, &req.theirs, target_lang);
            match outcome {
                MergeOutcome::Resolved(merged_content) => {
                    let resp = AstMergeResponse {
                        status: "resolved".to_string(),
                        merged: Some(merged_content),
                        ours: None,
                        theirs: None,
                        base: None,
                        message: None,
                    };
                    emit_json(&resp);
                }
                MergeOutcome::Conflict {
                    ours,
                    theirs,
                    base,
                    reason,
                } => {
                    let resp = AstMergeResponse {
                        status: "conflict".to_string(),
                        merged: None,
                        ours: Some(ours),
                        theirs: Some(theirs),
                        base,
                        message: Some(reason),
                    };
                    emit_json(&resp);
                }
            }
        }
        None => {
            println!("gik-merge-ast 0.1.0 - Gik AST syntax merge helper");
            println!("Usage: gik-merge-ast merge --lang <language>");
            println!("       gik-merge-ast --list-langs");
        }
    }
}

fn emit_json(resp: &AstMergeResponse) {
    let json = serde_json::to_string(resp).unwrap_or_default();
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    let _ = handle.write_all(json.as_bytes());
    let _ = handle.flush();
}

fn emit_error(msg: &str) {
    let resp = AstMergeResponse {
        status: "error".to_string(),
        merged: None,
        ours: None,
        theirs: None,
        base: None,
        message: Some(msg.to_string()),
    };
    emit_json(&resp);
}

fn emit_unsupported(msg: &str) {
    let resp = AstMergeResponse {
        status: "unsupported".to_string(),
        merged: None,
        ours: None,
        theirs: None,
        base: None,
        message: Some(msg.to_string()),
    };
    emit_json(&resp);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_merge_rust_non_conflicting_functions() {
        let base = r#"
fn existing() {
    println!("hello");
}
"#;
        let ours = r#"
fn existing() {
    println!("hello");
}

fn added_in_ours() {
    println!("ours");
}
"#;
        let theirs = r#"
fn existing() {
    println!("hello");
}

fn added_in_theirs() {
    println!("theirs");
}
"#;

        let outcome = merge_3way(Some(base), ours, theirs, Language::Rust);
        match outcome {
            MergeOutcome::Resolved(merged) => {
                assert!(merged.contains("fn existing()"));
                assert!(merged.contains("fn added_in_ours()"));
                assert!(merged.contains("fn added_in_theirs()"));
            }
            MergeOutcome::Conflict { .. } => panic!("Expected clean AST merge"),
        }
    }

    #[test]
    fn test_merge_rust_imports() {
        let base = r#"
use std::collections::HashMap;

fn main() {}
"#;
        let ours = r#"
use std::collections::HashMap;
use std::sync::Arc;

fn main() {}
"#;
        let theirs = r#"
use std::collections::HashMap;
use std::path::PathBuf;

fn main() {}
"#;

        let outcome = merge_3way(Some(base), ours, theirs, Language::Rust);
        match outcome {
            MergeOutcome::Resolved(merged) => {
                assert!(merged.contains("use std::collections::HashMap;"));
                assert!(merged.contains("use std::sync::Arc;"));
                assert!(merged.contains("use std::path::PathBuf;"));
            }
            MergeOutcome::Conflict { .. } => panic!("Expected clean import merge"),
        }
    }

    #[test]
    fn test_merge_json_objects() {
        let base = r#"{"name": "app", "version": "1.0.0"}"#;
        let ours = r#"{"name": "app", "version": "1.0.0", "author": "Alice"}"#;
        let theirs = r#"{"name": "app", "version": "1.0.0", "license": "MIT"}"#;

        let outcome = merge_3way(Some(base), ours, theirs, Language::Json);
        match outcome {
            MergeOutcome::Resolved(merged) => {
                assert!(merged.contains("\"author\": \"Alice\""));
                assert!(merged.contains("\"license\": \"MIT\""));
                assert!(merged.contains("\"version\": \"1.0.0\""));
            }
            MergeOutcome::Conflict { .. } => panic!("Expected clean JSON merge"),
        }
    }
}
