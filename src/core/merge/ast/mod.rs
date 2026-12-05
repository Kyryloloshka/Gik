use crate::core::merge::strategy::MergeResult;
use crate::core::mods::{
    find_language_by_path, find_mod_binary, is_language_enabled_for_path, MERGE_AST_MOD_NAME,
};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const HELPER_TIMEOUT: Duration = Duration::from_secs(30);

/// Feeds `input` to the child and collects its stdout, killing the child and
/// returning `None` if it does not finish in time or exits unsuccessfully.
fn run_with_timeout(child: &mut Child, input: Vec<u8>, timeout: Duration) -> Option<Vec<u8>> {
    let mut stdin = child.stdin.take()?;
    let mut stdout = child.stdout.take()?;
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    // Pipes close once the child is gone, so both threads finish.
    let _ = writer.join();
    let out = reader.join().ok()?;
    status.filter(|s| s.success()).map(|_| out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AstMergeRequest {
    pub path: String,
    pub language: String,
    pub base: Option<String>,
    pub ours: String,
    pub theirs: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AstMergeResponse {
    /// "resolved", "conflict", or "unsupported"
    pub status: String,
    pub merged: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
    pub base: Option<String>,
    pub message: Option<String>,
}

/// Result of a completed AST merge attempt.
pub struct AstMergeOutcome {
    pub result: MergeResult,
    /// On conflict: the whole file where only conflicting members carry markers.
    pub conflict_markers: Option<Vec<u8>>,
    /// On conflict: description of the conflicting members.
    pub message: Option<String>,
}

/// Attempts to merge a file using the AST helper mod (`gik-merge-ast`).
/// Returns `Some(AstMergeOutcome)` if AST processing completed (either resolved or verified conflict),
/// or `None` if the mod is missing, language disabled, syntax unparseable, or error occurred
/// (which triggers graceful fallback to standard line-based `TextMergeStrategy`).
pub fn try_ast_merge(
    path: &str,
    base: Option<&[u8]>,
    ours: &[u8],
    theirs: &[u8],
) -> Option<AstMergeOutcome> {
    // 1. Check if the language is supported and enabled
    let lang_def = find_language_by_path(path)?;
    if !is_language_enabled_for_path(path) {
        return None;
    }

    // 2. Check if the merge-ast helper binary is installed
    let bin_path = find_mod_binary(MERGE_AST_MOD_NAME)?;

    // 3. Convert contents to UTF-8 (AST merge only operates on valid text)
    let ours_str = std::str::from_utf8(ours).ok()?.to_string();
    let theirs_str = std::str::from_utf8(theirs).ok()?.to_string();
    let base_str = match base {
        Some(b) => Some(std::str::from_utf8(b).ok()?.to_string()),
        None => None,
    };

    let req = AstMergeRequest {
        path: path.to_string(),
        language: lang_def.id.to_string(),
        base: base_str,
        ours: ours_str,
        theirs: theirs_str,
    };

    let req_json = serde_json::to_vec(&req).ok()?;

    // 4. Spawn helper process with piped stdin / stdout
    let mut child = Command::new(bin_path)
        .arg("merge")
        .arg("--lang")
        .arg(lang_def.id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let stdout_bytes = run_with_timeout(&mut child, req_json, HELPER_TIMEOUT)?;

    let resp: AstMergeResponse = serde_json::from_slice(&stdout_bytes).ok()?;
    match resp.status.as_str() {
        "resolved" => {
            let merged_content = resp.merged?.into_bytes();
            Some(AstMergeOutcome {
                result: MergeResult::Resolved(merged_content),
                conflict_markers: None,
                message: None,
            })
        }
        "conflict" => {
            let conflict_ours = resp
                .ours
                .map(|s| s.into_bytes())
                .unwrap_or_else(|| ours.to_vec());
            let conflict_theirs = resp
                .theirs
                .map(|s| s.into_bytes())
                .unwrap_or_else(|| theirs.to_vec());
            let conflict_base = resp
                .base
                .map(|s| s.into_bytes())
                .or_else(|| base.map(|b| b.to_vec()));
            Some(AstMergeOutcome {
                result: MergeResult::Conflict {
                    base: conflict_base,
                    ours: conflict_ours,
                    theirs: conflict_theirs,
                },
                conflict_markers: resp.merged.map(|s| s.into_bytes()),
                message: resp.message,
            })
        }
        _ => None, // "unsupported" or syntax parse error -> signals fallback to text merge
    }
}
