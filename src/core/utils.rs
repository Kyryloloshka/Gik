use crate::error::Result;
use std::path::{Path, PathBuf};

pub fn find_repo_root(current_dir: &Path) -> Result<PathBuf> {
    for ancestor in current_dir.ancestors() {
        if ancestor.join(crate::config::DB_PATH).exists() {
            return Ok(ancestor.to_path_buf());
        }
    }
    Err(crate::error::GikError::NotFound(
        "Not a gik repository (or any of the parent directories): .gik".to_string(),
    ))
}

pub fn resolve_path(cwd: &Path, root_dir: &Path, user_path: &str) -> String {
    let joined = cwd.join(user_path);
    if let Ok(stripped) = joined.strip_prefix(root_dir) {
        let normalized = stripped.to_string_lossy().replace("\\", "/");
        if normalized.is_empty() {
            ".".to_string()
        } else {
            normalized
        }
    } else {
        let normalized = user_path.replace("\\", "/");
        if normalized.is_empty() {
            ".".to_string()
        } else {
            normalized
        }
    }
}

pub fn resolve_hash(
    storage: &crate::core::storage::Storage,
    target: &str,
) -> crate::error::Result<(crate::core::hash::Hash, Option<String>)> {
    if let Some(h) = storage.refs().get_ref(target)? {
        Ok((h, Some(target.to_string())))
    } else if target.len() == 40 {
        let h = crate::core::hash::Hash::from_hex(target).map_err(|e| {
            crate::error::GikError::Validation(format!("Invalid hash format: {}", e))
        })?;
        Ok((h, None))
    } else {
        let all_objects = storage.objects().list_all_objects()?;
        let matches: Vec<crate::core::hash::Hash> = all_objects
            .into_iter()
            .filter(|h| h.to_string().starts_with(target))
            .collect();

        if matches.is_empty() {
            return Err(crate::error::GikError::NotFound(format!(
                "Object not found: {}",
                target
            )));
        }
        if matches.len() > 1 {
            return Err(crate::error::GikError::AmbiguousHash(target.to_string()));
        }
        Ok((matches[0], None))
    }
}

/// Modification time of a file in whole seconds since the Unix epoch.
pub fn file_mtime_secs(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Guards the index stat cache against the "racy clean" problem.
///
/// The index records mtime with one-second precision. A file written in the
/// same second it was indexed can change again within that second without
/// changing its size or mtime, so the cache would wrongly report it as
/// unchanged. Like git, such entries are "smudged" (mtime 0, which never
/// matches a real file) so the next scan always re-hashes them.
pub fn smudge_racy_mtime(mtime: u64, now_secs: u64) -> u64 {
    if mtime >= now_secs {
        0
    } else {
        mtime
    }
}

/// The mtime to store in an index entry for a file with this metadata.
pub fn index_mtime(meta: &std::fs::Metadata) -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    smudge_racy_mtime(file_mtime_secs(meta), now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_resolve_path() {
        let root = Path::new("/repo");
        let cwd1 = Path::new("/repo/src");

        assert_eq!(resolve_path(cwd1, root, "main.rs"), "src/main.rs");
        assert_eq!(resolve_path(cwd1, root, "."), "src");
        assert_eq!(resolve_path(root, root, "."), ".");
        assert_eq!(resolve_path(root, root, "src/main.rs"), "src/main.rs");
    }

    #[test]
    fn test_smudge_racy_mtime() {
        let now = 1_700_000_000;
        // Modified in the current second (or in the future): cannot be trusted.
        assert_eq!(smudge_racy_mtime(now, now), 0);
        assert_eq!(smudge_racy_mtime(now + 5, now), 0);
        // Modified in an earlier second: safe to cache.
        assert_eq!(smudge_racy_mtime(now - 1, now), now - 1);
    }
}
