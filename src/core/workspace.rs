use crate::core::hash::Hash;
use crate::core::ignore::IgnoreMatcher;
use crate::core::models::{FileState, RepoStatus};
use crate::core::objects::get_commit_tree_files;
use crate::core::storage::Storage;
use crate::error::Result;
use std::collections::{HashMap, HashSet};

/// Recursively scans the workspace and stages all non-ignored files.
/// Also removes files from the index that are now ignored or deleted.
pub fn auto_stage(storage: &Storage) -> Result<()> {
    let matcher = IgnoreMatcher::new();

    // 1. Recursive auto-staging (file system traversal)
    scan_and_stage(storage, &matcher)?;

    // 2. Auto-remove files from index if they are now ignored
    remove_ignored_from_index(storage, &matcher)?;

    // 3. Remove files from index that have been deleted from disk
    let disk_files = get_disk_state(storage)?;
    let deleted = storage
        .index()
        .get_all_staged_files()?
        .into_iter()
        .filter(|(path, _)| !disk_files.contains_key(path))
        .map(|(path, _)| (path, None));
    storage.index().apply_updates(deleted)?;

    // 4. Commit transaction batch
    storage.commit_batch(crate::core::models::CommandType::Stage, "gik stage .")?;

    Ok(())
}

/// Hashes the file at `path`, stores its blob if missing and returns the index
/// entry to stage for it. Does not touch the index itself.
pub fn prepare_index_entry(
    storage: &Storage,
    path: &std::path::Path,
) -> Result<crate::core::models::IndexEntry> {
    let meta = std::fs::metadata(path)?;
    let size = meta.len();
    let hash = crate::core::objects::hash_blob(&std::fs::File::open(path)?, size)?;
    if !storage.objects().contains_object(&hash)? {
        crate::core::objects::compress_blob(std::fs::File::open(path)?, size, &hash, storage)?;
    }
    Ok(crate::core::models::IndexEntry {
        hash,
        size,
        mtime: crate::core::utils::index_mtime(&meta),
    })
}

/// Only removes files from the index that are now ignored according to ignore rules.
pub fn clean_ignored_from_index(storage: &Storage) -> Result<()> {
    let matcher = IgnoreMatcher::new();
    remove_ignored_from_index(storage, &matcher)
}

/// Computes the repository status by comparing Disk, Index, and HEAD.
pub fn get_status(storage: &Storage) -> Result<RepoStatus> {
    let head_hash = storage.commits().get_current_head()?;
    let head_files = if let Some(h) = head_hash {
        let meta = storage.commits().get_commit_meta(&h)?.ok_or_else(|| {
            crate::error::GikError::NotFound("Head commit meta not found".to_string())
        })?;
        get_commit_tree_files(storage, &meta.tree_hash)?
    } else {
        HashMap::new()
    };

    let index_files: HashMap<String, Hash> = storage
        .index()
        .get_all_staged_files()?
        .into_iter()
        .collect();

    let disk_files = get_disk_state(storage)?;

    let mut status = RepoStatus::default();

    // 1. Staged Changes (Index vs HEAD)
    let mut all_staged_keys: HashSet<_> = index_files.keys().cloned().collect();
    all_staged_keys.extend(head_files.keys().cloned());

    for path in all_staged_keys {
        match (head_files.get(&path), index_files.get(&path)) {
            (None, Some(_)) => {
                status.staged.insert(path, FileState::New);
            }
            (Some(h), Some(i)) if h != i => {
                status.staged.insert(path, FileState::Modified);
            }
            (Some(_), None) => {
                status.staged.insert(path, FileState::Deleted);
            }
            _ => {}
        }
    }

    // 2. Unstaged Changes (Disk vs Index)
    for (path, index_hash) in &index_files {
        match disk_files.get(path) {
            Some(disk_hash) => {
                if disk_hash != index_hash {
                    status.unstaged.insert(path.clone(), FileState::Modified);
                }
            }
            None => {
                status.unstaged.insert(path.clone(), FileState::Deleted);
            }
        }
    }

    // 3. Untracked Files (Disk not in Index and not in HEAD)
    for path in disk_files.keys() {
        if !index_files.contains_key(path) && !head_files.contains_key(path) {
            status.untracked.push(path.clone());
        }
    }
    status.untracked.sort();

    Ok(status)
}

/// Restores the workspace files from a specific commit.
pub fn restore_workspace(storage: &Storage, target_commit: &Hash) -> Result<()> {
    // 1. Get commit meta
    let meta = storage
        .commits()
        .get_commit_meta(target_commit)?
        .ok_or_else(|| {
            crate::error::GikError::NotFound(format!("Commit {} not found", target_commit))
        })?;

    // 2. Get flat file map from target tree
    let tree_files = get_commit_tree_files(storage, &meta.tree_hash)?;

    // 3. Clean current disk: remove files that are not in the target tree
    let disk_files = get_disk_state(storage)?;
    for (path, _) in &disk_files {
        if !tree_files.contains_key(path) && std::path::Path::new(path).exists() {
            std::fs::remove_file(path)?;
        }
    }

    // 4. Restore target files
    let mut new_index_entries = HashMap::new();
    for (path, hash) in tree_files {
        // Skip decompression and writing if the file on disk already has the identical hash
        if let Some(disk_hash) = disk_files.get(&path) {
            if disk_hash == &hash {
                if let Ok(meta) = std::fs::metadata(&path) {
                    let size = meta.len();
                    let mtime = crate::core::utils::index_mtime(&meta);

                    new_index_entries.insert(
                        path,
                        crate::core::models::IndexEntry {
                            hash,
                            size,
                            mtime,
                        },
                    );
                    continue;
                }
            }
        }

        let compressed_data = storage
            .objects()
            .get_object(&hash)?
            .ok_or_else(|| crate::error::GikError::NotFound(format!("Blob {} not found", hash)))?;

        let (_obj_type, _size, content) =
            crate::core::objects::decompress_object(&compressed_data[..])?;

        // Ensure parent directories exist
        if let Some(parent) = std::path::Path::new(&path).parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }

        std::fs::write(&path, content)?;

        let meta = std::fs::metadata(&path)?;
        let size = meta.len();
        let mtime = crate::core::utils::index_mtime(&meta);

        new_index_entries.insert(path, crate::core::models::IndexEntry {
            hash,
            size,
            mtime,
        });
    }

    storage.index().set_index_entries(&new_index_entries)?;

    Ok(())
}

use ignore::WalkBuilder;

/// Writes refreshed stat info (mtime) for content-identical entries back to the
/// index in a single transaction, like git's index refresh. Best effort: the
/// refresh is only a cache, so failures are ignored. Not logged for undo since
/// no content changes.
fn refresh_index_entries(
    storage: &Storage,
    refreshed: Vec<(String, crate::core::models::IndexEntry)>,
) {
    let Ok(current) = storage.index().get_all_staged_entries() else {
        return;
    };
    let mut map: HashMap<String, crate::core::models::IndexEntry> = current.into_iter().collect();
    let mut changed = false;
    for (path, new_entry) in refreshed {
        if let Some(e) = map.get_mut(&path) {
            if e.hash == new_entry.hash && e.size == new_entry.size && e.mtime != new_entry.mtime {
                e.mtime = new_entry.mtime;
                changed = true;
            }
        }
    }
    if changed {
        let _ = storage.index().set_index_entries(&map);
    }
}

fn get_disk_state(storage: &Storage) -> Result<HashMap<String, Hash>> {
    let mut disk_files = HashMap::new();
    let root = std::env::current_dir()?;

    let index_entries: HashMap<String, crate::core::models::IndexEntry> = storage
        .index()
        .get_all_staged_entries()?
        .into_iter()
        .collect();

    let builder = build_walker(&root);

    let (tx, rx) = std::sync::mpsc::channel();
    let (refresh_tx, refresh_rx) =
        std::sync::mpsc::channel::<(String, crate::core::models::IndexEntry)>();
    let index_entries = std::sync::Arc::new(index_entries);
    let root_arc = std::sync::Arc::new(root.clone());

    builder.build_parallel().run(|| {
        let tx = tx.clone();
        let refresh_tx = refresh_tx.clone();
        let index_entries = index_entries.clone();
        let root = root_arc.clone();

        Box::new(move |result| {
            let entry = match result {
                Ok(e) => e,
                Err(_) => return ignore::WalkState::Continue,
            };
            if entry.file_type().map_or(true, |ft| ft.is_dir()) {
                return ignore::WalkState::Continue;
            }

            let path = entry.path();
            let relative_path = path.strip_prefix(root.as_ref()).unwrap_or(path);
            let path_str = relative_path.to_str().unwrap_or("");
            if path_str.is_empty() {
                return ignore::WalkState::Continue;
            }

            let normalized_path = if path_str.contains('\\') {
                std::borrow::Cow::Owned(path_str.replace('\\', "/"))
            } else {
                std::borrow::Cow::Borrowed(path_str)
            };

            if let Ok(metadata) = entry.metadata() {
                let size = metadata.len();
                let mtime = metadata
                    .modified()
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                    .duration_since(std::time::SystemTime::UNIX_EPOCH)
                    .unwrap_or(std::time::Duration::from_secs(0))
                    .as_secs();

                if let Some(cached) = index_entries.get(normalized_path.as_ref()) {
                    if cached.size == size && cached.mtime == mtime {
                        let _ = tx.send((normalized_path.into_owned(), cached.hash.clone()));
                        return ignore::WalkState::Continue;
                    }
                }

                if let Ok(file) = std::fs::File::open(path) {
                    if let Ok(hash) = crate::core::objects::hash_file(&file, size) {
                        // Stat mismatch but identical content (e.g. a smudged racy
                        // entry): remember it so the index can be refreshed.
                        if let Some(cached) = index_entries.get(normalized_path.as_ref()) {
                            if cached.hash == hash && cached.size == size {
                                let new_mtime = crate::core::utils::index_mtime(&metadata);
                                if new_mtime != cached.mtime {
                                    let _ = refresh_tx.send((
                                        normalized_path.to_string(),
                                        crate::core::models::IndexEntry {
                                            hash: hash.clone(),
                                            size,
                                            mtime: new_mtime,
                                        },
                                    ));
                                }
                            }
                        }
                        let _ = tx.send((normalized_path.into_owned(), hash));
                    }
                }
            }

            ignore::WalkState::Continue
        })
    });

    drop(tx);
    drop(refresh_tx);

    for (path, hash) in rx {
        disk_files.insert(path, hash);
    }

    let refreshed: Vec<_> = refresh_rx.into_iter().collect();
    if !refreshed.is_empty() {
        refresh_index_entries(storage, refreshed);
    }

    Ok(disk_files)
}

fn scan_and_stage(storage: &Storage, _matcher: &IgnoreMatcher) -> Result<()> {
    let root = std::env::current_dir()?;
    let index_entries: HashMap<String, crate::core::models::IndexEntry> = storage
        .index()
        .get_all_staged_entries()?
        .into_iter()
        .collect();

    let builder = build_walker(&root);

    let (tx, rx) = std::sync::mpsc::channel();
    let index_entries = std::sync::Arc::new(index_entries);
    let root_arc = std::sync::Arc::new(root.clone());

    builder.build_parallel().run(|| {
        let tx = tx.clone();
        let index_entries = index_entries.clone();
        let root = root_arc.clone();

        Box::new(move |result| {
            let entry = match result {
                Ok(e) => e,
                Err(_) => return ignore::WalkState::Continue,
            };
            if entry.file_type().map_or(true, |ft| ft.is_dir()) {
                return ignore::WalkState::Continue;
            }

            let path = entry.path();
            let relative_path = path.strip_prefix(root.as_ref()).unwrap_or(path);
            let path_str = relative_path.to_str().unwrap_or("");
            if path_str.is_empty() {
                return ignore::WalkState::Continue;
            }

            let normalized_path = if path_str.contains('\\') {
                std::borrow::Cow::Owned(path_str.replace('\\', "/"))
            } else {
                std::borrow::Cow::Borrowed(path_str)
            };
            
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => return ignore::WalkState::Continue,
            };
            let size = meta.len();
            let mtime = meta
                .modified()
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                .duration_since(std::time::SystemTime::UNIX_EPOCH)
                .unwrap_or(std::time::Duration::from_secs(0))
                .as_secs();

            if let Some(cached) = index_entries.get(normalized_path.as_ref()) {
                if cached.size == size && cached.mtime == mtime {
                    return ignore::WalkState::Continue; // Unchanged file
                }
            }

            if let Ok(mut file) = std::fs::File::open(path) {
                if let Ok(hash) = crate::core::objects::hash_file(&file, size) {
                    use std::io::Seek;
                    let _ = file.seek(std::io::SeekFrom::Start(0));

                    let hash_str = hash.to_string();
                    let obj_path = root.join(crate::config::GIK_DIR_NAME).join(crate::config::OBJECTS_DIR_NAME).join(&hash_str[0..2]).join(&hash_str[2..]);
                    
                    if !obj_path.exists() {
                        let parent = obj_path.parent().unwrap();
                        let _ = std::fs::create_dir_all(parent);
                        let time = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap()
                            .as_nanos();
                        let tmp_path = parent.join(format!("{}_{}_{}", crate::config::TMP_OBJECT_PREFIX, hash_str, time));
                        if let Ok(mut tmp_file) = std::fs::File::create(&tmp_path) {
                            let mut encoder = flate2::write::ZlibEncoder::new(&mut tmp_file, flate2::Compression::default());
                            let header = format!("blob {}\0", size);
                            let _ = std::io::Write::write_all(&mut encoder, header.as_bytes());
                            let _ = std::io::copy(&mut file, &mut encoder);
                            let _ = encoder.finish();
                            let _ = tmp_file.sync_all();
                            let _ = std::fs::rename(&tmp_path, &obj_path);
                        }
                    }

                    let _ = tx.send((normalized_path.into_owned(), hash, size, mtime));
                }
            }

            ignore::WalkState::Continue
        })
    });

    drop(tx);

    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let updates: Vec<_> = rx
        .into_iter()
        .map(|(normalized_path, hash, size, mtime)| {
            let entry = crate::core::models::IndexEntry {
                hash,
                size,
                mtime: crate::core::utils::smudge_racy_mtime(mtime, now_secs),
            };
            (normalized_path, Some(entry))
        })
        .collect();
    storage.index().apply_updates(updates)?;

    Ok(())
}

fn remove_ignored_from_index(storage: &Storage, matcher: &IgnoreMatcher) -> Result<()> {
    let mut removed = Vec::new();
    for (path, _) in storage.index().get_all_staged_files()? {
        if matcher.is_ignored(&path) {
            println!("Removing ignored file from index: {}", path);
            removed.push((path, None));
        }
    }
    storage.index().apply_updates(removed)
}

fn build_walker(root: &std::path::Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder.add_custom_ignore_filename(crate::config::IGNORE_FILE_NAME);
    builder.hidden(false); // Do not skip hidden files like .env

    builder.filter_entry(move |entry| {
        let name = entry.file_name().to_string_lossy();
        name != crate::config::GIK_DIR_NAME
            && name != crate::config::GIT_DIR_NAME
            && !name.contains("gik_test")
    });

    builder
}

#[cfg(test)]
mod refresh_tests {
    use super::*;
    use crate::commands::test_utils::TestEnv;

    #[test]
    fn test_get_status_refreshes_smudged_entries_once() {
        let env = TestEnv::new();
        let storage = &env.storage;

        std::fs::write("a.txt", "hello").unwrap();
        crate::commands::stage::stage(storage, "a.txt".to_string()).unwrap();

        // Let the file's mtime fall out of the "racy" current second.
        std::thread::sleep(std::time::Duration::from_millis(1200));

        // Simulate a smudged (racy) entry: correct hash/size, mtime 0.
        let mut entries: HashMap<String, crate::core::models::IndexEntry> = storage
            .index()
            .get_all_staged_entries()
            .unwrap()
            .into_iter()
            .collect();
        entries.get_mut("a.txt").unwrap().mtime = 0;
        storage.index().set_index_entries(&entries).unwrap();
        let undo_before = storage.undo_service().get_all_transactions().unwrap().len();

        let _ = get_status(storage).unwrap();
        let refreshed = storage.index().get_staged_entry("a.txt").unwrap().unwrap();
        assert_ne!(refreshed.mtime, 0, "entry must be refreshed after first status");
        assert_eq!(refreshed.size, 5);

        // Second call keeps it stable and still reports a clean tree.
        let status = get_status(storage).unwrap();
        assert!(status.unstaged.is_empty());
        let again = storage.index().get_staged_entry("a.txt").unwrap().unwrap();
        assert_eq!(again.mtime, refreshed.mtime);

        // Refresh must not be logged for undo.
        assert_eq!(storage.undo_service().get_all_transactions().unwrap().len(), undo_before);
    }

    #[test]
    fn test_apply_updates_is_one_batch_and_logs_only_changes() {
        let env = TestEnv::new();
        let storage = &env.storage;
        std::fs::create_dir_all("d").unwrap();
        for i in 0..20 {
            std::fs::write(format!("d/f{i}.txt"), format!("v{i}")).unwrap();
        }
        crate::commands::stage::stage(storage, "d".to_string()).unwrap();
        assert_eq!(storage.index().get_all_staged_entries().unwrap().len(), 20);

        // Staging the same directory again changes nothing and logs nothing.
        let before = storage.undo_service().get_all_transactions().unwrap().len();
        crate::commands::stage::stage(storage, "d".to_string()).unwrap();
        assert_eq!(storage.undo_service().get_all_transactions().unwrap().len(), before);

        // Removing a path that is not staged is a no-op; a deletion is staged.
        std::fs::remove_file("d/f0.txt").unwrap();
        storage
            .index()
            .apply_updates(vec![("missing.txt".to_string(), None)])
            .unwrap();
        crate::commands::stage::stage(storage, "d".to_string()).unwrap();
        let entries = storage.index().get_all_staged_entries().unwrap();
        assert_eq!(entries.len(), 19);
        assert!(entries.iter().all(|(p, _)| p != "d/f0.txt"));
    }
}
