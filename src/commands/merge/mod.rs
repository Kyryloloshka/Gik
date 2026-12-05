use crate::core::graph::find_lowest_common_ancestor;
use crate::core::hash::Hash;
use crate::core::merge::analyzer::{analyze_trees, MergeAction};
use crate::core::merge::strategy::{MergeResult, MergeStrategy};
use crate::core::merge::text::TextMergeStrategy;
use crate::core::storage::Storage;
use crate::core::workspace::get_status;
use crate::error::Result;
use colored::Colorize;
use dialoguer::{theme::ColorfulTheme, Select};
use similar::TextDiff;
use std::fs;
use std::path::Path;

pub fn merge(storage: &Storage, target: &str) -> Result<()> {
    let current_head = storage
        .commits()
        .get_current_head()?
        .ok_or_else(|| crate::error::GikError::NotFound("No HEAD found".to_string()))?;

    let status = get_status(storage)?;
    if !status.staged.is_empty() || !status.unstaged.is_empty() || !status.untracked.is_empty() {
        return Err(crate::error::GikError::DirtyWorkspace(
            "Working directory is not clean. Please commit or restore changes before merging."
                .to_string(),
        ));
    }

    let (full_hash, _) = crate::core::utils::resolve_hash(storage, target)?;

    if full_hash == current_head {
        println!("Already up to date.");
        return Ok(());
    }

    let lca = find_lowest_common_ancestor(storage, &current_head, &full_hash)?;
    if lca == Some(full_hash) {
        println!("Already up to date (Fast-forward is not needed as target is an ancestor).");
        return Ok(());
    }

    if lca == Some(current_head) {
        println!("Fast-forwarding to {}", full_hash);

        // Update current branch reference if we are on a branch
        let current_bookmark = storage.session().get_current_bookmark()?;
        if let Some(ref bm) = current_bookmark {
            storage.refs().set_ref(bm, &full_hash)?;
        }

        // Restore workspace and index
        crate::core::workspace::restore_workspace(storage, &full_hash)?;
        storage.commits().set_head(&full_hash)?;

        return Ok(());
    }

    println!("Merging {} into {}", target, current_head);

    let head_meta = storage.commits().get_commit_meta(&current_head)?.unwrap();
    let target_meta = storage.commits().get_commit_meta(&full_hash)?.unwrap();
    let lca_meta = if let Some(lca_hash) = lca {
        storage.commits().get_commit_meta(&lca_hash)?
    } else {
        None
    };

    let base_tree = lca_meta.map(|m| m.tree_hash);

    let actions = analyze_trees(
        storage,
        base_tree.as_ref(),
        &head_meta.tree_hash,
        &target_meta.tree_hash,
    )?;

    let text_strategy = TextMergeStrategy;
    let mut conflicts_exist = false;
    let mut resolve_all_manually = false;

    // Set MERGE_HEAD early so if they abort/Ctrl+C, the state is remembered.
    storage.session().set_merge_head(&full_hash)?;

    let mut stager = BatchStager::new();
    let loop_result: Result<()> = (|| {
    for (path, action) in actions {
        match action {
            MergeAction::KeepOurs => {}
            MergeAction::TakeTheirs(hash) => {
                println!("Updating {}", path);
                write_blob_to_disk(storage, &hash, &path)?;
                stager.stage(storage, &path)?;
            }
            MergeAction::DeleteOurs => {
                println!("Removing {}", path);
                if Path::new(&path).exists() {
                    fs::remove_file(&path)?;
                }
                stager.unstage(path);
            }
            MergeAction::Merge { base, ours, theirs } => {
                let base_content = if let Some(h) = base {
                    get_blob_content(storage, &h)?
                } else {
                    None
                };
                let ours_content = if let Some(h) = ours {
                    get_blob_content(storage, &h)?.unwrap_or_default()
                } else {
                    Vec::new()
                };
                let theirs_content = if let Some(h) = theirs {
                    get_blob_content(storage, &h)?.unwrap_or_default()
                } else {
                    Vec::new()
                };

                let ast_result = crate::core::merge::ast::try_ast_merge(
                    &path,
                    base_content.as_deref(),
                    &ours_content,
                    &theirs_content,
                );

                let mut ast_markers: Option<Vec<u8>> = None;
                let (result, was_ast_merged) = match ast_result {
                    Some(o) => {
                        if let MergeResult::Conflict { .. } = &o.result {
                            if let Some(m) = &o.message {
                                println!("AST merge: {}", m);
                            }
                            ast_markers = o.conflict_markers;
                            (o.result, false)
                        } else {
                            (o.result, true)
                        }
                    }
                    None => {
                        let text_res = text_strategy.merge(
                            base_content.as_deref(),
                            &ours_content,
                            &theirs_content,
                        );
                        if let MergeResult::Conflict { .. } = &text_res {
                            if crate::core::mods::should_suggest_ast_mod(&path) {
                                println!(
                                    "{}",
                                    format!(
                                        "Hint: Conflict in {}. Install AST merge with 'gik mod install merge-ast' for smart syntax-level resolution.",
                                        path
                                    )
                                    .cyan()
                                );
                            }
                        }
                        (text_res, false)
                    }
                };

                match result {
                    MergeResult::Resolved(content) => {
                        if was_ast_merged {
                            println!("Auto-merged {} (AST syntax merge)", path);
                        } else {
                            println!("Auto-merged {}", path);
                        }
                        write_content_to_disk(&content, &path)?;
                        stager.stage(storage, &path)?;
                    }
                    MergeResult::Conflict { ours, theirs, .. } => {
                        conflicts_exist = true;
                        println!("\nConflict in {}", path);

                        // Print diff
                        let ours_str = String::from_utf8_lossy(&ours);
                        let theirs_str = String::from_utf8_lossy(&theirs);
                        let diff = TextDiff::from_lines(&ours_str, &theirs_str);
                        for change in diff.iter_all_changes() {
                            let text = change.to_string();
                            match change.tag() {
                                similar::ChangeTag::Delete => print!("-{}", text.red()),
                                similar::ChangeTag::Insert => print!("+{}", text.green()),
                                similar::ChangeTag::Equal => print!(" {}", text),
                            }
                        }
                        println!("");

                        if resolve_all_manually {
                            let combined = conflict_file_content(
                                ast_markers.as_deref(),
                                &ours,
                                &theirs,
                                target,
                            );

                            write_content_to_disk(&combined, &path)?;
                            println!("Conflict markers written to {}.", path);
                            continue;
                        }

                        let selections = &[
                            "Keep Ours",
                            "Take Theirs",
                            "Accept Both (Ours + Theirs)",
                            "Accept Both (Theirs + Ours)",
                            "Resolve manually in editor",
                            "Resolve ALL conflicts manually in editor",
                            "Abort Merge",
                        ];

                        let selection = Select::with_theme(&ColorfulTheme::default())
                            .with_prompt(format!("Resolve conflict in {}", path))
                            .default(0)
                            .items(&selections[..])
                            .interact()
                            .map_err(|e| crate::error::GikError::Merge(e.to_string()))?;

                        match selection {
                            0 => {
                                write_content_to_disk(&ours, &path)?;
                                stager.stage(storage, &path)?;
                            }
                            1 => {
                                write_content_to_disk(&theirs, &path)?;
                                stager.stage(storage, &path)?;
                            }
                            2 => {
                                let mut combined = ours.clone();
                                combined.extend_from_slice(b"\n");
                                combined.extend_from_slice(&theirs);
                                write_content_to_disk(&combined, &path)?;
                                stager.stage(storage, &path)?;
                            }
                            3 => {
                                let mut combined = theirs.clone();
                                combined.extend_from_slice(b"\n");
                                combined.extend_from_slice(&ours);
                                write_content_to_disk(&combined, &path)?;
                                stager.stage(storage, &path)?;
                            }
                            4 => {
                                let combined = conflict_file_content(
                                    ast_markers.as_deref(),
                                    &ours,
                                    &theirs,
                                    target,
                                );

                                write_content_to_disk(&combined, &path)?;

                                println!("Conflict markers written to {}.", path);
                                println!("Please open the file in your editor, resolve the conflict, save it, and press Enter to continue...");
                                let mut input = String::new();
                                std::io::stdin().read_line(&mut input).unwrap();

                                stager.stage(storage, &path)?;
                            }
                            5 => {
                                resolve_all_manually = true;
                                let combined = conflict_file_content(
                                    ast_markers.as_deref(),
                                    &ours,
                                    &theirs,
                                    target,
                                );

                                write_content_to_disk(&combined, &path)?;
                                println!("Conflict markers written to {}.", path);
                            }
                            _ => {
                                storage.session().clear_merge_head()?;
                                return Err(crate::error::GikError::Aborted(
                                    "Merge aborted by user".to_string(),
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
    })();

    // Always apply what was staged so far (even on abort/error), in one batch.
    let flush_result = stager.flush(storage, target);
    loop_result?;
    flush_result?;

    if resolve_all_manually {
        println!("All remaining conflicts have markers written.");
        println!("Please open your editor, resolve them, use `gik stage <file>`, and then run `gik merge --continue`.");
        return Ok(());
    }

    if conflicts_exist {
        println!("All conflicts resolved!");
    }

    println!("Merge files staged.");

    let status = crate::core::workspace::get_status(storage)?;
    for (path, _) in status.unstaged.iter().chain(status.staged.iter()) {
        if let Ok(content) = std::fs::read_to_string(path) {
            if has_conflict_markers(&content) {
                println!("Warning: File {} still contains conflict markers.", path);
                println!(
                    "Auto-commit aborted. Please resolve conflicts and run `gik merge --continue`."
                );
                return Ok(());
            }
        }
    }

    let current_bookmark = storage
        .session()
        .get_current_bookmark()?
        .unwrap_or_else(|| current_head.to_string());
    crate::commands::commit::commit(
        storage,
        format!("Merge {} into {}", target, current_bookmark),
        false,
        None,
    )?;

    Ok(())
}

/// Collects index updates made during a merge and applies them in a single
/// index transaction and a single undo batch.
struct BatchStager {
    matcher: crate::core::ignore::IgnoreMatcher,
    pending: Vec<(String, Option<crate::core::models::IndexEntry>)>,
}

impl BatchStager {
    fn new() -> Self {
        Self {
            matcher: crate::core::ignore::IgnoreMatcher::new(),
            pending: Vec::new(),
        }
    }

    /// Equivalent of `gik stage <path>` for a single file, deferred to `flush`.
    fn stage(&mut self, storage: &Storage, path: &str) -> Result<()> {
        let normalized = path.replace('\\', "/");
        if self.matcher.is_ignored(&normalized) {
            println!(
                "Path '{}' is ignored by {}",
                path,
                crate::config::IGNORE_FILE_NAME
            );
            return Ok(());
        }
        let metadata = fs::metadata(path)?;
        let size = metadata.len();
        let hash = crate::core::objects::hash_blob(&fs::File::open(path)?, size)?;
        if !storage.objects().contains_object(&hash)? {
            crate::core::objects::compress_blob(fs::File::open(path)?, size, &hash, storage)?;
        }
        let mtime = crate::core::utils::index_mtime(&metadata);
        self.pending.push((
            normalized,
            Some(crate::core::models::IndexEntry { hash, size, mtime }),
        ));
        Ok(())
    }

    fn unstage(&mut self, path: String) {
        self.pending.push((path.replace('\\', "/"), None));
    }

    fn flush(&mut self, storage: &Storage, target: &str) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut map: std::collections::HashMap<String, crate::core::models::IndexEntry> =
            storage.index().get_all_staged_entries()?.into_iter().collect();
        for (path, new_entry) in self.pending.drain(..) {
            let old_entry = match &new_entry {
                Some(e) => map.insert(path.clone(), e.clone()),
                None => map.remove(&path),
            };
            if old_entry.is_some() || new_entry.is_some() {
                storage.log_action(crate::core::models::UndoAction::UpdateIndex {
                    path,
                    old_entry,
                    new_entry,
                });
            }
        }
        storage.index().set_index_entries(&map)?;
        storage.commit_batch(
            crate::core::models::CommandType::Merge,
            &format!("gik merge {}", target),
        )?;
        Ok(())
    }
}

/// True if some line starts with `<<<<<<< `, a later line is exactly `=======`
/// and a still later line starts with `>>>>>>> ` (works for HEAD- and ours-style markers).
fn has_conflict_markers(content: &str) -> bool {
    let mut stage = 0;
    for line in content.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        match stage {
            0 if line.starts_with("<<<<<<< ") => stage = 1,
            1 if line == "=======" => stage = 2,
            2 if line.starts_with(">>>>>>> ") => return true,
            _ => {}
        }
    }
    false
}

pub fn continue_merge(storage: &Storage) -> Result<()> {
    if let Some(merge_head) = storage.session().get_merge_head()? {
        let status = crate::core::workspace::get_status(storage)?;
        for (path, _) in status.unstaged.iter().chain(status.staged.iter()) {
            if let Ok(content) = std::fs::read_to_string(path) {
                if has_conflict_markers(&content) {
                    return Err(crate::error::GikError::Validation(format!(
                        "Cannot continue merge. File {} still contains conflict markers.",
                        path
                    )));
                }
            }
        }
        let current_head = storage
            .commits()
            .get_current_head()?
            .ok_or_else(|| crate::error::GikError::NotFound("No HEAD found".to_string()))?;
        let current_bookmark = storage
            .session()
            .get_current_bookmark()?
            .unwrap_or_else(|| current_head.to_string());
        crate::commands::commit::commit(
            storage,
            format!("Merge {} into {}", merge_head, current_bookmark),
            false,
            None,
        )?;
        Ok(())
    } else {
        Err(crate::error::GikError::Validation(
            "No merge in progress".to_string(),
        ))
    }
}

fn get_blob_content(storage: &Storage, hash: &Hash) -> Result<Option<Vec<u8>>> {
    if let Some(compressed_data) = storage.objects().get_object(hash)? {
        let (_, _, content) = crate::core::objects::decompress_object(&compressed_data[..])?;
        Ok(Some(content))
    } else {
        Ok(None)
    }
}

fn write_blob_to_disk(storage: &Storage, hash: &Hash, path: &str) -> Result<()> {
    if let Some(content) = get_blob_content(storage, hash)? {
        write_content_to_disk(&content, path)?;
    }
    Ok(())
}

fn write_content_to_disk(content: &[u8], path: &str) -> Result<()> {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    fs::write(path, content)?;
    Ok(())
}

#[cfg(test)]
mod tests;

/// Content to write for a manually-resolved conflict: AST-localized markers when
/// available, otherwise whole-file markers.
fn conflict_file_content(
    ast_markers: Option<&[u8]>,
    ours: &[u8],
    theirs: &[u8],
    target: &str,
) -> Vec<u8> {
    if let Some(m) = ast_markers {
        return m.to_vec();
    }
    let mut combined = Vec::new();
    combined.extend_from_slice(b"<<<<<<< HEAD\n");
    combined.extend_from_slice(ours);
    if !ours.ends_with(b"\n") && !ours.is_empty() {
        combined.extend_from_slice(b"\n");
    }
    combined.extend_from_slice(b"=======\n");
    combined.extend_from_slice(theirs);
    if !theirs.ends_with(b"\n") && !theirs.is_empty() {
        combined.extend_from_slice(b"\n");
    }
    combined.extend_from_slice(format!(">>>>>>> {}\n", target).as_bytes());
    combined
}
