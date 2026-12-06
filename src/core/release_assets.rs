//! Names and formats of the release archives gik downloads from GitHub.
//!
//! This is the one place that knows the naming contract with
//! `.github/workflows/release.yml`:
//!
//! - gik's own archives keep cargo-dist's names: `gik-<target>.zip` on Windows,
//!   `gik-<target>.tar.gz` elsewhere, with the binary in a `gik-<target>/`
//!   folder inside the tarball.
//! - the merge-ast helper archives are renamed by the release workflow to a
//!   short platform name (`gik-merge-ast-windows-x64.zip`, ...). Their names
//!   must not contain a target triple: `self_update` (used by `gik update`,
//!   including in already released versions) picks the first asset whose name
//!   contains the target triple, and GitHub lists assets by name, so a helper
//!   archive named with the triple would be picked instead of gik's.

use crate::error::{GikError, Result};
use std::io::Read;

/// File name of gik's own archive for `target` in a release (cargo-dist's name).
pub fn gik_asset_name(target: &str) -> String {
    format!("gik-{target}{}", ReleaseArchive::for_target(target).extension())
}

/// Short platform name used in helper asset names, for the targets gik releases.
fn helper_platform(target: &str) -> Option<&'static str> {
    match target {
        "x86_64-pc-windows-msvc" => Some("windows-x64"),
        "x86_64-unknown-linux-gnu" => Some("linux-x64"),
        "aarch64-apple-darwin" => Some("macos-arm64"),
        _ => None,
    }
}

/// File name of the merge-ast helper archive for `target` in a release.
pub fn helper_asset_name(target: &str) -> Option<String> {
    let platform = helper_platform(target)?;
    let ext = ReleaseArchive::for_target(target).extension();
    Some(format!("gik-merge-ast-{platform}{ext}"))
}

/// Archive format of a release asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseArchive {
    Zip,
    TarGz,
}

impl ReleaseArchive {
    /// `.zip` for Windows targets, `.tar.gz` for the rest (see `unix-archive`
    /// in Cargo.toml; `self_update` cannot unpack `.tar.xz`).
    pub fn for_target(target: &str) -> Self {
        if target.contains("windows") {
            Self::Zip
        } else {
            Self::TarGz
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::TarGz => ".tar.gz",
        }
    }

    /// Returns the contents of the first entry whose file name is `file_name`
    /// (at any depth: cargo-dist tarballs wrap files in a top-level folder).
    pub fn extract_file(self, archive: &[u8], file_name: &str) -> Result<Option<Vec<u8>>> {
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
            Self::TarGz => {
                let gz = flate2::read::GzDecoder::new(std::io::Cursor::new(archive));
                let mut tar = tar::Archive::new(gz);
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

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASED_TARGETS: [&str; 3] = [
        "x86_64-pc-windows-msvc",
        "x86_64-unknown-linux-gnu",
        "aarch64-apple-darwin",
    ];

    /// Mirrors `self_update`'s `ReleaseAsset::asset_for` without an identifier,
    /// i.e. what released gik versions use to pick the `gik update` archive.
    fn self_update_would_pick(asset: &str, target: &str, os: &str, arch: &str) -> bool {
        asset.contains(target) || (asset.contains(os) && asset.contains(arch))
    }

    #[test]
    fn helper_assets_are_never_mistaken_for_gik() {
        for (target, os, arch) in [
            ("x86_64-pc-windows-msvc", "windows", "x86_64"),
            ("x86_64-unknown-linux-gnu", "linux", "x86_64"),
            ("aarch64-apple-darwin", "macos", "aarch64"),
        ] {
            for helper_target in RELEASED_TARGETS {
                let helper = helper_asset_name(helper_target).unwrap();
                assert!(
                    !self_update_would_pick(&helper, target, os, arch),
                    "{helper} would be picked by gik update on {target}"
                );
            }
            // gik's own archive is still what released versions pick.
            assert!(self_update_would_pick(&gik_asset_name(target), target, os, arch));
        }
    }

    #[test]
    fn asset_names_and_paths() {
        assert_eq!(
            helper_asset_name("x86_64-pc-windows-msvc").as_deref(),
            Some("gik-merge-ast-windows-x64.zip")
        );
        assert_eq!(
            helper_asset_name("x86_64-unknown-linux-gnu").as_deref(),
            Some("gik-merge-ast-linux-x64.tar.gz")
        );
        assert_eq!(
            helper_asset_name("aarch64-apple-darwin").as_deref(),
            Some("gik-merge-ast-macos-arm64.tar.gz")
        );
        assert_eq!(helper_asset_name("riscv64gc-unknown-linux-gnu"), None);
        assert_eq!(
            gik_asset_name("x86_64-pc-windows-msvc"),
            "gik-x86_64-pc-windows-msvc.zip"
        );
        assert_eq!(
            gik_asset_name("aarch64-apple-darwin"),
            "gik-aarch64-apple-darwin.tar.gz"
        );
    }

    #[test]
    fn extract_from_tar_gz_with_top_level_folder() {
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
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut gz, &tar_bytes).unwrap();
        let gz = gz.finish().unwrap();

        let got = ReleaseArchive::TarGz.extract_file(&gz, "gik-merge-ast").unwrap();
        assert_eq!(got.as_deref(), Some(&b"ELF-binary"[..]));
        assert!(ReleaseArchive::TarGz.extract_file(&gz, "nope").unwrap().is_none());
    }

    #[test]
    fn extract_from_zip() {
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
}
