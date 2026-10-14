use crate::languages::Language;
use crate::parser::{parse_file, AstItem};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub enum MergeOutcome {
    Resolved(String),
    Conflict {
        ours: String,
        theirs: String,
        base: Option<String>,
        reason: String,
    },
}

pub fn merge_3way(
    base: Option<&str>,
    ours: &str,
    theirs: &str,
    lang: Language,
) -> MergeOutcome {
    if lang == Language::Json {
        return merge_json(base, ours, theirs);
    }

    let parsed_base = base.map(|b| parse_file(b, lang));
    let parsed_ours = parse_file(ours, lang);
    let parsed_theirs = parse_file(theirs, lang);

    // 1. Merge Headers
    let merged_header = match (&parsed_base, &parsed_ours.header, &parsed_theirs.header) {
        (_, Some(o), Some(t)) if o == t => Some(o.clone()),
        (Some(b), Some(o), Some(t)) => {
            if b.header.as_ref() == Some(o) {
                Some(t.clone())
            } else if b.header.as_ref() == Some(t) {
                Some(o.clone())
            } else {
                Some(o.clone())
            }
        }
        (_, Some(o), None) => Some(o.clone()),
        (_, None, Some(t)) => Some(t.clone()),
        _ => None,
    };

    // 2. Merge Imports
    let base_imports: HashSet<String> = parsed_base
        .as_ref()
        .map(|b| b.imports.iter().cloned().collect())
        .unwrap_or_default();
    let ours_imports: HashSet<String> = parsed_ours.imports.iter().cloned().collect();
    let theirs_imports: HashSet<String> = parsed_theirs.imports.iter().cloned().collect();

    let mut merged_imports = Vec::new();

    // Include imports from ours
    for imp in &parsed_ours.imports {
        if !merged_imports.contains(imp) {
            merged_imports.push(imp.clone());
        }
    }
    // Include added imports from theirs
    for imp in &parsed_theirs.imports {
        if !base_imports.contains(imp) && !merged_imports.contains(imp) {
            merged_imports.push(imp.clone());
        }
    }
    // Remove imports that were explicitly deleted in ours or theirs (if in base)
    merged_imports.retain(|imp| {
        if base_imports.contains(imp) {
            ours_imports.contains(imp) && theirs_imports.contains(imp)
        } else {
            true
        }
    });

    // 3. Merge Declarations (with disambiguated keys to prevent collision of multiple `impl` blocks or overloads)
    let base_decls = extract_declarations_map(parsed_base.as_ref());
    let ours_decls = extract_declarations_map(Some(&parsed_ours));
    let theirs_decls = extract_declarations_map(Some(&parsed_theirs));

    let mut all_decl_keys: Vec<String> = Vec::new();
    for item in &parsed_ours.items {
        if let Some(k) = item.key() {
            if !all_decl_keys.contains(&k) {
                all_decl_keys.push(k);
            }
        }
    }
    for item in &parsed_theirs.items {
        if let Some(k) = item.key() {
            if !all_decl_keys.contains(&k) {
                all_decl_keys.push(k);
            }
        }
    }

    let mut merged_declarations = Vec::new();
    let mut conflicts = Vec::new();

    for key in &all_decl_keys {
        let in_base = base_decls.get(key);
        let in_ours = ours_decls.get(key);
        let in_theirs = theirs_decls.get(key);

        match (in_base, in_ours, in_theirs) {
            (Some(b), Some(o), Some(t)) => {
                if o == t {
                    merged_declarations.push(o.clone());
                } else if o == b {
                    merged_declarations.push(t.clone());
                } else if t == b {
                    merged_declarations.push(o.clone());
                } else {
                    if let Some(resolved_body) = try_simple_body_merge(b, o, t) {
                        merged_declarations.push(resolved_body);
                    } else {
                        conflicts.push(format!("Conflicting changes in declaration '{}'", key));
                    }
                }
            }
            (None, Some(o), Some(t)) => {
                if o == t {
                    merged_declarations.push(o.clone());
                } else {
                    conflicts.push(format!("Both branches added declaration '{}' with different bodies", key));
                }
            }
            (None, Some(o), None) => {
                merged_declarations.push(o.clone());
            }
            (None, None, Some(t)) => {
                merged_declarations.push(t.clone());
            }
            (Some(b), Some(o), None) => {
                if o != b {
                    conflicts.push(format!("Declaration '{}' was deleted in one branch and modified in another", key));
                }
            }
            (Some(b), None, Some(t)) => {
                if t != b {
                    conflicts.push(format!("Declaration '{}' was deleted in one branch and modified in another", key));
                }
            }
            _ => {}
        }
    }

    if !conflicts.is_empty() {
        return MergeOutcome::Conflict {
            ours: ours.to_string(),
            theirs: theirs.to_string(),
            base: base.map(|s| s.to_string()),
            reason: conflicts.join("; "),
        };
    }

    // 4. Assemble final file
    let mut output = String::new();

    if let Some(h) = merged_header {
        output.push_str(&h);
        if !output.ends_with('\n') {
            output.push('\n');
        }
        output.push('\n');
    }

    if !merged_imports.is_empty() {
        for imp in merged_imports {
            output.push_str(&imp);
            output.push('\n');
        }
        output.push('\n');
    }

    for decl in merged_declarations {
        output.push_str(&decl);
        output.push_str("\n\n");
    }

    // Preserve non-declaration chunks from both branches if not duplicate
    let mut seen_chunks = HashSet::new();
    for item in &parsed_ours.items {
        if let AstItem::Chunk(c) = item {
            let tr = c.trim();
            if !tr.is_empty() && seen_chunks.insert(tr.to_string()) {
                output.push_str(c);
                output.push('\n');
            }
        }
    }
    for item in &parsed_theirs.items {
        if let AstItem::Chunk(c) = item {
            let tr = c.trim();
            if !tr.is_empty() && seen_chunks.insert(tr.to_string()) {
                output.push_str(c);
                output.push('\n');
            }
        }
    }

    MergeOutcome::Resolved(output.trim_end().to_string() + "\n")
}

fn extract_declarations_map(file: Option<&crate::parser::ParsedFile>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut counts: HashMap<String, usize> = HashMap::new();

    if let Some(f) = file {
        for item in &f.items {
            if let Some(base_key) = item.key() {
                let idx = counts.entry(base_key.clone()).or_insert(0);
                let disambiguated = if *idx == 0 {
                    base_key
                } else {
                    format!("{}:{}", base_key, idx)
                };
                *idx += 1;

                if let AstItem::Declaration { body, .. } = item {
                    map.insert(disambiguated, body.clone());
                }
            }
        }
    }
    map
}

fn try_simple_body_merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    if ours == base {
        return Some(theirs.to_string());
    }
    if theirs == base {
        return Some(ours.to_string());
    }
    None
}

fn merge_json(base: Option<&str>, ours: &str, theirs: &str) -> MergeOutcome {
    let parsed_ours: Value = match serde_json::from_str(ours) {
        Ok(v) => v,
        Err(e) => {
            return MergeOutcome::Conflict {
                ours: ours.to_string(),
                theirs: theirs.to_string(),
                base: base.map(|s| s.to_string()),
                reason: format!("Failed to parse JSON in ours: {}", e),
            }
        }
    };

    let parsed_theirs: Value = match serde_json::from_str(theirs) {
        Ok(v) => v,
        Err(e) => {
            return MergeOutcome::Conflict {
                ours: ours.to_string(),
                theirs: theirs.to_string(),
                base: base.map(|s| s.to_string()),
                reason: format!("Failed to parse JSON in theirs: {}", e),
            }
        }
    };

    let parsed_base: Option<Value> = match base {
        Some(b) => serde_json::from_str(b).ok(),
        None => None,
    };

    match merge_json_values(parsed_base.as_ref(), &parsed_ours, &parsed_theirs) {
        Ok(merged_val) => {
            let formatted = serde_json::to_string_pretty(&merged_val).unwrap_or_default() + "\n";
            MergeOutcome::Resolved(formatted)
        }
        Err(conflict_msg) => MergeOutcome::Conflict {
            ours: ours.to_string(),
            theirs: theirs.to_string(),
            base: base.map(|s| s.to_string()),
            reason: conflict_msg,
        },
    }
}

fn merge_json_values(base: Option<&Value>, ours: &Value, theirs: &Value) -> Result<Value, String> {
    if ours == theirs {
        return Ok(ours.clone());
    }
    if let Some(b) = base {
        if ours == b {
            return Ok(theirs.clone());
        }
        if theirs == b {
            return Ok(ours.clone());
        }
    }

    match (ours, theirs) {
        (Value::Object(ours_map), Value::Object(theirs_map)) => {
            let base_map = match base {
                Some(Value::Object(bm)) => Some(bm),
                _ => None,
            };

            let mut merged_map = serde_json::Map::new();
            let mut all_keys: HashSet<String> = ours_map.keys().cloned().collect();
            all_keys.extend(theirs_map.keys().cloned());
            if let Some(bm) = base_map {
                all_keys.extend(bm.keys().cloned());
            }

            for key in all_keys {
                let in_base = base_map.and_then(|bm| bm.get(&key));
                let in_ours = ours_map.get(&key);
                let in_theirs = theirs_map.get(&key);

                match (in_base, in_ours, in_theirs) {
                    (Some(b), Some(o), Some(t)) => {
                        let merged_child = merge_json_values(Some(b), o, t)?;
                        merged_map.insert(key, merged_child);
                    }
                    (None, Some(o), Some(t)) => {
                        let merged_child = merge_json_values(None, o, t)?;
                        merged_map.insert(key, merged_child);
                    }
                    (None, Some(o), None) => {
                        merged_map.insert(key, o.clone());
                    }
                    (None, None, Some(t)) => {
                        merged_map.insert(key, t.clone());
                    }
                    (Some(b), Some(o), None) => {
                        if o != b {
                            return Err(format!("JSON key '{}' was modified in one branch and removed in another", key));
                        }
                    }
                    (Some(b), None, Some(t)) => {
                        if t != b {
                            return Err(format!("JSON key '{}' was modified in one branch and removed in another", key));
                        }
                    }
                    _ => {}
                }
            }

            Ok(Value::Object(merged_map))
        }
        _ => Err("Values changed incompatibly in both branches".to_string()),
    }
}
