use crate::core::storage::Storage;
use crate::error::Result;
use std::fs::File;

pub fn stage(storage: &Storage, path: String) -> Result<()> {
    if path == "." {
        return crate::core::workspace::auto_stage(storage);
    }

    let matcher = crate::core::ignore::IgnoreMatcher::new();
    let normalized_path = path.replace('\\', "/");
    if matcher.is_ignored(&normalized_path) {
        println!(
            "Path '{}' is ignored by {}",
            path,
            crate::config::IGNORE_FILE_NAME
        );
        return Ok(());
    }

    // Check if the path exists
    let metadata_res = std::fs::metadata(&path);

    match metadata_res {
        Ok(metadata) => {
            if metadata.is_dir() {
                // If it's a directory, recursively stage everything in it
                // Note: we could implement a sub-path scan_and_stage,
                // but for now let's just use the existing auto_stage if it's the root,
                // or a simpler recursive walker here for a specific folder.
                println!("Staging directory: {}", path);
                stage_directory(storage, &path, &matcher)?;
            } else {
                // It's a file, stage normally
                let hash = {
                    let file = File::open(&path)?;
                    let size = metadata.len();
                    crate::core::objects::hash_blob(&file, size)?
                };

                let mtime = crate::core::utils::index_mtime(&metadata);

                let file = File::open(&path)?;
                let old_entry = storage.index().stage_file(
                    &normalized_path,
                    &hash,
                    metadata.len(),
                    mtime,
                    file,
                )?;
                let new_entry = storage.index().get_staged_entry(&normalized_path)?;
                storage.log_action(crate::core::models::UndoAction::UpdateIndex {
                    path: normalized_path,
                    old_entry,
                    new_entry,
                });
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Path not found on disk. Check if it's in the index to stage deletion.
            if storage.index().get_staged_hash(&normalized_path)?.is_some() {
                println!("Staging deletion: {}", normalized_path);
                let old_entry = storage.index().unstage_file(&normalized_path)?;
                if let Some(_e) = old_entry.clone() {
                    storage.log_action(crate::core::models::UndoAction::UpdateIndex {
                        path: normalized_path,
                        old_entry,
                        new_entry: None,
                    });
                }
            } else {
                return Err(crate::error::GikError::NotFound(format!(
                    "pathspec '{}' did not match any files",
                    path
                )));
            }
        }
        Err(e) => return Err(e.into()),
    }

    storage.commit_batch(
        crate::core::models::CommandType::Stage,
        &format!("gik stage {}", path),
    )?;
    Ok(())
}

fn stage_directory(
    storage: &Storage,
    dir_path: &str,
    matcher: &crate::core::ignore::IgnoreMatcher,
) -> Result<()> {
    let mut stack = vec![dir_path.to_string()];
    let root = std::env::current_dir()?;
    let mut updates = Vec::new();

    while let Some(current_dir) = stack.pop() {
        for entry in std::fs::read_dir(&current_dir)? {
            let entry = entry?;
            let path = entry.path();
            // `read_dir` yields paths relative to the cwd for a relative dir_path.
            let relative_path = if path.is_absolute() {
                path.strip_prefix(&root).map_err(|e| {
                    crate::error::GikError::Validation(format!("Path error: {}", e))
                })?
            } else {
                path.strip_prefix(".").unwrap_or(&path)
            };
            let path_str = relative_path.to_str().unwrap_or("");
            if path_str.is_empty() {
                continue;
            }
            let normalized = path_str.replace('\\', "/");

            if matcher.is_ignored(&normalized) {
                continue;
            }

            if entry.file_type()?.is_dir() {
                stack.push(path.to_string_lossy().into_owned());
            } else {
                let index_entry = crate::core::workspace::prepare_index_entry(storage, &path)?;
                updates.push((normalized, Some(index_entry)));
            }
        }
    }

    // Also handle deletions within this directory
    let dir_prefix = if dir_path.ends_with('/') || dir_path.ends_with('\\') {
        dir_path.replace('\\', "/")
    } else {
        format!("{}/", dir_path.replace('\\', "/"))
    };
    for (path, _) in storage.index().get_all_staged_files()? {
        if path.starts_with(&dir_prefix) && !std::path::Path::new(&path).exists() {
            updates.push((path, None));
        }
    }

    // One index transaction for the whole directory; changes are logged for undo.
    storage.index().apply_updates(updates)
}

#[cfg(test)]
mod tests;
