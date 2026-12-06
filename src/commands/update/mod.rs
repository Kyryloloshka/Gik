use crate::core::release_assets::{self, ReleaseArchive};
use crate::error::{GikError, Result};
use std::io::{BufRead, Read, Write};

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/Kyryloloshka/Gik/releases/latest";

#[derive(serde::Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubAsset>,
}

#[derive(serde::Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

fn net(context: &str) -> impl Fn(&dyn std::fmt::Display) -> GikError + '_ {
    move |e| GikError::Network(format!("{}: {}", context, e))
}

/// Updates the running gik binary to the latest GitHub release.
///
/// The archive is chosen by its exact name (`gik-<target>.<ext>`), never by a
/// substring match, so other assets of the release (the merge-ast helper)
/// cannot be picked by mistake. With `force`, the latest release is installed
/// even when it is not newer than the running version.
pub fn update(force: bool) -> Result<()> {
    let target = self_update::get_target();
    let current = env!("CARGO_PKG_VERSION");
    println!("Checking for updates (target: {})...", target);

    let body = ureq::get(LATEST_RELEASE_API)
        .set("User-Agent", "gik-updater")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| net("Failed to query the latest release")(&e))?
        .into_string()?;
    let release: GithubRelease = serde_json::from_str(&body)
        .map_err(|e| net("Failed to parse the latest release")(&e))?;
    let latest = release.tag_name.trim_start_matches('v');

    let newer = self_update::version::bump_is_greater(current, latest)
        .map_err(|e| net("Failed to compare versions")(&e))?;
    if !newer && !force {
        println!("Gik is already up to date (version {}).", current);
        return Ok(());
    }

    let asset_name = release_assets::gik_asset_name(target);
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .ok_or_else(|| {
            GikError::NotFound(format!(
                "Release {} has no {} (no prebuilt gik for target {}); \
                 reinstall with the installer script from the release page",
                release.tag_name, asset_name, target
            ))
        })?;

    println!("Installing release {} (current {})", latest, current);
    print!("Download {} and replace the current gik? [Y/n] ", asset.name);
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    if answer.trim().eq_ignore_ascii_case("n") {
        println!("Update cancelled.");
        return Ok(());
    }

    println!("Downloading {}...", asset.browser_download_url);
    let mut archive = Vec::new();
    ureq::get(&asset.browser_download_url)
        .set("User-Agent", "gik-updater")
        .call()
        .map_err(|e| net("Failed to download the release archive")(&e))?
        .into_reader()
        .read_to_end(&mut archive)?;

    let bin_name = format!("gik{}", std::env::consts::EXE_SUFFIX);
    let binary = ReleaseArchive::for_target(target)
        .extract_file(&archive, &bin_name)?
        .ok_or_else(|| {
            GikError::NotFound(format!("{} not found inside {}", bin_name, asset.name))
        })?;

    let staging = tempfile::tempdir()?;
    let new_exe = staging.path().join(&bin_name);
    std::fs::write(&new_exe, binary)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new_exe, std::fs::Permissions::from_mode(0o755))?;
    }
    self_update::self_replace::self_replace(&new_exe)?;

    println!("Successfully updated to version {}!", latest);
    Ok(())
}
