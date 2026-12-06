use crate::error::{GikError, Result};
use colored::Colorize;
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const MERGE_AST_MOD_NAME: &str = "merge-ast";

#[cfg(windows)]
pub const MERGE_AST_BIN_NAME: &str = "gik-merge-ast.exe";

#[cfg(not(windows))]
pub const MERGE_AST_BIN_NAME: &str = "gik-merge-ast";

#[derive(Debug, Clone)]
pub struct LanguageDefinition {
    pub id: &'static str,
    pub name: &'static str,
    pub extensions: &'static [&'static str],
}

pub const SUPPORTED_LANGUAGES: &[LanguageDefinition] = &[
    LanguageDefinition {
        id: "rust",
        name: "Rust",
        extensions: &["rs"],
    },
    LanguageDefinition {
        id: "python",
        name: "Python",
        extensions: &["py", "pyw"],
    },
    LanguageDefinition {
        id: "javascript",
        name: "JavaScript",
        extensions: &["js", "jsx", "mjs", "cjs"],
    },
    LanguageDefinition {
        id: "typescript",
        name: "TypeScript",
        extensions: &["ts", "tsx", "mts", "cts"],
    },
    LanguageDefinition {
        id: "go",
        name: "Go",
        extensions: &["go"],
    },
    LanguageDefinition {
        id: "c",
        name: "C",
        extensions: &["c", "h"],
    },
    LanguageDefinition {
        id: "cpp",
        name: "C++",
        extensions: &["cpp", "cc", "cxx", "hpp", "hh", "hxx"],
    },
    LanguageDefinition {
        id: "java",
        name: "Java",
        extensions: &["java"],
    },
    LanguageDefinition {
        id: "csharp",
        name: "C#",
        extensions: &["cs"],
    },
    LanguageDefinition {
        id: "ruby",
        name: "Ruby",
        extensions: &["rb"],
    },
    LanguageDefinition {
        id: "json",
        name: "JSON",
        extensions: &["json"],
    },
];

pub fn get_mods_dir() -> Result<PathBuf> {
    let home = dirs::home_dir()
        .ok_or_else(|| GikError::Config("Home directory not found".to_string()))?;
    Ok(home.join(".gik").join("mods"))
}

pub fn get_mods_bin_dir() -> Result<PathBuf> {
    let mods_dir = get_mods_dir()?;
    Ok(mods_dir.join("bin"))
}

pub fn get_mod_config_dir(mod_name: &str) -> Result<PathBuf> {
    let mods_dir = get_mods_dir()?;
    Ok(mods_dir.join(mod_name))
}

pub fn find_language_by_path(path: &str) -> Option<&'static LanguageDefinition> {
    let p = Path::new(path);
    let ext = p.extension()?.to_str()?.to_lowercase();
    find_language_by_extension(&ext)
}

pub fn find_language_by_extension(ext: &str) -> Option<&'static LanguageDefinition> {
    let clean_ext = ext.trim_start_matches('.').to_lowercase();
    SUPPORTED_LANGUAGES
        .iter()
        .find(|lang| lang.extensions.contains(&clean_ext.as_str()))
}

pub fn find_language_by_id(id: &str) -> Option<&'static LanguageDefinition> {
    let clean_id = id.trim().to_lowercase();
    SUPPORTED_LANGUAGES
        .iter()
        .find(|lang| lang.id == clean_id)
}

pub fn find_mod_binary(mod_name: &str) -> Option<PathBuf> {
    let bin_name = match mod_name {
        MERGE_AST_MOD_NAME => MERGE_AST_BIN_NAME,
        _ => return None,
    };

    // 0. Explicit override (tests, developers)
    if let Some(over) = std::env::var_os("GIK_MERGE_AST_BIN") {
        let path = PathBuf::from(over);
        if path.is_file() {
            return Some(path);
        }
    }

    // 1. Check ~/.gik/mods/bin
    if let Ok(bin_dir) = get_mods_bin_dir() {
        let path = bin_dir.join(bin_name);
        if path.is_file() {
            return Some(path);
        }
    }

    // 2. Check directory next to current running executable
    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(parent) = current_exe.parent() {
            let path = parent.join(bin_name);
            if path.is_file() {
                return Some(path);
            }
        }
    }

    // 3. Check cargo target directories (for development workflow)
    for profile in &["debug", "release"] {
        let dev_path = PathBuf::from("target").join(profile).join(bin_name);
        if dev_path.is_file() {
            return Some(dev_path);
        }
        let workspace_dev_path = PathBuf::from("..").join("target").join(profile).join(bin_name);
        if workspace_dev_path.is_file() {
            return Some(workspace_dev_path);
        }
    }

    // 4. Check system PATH
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Like `find_mod_binary`, but resolved once per process (per value of the
/// `GIK_MERGE_AST_BIN` override) instead of stat-ing candidate paths for every
/// merged file.
pub fn find_mod_binary_cached(mod_name: &str) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::sync::Mutex;
    type Slot = Option<(Option<OsString>, Option<PathBuf>)>;
    static CACHE: Mutex<Slot> = Mutex::new(None);

    if mod_name != MERGE_AST_MOD_NAME {
        return find_mod_binary(mod_name);
    }
    let key = std::env::var_os("GIK_MERGE_AST_BIN");
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((k, v)) = guard.as_ref() {
        if *k == key {
            return v.clone();
        }
    }
    let found = find_mod_binary(mod_name);
    *guard = Some((key, found.clone()));
    found
}

pub fn is_merge_ast_installed() -> bool {
    find_mod_binary(MERGE_AST_MOD_NAME).is_some()
}

pub fn get_merge_ast_version() -> Option<String> {
    let bin = find_mod_binary(MERGE_AST_MOD_NAME)?;
    let output = Command::new(bin).arg("--version").output().ok()?;
    if output.status.success() {
        let ver = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !ver.is_empty() {
            return Some(ver);
        }
    }
    None
}

pub fn should_suggest_ast_mod(path: &str) -> bool {
    if is_merge_ast_installed() {
        return false;
    }
    find_language_by_path(path).is_some()
}

pub fn get_enabled_languages() -> Result<HashSet<String>> {
    let config_dir = get_mod_config_dir(MERGE_AST_MOD_NAME)?;
    let config_file = config_dir.join("languages.json");

    if !config_file.exists() {
        // Default: all supported languages are enabled
        return Ok(SUPPORTED_LANGUAGES.iter().map(|l| l.id.to_string()).collect());
    }

    let content = fs::read_to_string(config_file)?;
    let parsed: std::result::Result<HashSet<String>, _> = serde_json::from_str(&content);
    match parsed {
        Ok(langs) => Ok(langs),
        Err(_) => Ok(SUPPORTED_LANGUAGES.iter().map(|l| l.id.to_string()).collect()),
    }
}

pub fn save_enabled_languages(langs: &HashSet<String>) -> Result<()> {
    let config_dir = get_mod_config_dir(MERGE_AST_MOD_NAME)?;
    fs::create_dir_all(&config_dir)?;
    let config_file = config_dir.join("languages.json");
    let json = serde_json::to_string_pretty(langs)
        .map_err(|e| GikError::Config(format!("Failed to serialize languages: {}", e)))?;
    fs::write(config_file, json)?;
    Ok(())
}

pub fn enable_languages(lang_names: &[String]) -> Result<Vec<String>> {
    let mut current = get_enabled_languages()?;
    let mut enabled_now = Vec::new();

    for name in lang_names {
        let clean = name.trim().to_lowercase();
        if let Some(def) = find_language_by_id(&clean) {
            current.insert(def.id.to_string());
            enabled_now.push(def.name.to_string());
        } else {
            return Err(GikError::Validation(format!(
                "Unsupported language: '{}'. Run 'gik mod merge-ast' to see supported languages.",
                name
            )));
        }
    }

    save_enabled_languages(&current)?;
    Ok(enabled_now)
}

pub fn disable_languages(lang_names: &[String]) -> Result<Vec<String>> {
    let mut current = get_enabled_languages()?;
    let mut disabled_now = Vec::new();

    for name in lang_names {
        let clean = name.trim().to_lowercase();
        if let Some(def) = find_language_by_id(&clean) {
            current.remove(def.id);
            disabled_now.push(def.name.to_string());
        } else {
            return Err(GikError::Validation(format!(
                "Unsupported language: '{}'. Run 'gik mod merge-ast' to see supported languages.",
                name
            )));
        }
    }

    save_enabled_languages(&current)?;
    Ok(disabled_now)
}

pub fn reset_languages() -> Result<()> {
    let all: HashSet<String> = SUPPORTED_LANGUAGES.iter().map(|l| l.id.to_string()).collect();
    save_enabled_languages(&all)
}

pub fn is_language_enabled_for_path(path: &str) -> bool {
    let lang = match find_language_by_path(path) {
        Some(l) => l,
        None => return false,
    };

    // The enabled set is read once per process (languages.json is only
    // changed by `gik mod` commands, which don't merge in the same process).
    static ENABLED: std::sync::OnceLock<Option<HashSet<String>>> = std::sync::OnceLock::new();
    match ENABLED.get_or_init(|| get_enabled_languages().ok()) {
        Some(enabled) => enabled.contains(lang.id),
        None => true,
    }
}

pub fn install_merge_ast() -> Result<PathBuf> {
    let bin_dir = get_mods_bin_dir()?;
    fs::create_dir_all(&bin_dir)?;
    let target_dest = bin_dir.join(MERGE_AST_BIN_NAME);

    println!(
        "{}",
        format!("Installing mod '{}'...", MERGE_AST_MOD_NAME).cyan().bold()
    );

    // 1. If running in the Gik workspace or repository where crates/gik-merge-ast exists,
    // we can build it directly via cargo or copy pre-existing target binary.
    let dev_sources = [
        PathBuf::from("crates/gik-merge-ast"),
        PathBuf::from("../crates/gik-merge-ast"),
    ];

    for src in &dev_sources {
        if src.exists() {
            println!("Detected local source in {:?}. Compiling locally...", src);
            let status = Command::new("cargo")
                .args(["build", "--release", "-p", "gik-merge-ast"])
                .status();

            if let Ok(st) = status {
                if st.success() {
                    let candidates = [
                        PathBuf::from("target/release").join(MERGE_AST_BIN_NAME),
                        PathBuf::from("../target/release").join(MERGE_AST_BIN_NAME),
                    ];
                    for cand in &candidates {
                        if cand.is_file() {
                            fs::copy(cand, &target_dest)?;
                            println!(
                                "{}",
                                format!(
                                    "Successfully installed local build of '{}' to {}",
                                    MERGE_AST_MOD_NAME,
                                    target_dest.display()
                                )
                                .green()
                            );
                            reset_languages()?;
                            return Ok(target_dest);
                        }
                    }
                }
            }
        }
    }

    // 2. Download from GitHub Releases (cargo-dist: .zip on Windows, .tar.xz elsewhere)
    let target_arch = self_update::get_target();
    let archive = ReleaseArchive::for_target(target_arch);
    let download_url = format!(
        "https://github.com/Kyryloloshka/Gik/releases/latest/download/gik-merge-ast-{}{}",
        target_arch,
        archive.extension()
    );

    println!("Downloading from {}...", download_url);

    let resp = ureq::get(&download_url).call();
    match resp {
        Ok(response) => {
            let mut bytes = Vec::new();
            response.into_reader().read_to_end(&mut bytes)?;

            let binary = archive.extract_file(&bytes, MERGE_AST_BIN_NAME)?.ok_or_else(|| {
                GikError::NotFound(format!(
                    "Binary {} not found inside downloaded archive",
                    MERGE_AST_BIN_NAME
                ))
            })?;
            fs::write(&target_dest, binary)?;

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&target_dest, fs::Permissions::from_mode(0o755))?;
            }

            println!(
                "{}",
                format!(
                    "Successfully installed '{}' to {}",
                    MERGE_AST_MOD_NAME,
                    target_dest.display()
                )
                .green()
            );
            reset_languages()?;
            Ok(target_dest)
        }
        Err(e) => {
            // Check if there is already a compiled binary in target/
            for profile in &["release", "debug"] {
                let local_cand = PathBuf::from("target").join(profile).join(MERGE_AST_BIN_NAME);
                if local_cand.is_file() {
                    fs::copy(&local_cand, &target_dest)?;
                    println!(
                        "{}",
                        format!(
                            "Installed '{}' from target/{}/{} to {}",
                            MERGE_AST_MOD_NAME,
                            profile,
                            MERGE_AST_BIN_NAME,
                            target_dest.display()
                        )
                        .green()
                    );
                    reset_languages()?;
                    return Ok(target_dest);
                }
            }

            Err(GikError::Network(format!(
                "Failed to download mod from {}: {}. If compiling from source, run 'cargo build -p gik-merge-ast --release'.",
                download_url, e
            )))
        }
    }
}

/// Archive format of a cargo-dist release asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReleaseArchive {
    Zip,
    TarXz,
}

impl ReleaseArchive {
    /// cargo-dist's defaults: `.zip` for Windows targets, `.tar.xz` for the rest.
    fn for_target(target: &str) -> Self {
        if target.contains("windows") {
            Self::Zip
        } else {
            Self::TarXz
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::TarXz => ".tar.xz",
        }
    }

    /// Returns the contents of the first entry whose file name is `file_name`
    /// (at any depth: cargo-dist tarballs wrap files in a top-level folder).
    fn extract_file(self, archive: &[u8], file_name: &str) -> Result<Option<Vec<u8>>> {
        let bad = |e: &dyn std::fmt::Display| {
            GikError::Network(format!("Failed to read downloaded archive: {}", e))
        };
        let wanted = Some(std::ffi::OsStr::new(file_name));
        match self {
            Self::Zip => {
                let mut zip =
                    zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(|e| bad(&e))?;
                for i in 0..zip.len() {
                    let mut entry = zip.by_index(i).map_err(|e| bad(&e))?;
                    let is_wanted = entry
                        .enclosed_name()
                        .is_some_and(|p| p.file_name() == wanted);
                    if is_wanted {
                        let mut out = Vec::new();
                        entry.read_to_end(&mut out)?;
                        return Ok(Some(out));
                    }
                }
                Ok(None)
            }
            Self::TarXz => {
                let mut tar_bytes = Vec::new();
                lzma_rs::xz_decompress(&mut std::io::Cursor::new(archive), &mut tar_bytes)
                    .map_err(|e| bad(&e))?;
                let mut tar = tar::Archive::new(std::io::Cursor::new(tar_bytes));
                for entry in tar.entries()? {
                    let mut entry = entry?;
                    if entry.path()?.file_name() == wanted {
                        let mut out = Vec::new();
                        entry.read_to_end(&mut out)?;
                        return Ok(Some(out));
                    }
                }
                Ok(None)
            }
        }
    }
}

pub fn uninstall_merge_ast() -> Result<()> {
    let mut removed = false;
    if let Ok(bin_dir) = get_mods_bin_dir() {
        let bin_path = bin_dir.join(MERGE_AST_BIN_NAME);
        if bin_path.exists() {
            fs::remove_file(&bin_path)?;
            println!("Removed binary at {}", bin_path.display());
            removed = true;
        }
    }

    if let Ok(config_dir) = get_mod_config_dir(MERGE_AST_MOD_NAME) {
        if config_dir.exists() {
            fs::remove_dir_all(&config_dir)?;
            println!("Removed mod configuration at {}", config_dir.display());
            removed = true;
        }
    }

    if removed {
        println!("{}", format!("Mod '{}' uninstalled successfully.", MERGE_AST_MOD_NAME).green());
    } else {
        println!("Mod '{}' was not installed.", MERGE_AST_MOD_NAME);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_release_archive_matches_cargo_dist_defaults() {
        assert_eq!(
            ReleaseArchive::for_target("x86_64-pc-windows-msvc").extension(),
            ".zip"
        );
        assert_eq!(
            ReleaseArchive::for_target("x86_64-unknown-linux-gnu").extension(),
            ".tar.xz"
        );
        assert_eq!(
            ReleaseArchive::for_target("aarch64-apple-darwin").extension(),
            ".tar.xz"
        );
    }

    #[test]
    fn test_extract_from_tar_xz_with_top_level_folder() {
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            for (path, data) in [
                ("gik-merge-ast-x86_64-unknown-linux-gnu/README.md", &b"docs"[..]),
                ("gik-merge-ast-x86_64-unknown-linux-gnu/gik-merge-ast", &b"ELF-binary"[..]),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o755);
                header.set_cksum();
                builder.append_data(&mut header, path, data).unwrap();
            }
            builder.finish().unwrap();
        }
        let mut xz = Vec::new();
        lzma_rs::xz_compress(&mut std::io::Cursor::new(tar_bytes), &mut xz).unwrap();

        let got = ReleaseArchive::TarXz.extract_file(&xz, "gik-merge-ast").unwrap();
        assert_eq!(got.as_deref(), Some(&b"ELF-binary"[..]));
        let missing = ReleaseArchive::TarXz.extract_file(&xz, "nope").unwrap();
        assert!(missing.is_none());
    }

    #[test]
    fn test_extract_from_zip() {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            zip.start_file("gik-merge-ast.exe", zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(&mut zip, b"PE-binary").unwrap();
            zip.finish().unwrap();
        }
        let got = ReleaseArchive::Zip
            .extract_file(buf.get_ref(), "gik-merge-ast.exe")
            .unwrap();
        assert_eq!(got.as_deref(), Some(&b"PE-binary"[..]));
    }

    #[test]
    fn test_language_detection_by_path() {
        assert_eq!(find_language_by_path("src/main.rs").unwrap().id, "rust");
        assert_eq!(find_language_by_path("script.py").unwrap().id, "python");
        assert_eq!(find_language_by_path("frontend/app.tsx").unwrap().id, "typescript");
        assert_eq!(find_language_by_path("index.js").unwrap().id, "javascript");
        assert_eq!(find_language_by_path("server.go").unwrap().id, "go");
        assert_eq!(find_language_by_path("main.c").unwrap().id, "c");
        assert_eq!(find_language_by_path("core.cpp").unwrap().id, "cpp");
        assert_eq!(find_language_by_path("App.java").unwrap().id, "java");
        assert_eq!(find_language_by_path("Program.cs").unwrap().id, "csharp");
        assert_eq!(find_language_by_path("script.rb").unwrap().id, "ruby");
        assert_eq!(find_language_by_path("package.json").unwrap().id, "json");
        assert!(find_language_by_path("image.png").is_none());
        assert!(find_language_by_path("notes.txt").is_none());
    }

    #[test]
    fn test_supported_languages_list() {
        assert_eq!(SUPPORTED_LANGUAGES.len(), 11);
    }
}

