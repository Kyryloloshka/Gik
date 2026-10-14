use crate::languages::Language;

#[derive(Debug, Clone, PartialEq)]
pub enum AstItem {
    Header(String),
    Import(String),
    Declaration {
        kind: &'static str,
        name: String,
        body: String,
    },
    Chunk(String),
}

impl AstItem {
    pub fn key(&self) -> Option<String> {
        match self {
            AstItem::Declaration { kind, name, .. } => Some(format!("{}:{}", kind, name)),
            AstItem::Import(imp) => Some(format!("import:{}", imp)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParsedFile {
    pub header: Option<String>,
    pub imports: Vec<String>,
    pub items: Vec<AstItem>,
}

fn is_annotation_or_doc(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("#[")
        || t.starts_with("#![")
        || t.starts_with("///")
        || t.starts_with("//!")
        || t.starts_with("/**")
        || t.starts_with('*')
        || t.starts_with('@')
}

pub fn parse_file(source: &str, lang: Language) -> ParsedFile {
    let lines: Vec<&str> = source.lines().collect();
    let mut header_lines = Vec::new();
    let mut imports = Vec::new();
    let mut items = Vec::new();

    let mut idx = 0;

    // 1. Extract header (shebang, top-level module docstrings, file comments)
    while idx < lines.len() {
        let line = lines[idx];
        let trimmed = line.trim();
        if trimmed.starts_with("#!")
            || (trimmed.starts_with("//!") && idx < 5)
            || (trimmed.starts_with("/*") && idx < 5)
            || (lang == Language::Python && trimmed.starts_with('#') && idx < 5)
            || (lang == Language::Ruby && trimmed.starts_with('#') && idx < 5)
            || (trimmed.starts_with("\"\"\"") && idx == 0)
        {
            header_lines.push(line);
            idx += 1;
        } else if trimmed.is_empty() && !header_lines.is_empty() && imports.is_empty() && items.is_empty() {
            header_lines.push(line);
            idx += 1;
        } else {
            break;
        }
    }

    // 2. Parse remaining lines into imports and declarations with leading annotations/docs attached
    let mut pending_annotations: Vec<&str> = Vec::new();

    while idx < lines.len() {
        let line = lines[idx];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            if !pending_annotations.is_empty() {
                pending_annotations.push(line);
            }
            idx += 1;
            continue;
        }

        // Check if annotation/doc comment directly preceding a declaration
        if is_annotation_or_doc(line) && !lang.is_import_line(line) {
            pending_annotations.push(line);
            idx += 1;
            continue;
        }

        // Check if import statement
        if lang.is_import_line(line) {
            // Flush any annotations before import as chunk
            if !pending_annotations.is_empty() {
                let chunk_str = pending_annotations.join("\n");
                pending_annotations.clear();
                items.push(AstItem::Chunk(chunk_str));
            }

            let mut import_stmt = line.to_string();
            // Handle multi-line imports (e.g. `use foo::{...}` or `import (...)`)
            if (trimmed.contains('{') && !trimmed.contains('}'))
                || (trimmed.contains('(') && !trimmed.contains(')'))
            {
                idx += 1;
                while idx < lines.len() {
                    let next_line = lines[idx];
                    import_stmt.push('\n');
                    import_stmt.push_str(next_line);
                    idx += 1;
                    if next_line.contains('}') || next_line.contains(')') || next_line.ends_with(';') {
                        break;
                    }
                }
            } else {
                idx += 1;
            }

            let clean_stmt = import_stmt.trim().to_string();
            if !imports.contains(&clean_stmt) {
                imports.push(clean_stmt.clone());
            }
            items.push(AstItem::Import(clean_stmt));
            continue;
        }

        // Check if declaration start
        if let Some((kind, name)) = lang.is_declaration_start(line) {
            let start_idx = idx;
            let mut body_lines = Vec::new();

            // Prepend attached annotations / doc comments directly to this declaration
            if !pending_annotations.is_empty() {
                body_lines.extend(pending_annotations.drain(..));
            }

            body_lines.push(lines[idx]);
            idx += 1;

            if lang == Language::Python {
                // Indentation-based block parsing
                let base_indent = get_indentation(line);
                while idx < lines.len() {
                    let cur_line = lines[idx];
                    let cur_trimmed = cur_line.trim();

                    if cur_trimmed.is_empty() {
                        body_lines.push(cur_line);
                        idx += 1;
                        continue;
                    }

                    let cur_indent = get_indentation(cur_line);
                    if cur_indent <= base_indent {
                        break;
                    }

                    body_lines.push(cur_line);
                    idx += 1;
                }
            } else if lang == Language::Ruby {
                // 'end' keyword block parsing
                let mut block_depth = 1;
                while idx < lines.len() && block_depth > 0 {
                    let cur_line = lines[idx];
                    let cur_trimmed = cur_line.trim();
                    if cur_trimmed.starts_with("def ")
                        || cur_trimmed.starts_with("class ")
                        || cur_trimmed.starts_with("module ")
                        || cur_trimmed.starts_with("do ")
                        || cur_trimmed.ends_with(" do")
                    {
                        block_depth += 1;
                    } else if cur_trimmed == "end" || cur_trimmed.starts_with("end ") {
                        block_depth -= 1;
                    }
                    body_lines.push(cur_line);
                    idx += 1;
                }
            } else {
                // Brace-based block parsing
                let mut brace_depth = count_chars(line, '{') as isize - count_chars(line, '}') as isize;
                let has_opened = brace_depth > 0;

                while idx < lines.len() {
                    let cur_line = lines[idx];
                    brace_depth += count_chars(cur_line, '{') as isize;
                    brace_depth -= count_chars(cur_line, '}') as isize;
                    body_lines.push(cur_line);
                    idx += 1;

                    if has_opened && brace_depth <= 0 {
                        break;
                    }
                    if !has_opened && cur_line.trim().ends_with(';') {
                        break;
                    }
                }
            }

            let full_body = body_lines.join("\n");
            items.push(AstItem::Declaration {
                kind,
                name: if name.is_empty() {
                    format!("decl_{}", start_idx)
                } else {
                    name
                },
                body: full_body,
            });
            continue;
        }

        // Flush any pending annotations as chunk since no declaration followed
        let mut chunk_lines = Vec::new();
        if !pending_annotations.is_empty() {
            chunk_lines.extend(pending_annotations.drain(..));
        }

        // Uncategorized code chunk
        while idx < lines.len() {
            let cur_line = lines[idx];
            if lang.is_import_line(cur_line)
                || lang.is_declaration_start(cur_line).is_some()
                || is_annotation_or_doc(cur_line)
            {
                break;
            }
            chunk_lines.push(cur_line);
            idx += 1;
        }

        let chunk_body = chunk_lines.join("\n");
        if !chunk_body.trim().is_empty() {
            items.push(AstItem::Chunk(chunk_body));
        }
    }

    ParsedFile {
        header: if header_lines.is_empty() {
            None
        } else {
            Some(header_lines.join("\n"))
        },
        imports,
        items,
    }
}

fn get_indentation(s: &str) -> usize {
    let mut count = 0;
    for ch in s.chars() {
        if ch == ' ' {
            count += 1;
        } else if ch == '\t' {
            count += 4;
        } else {
            break;
        }
    }
    count
}

fn count_chars(s: &str, target: char) -> usize {
    let mut count = 0;
    let mut in_str = false;
    let mut str_delim = '"';
    let mut escape = false;

    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];

        // Disregard line comments completely
        if !in_str && ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            break;
        }

        if escape {
            escape = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escape = true;
            i += 1;
            continue;
        }
        if in_str {
            if ch == str_delim {
                in_str = false;
            }
        } else if ch == '"' || ch == '\'' || ch == '`' {
            in_str = true;
            str_delim = ch;
        } else if ch == target {
            count += 1;
        }
        i += 1;
    }
    count
}
