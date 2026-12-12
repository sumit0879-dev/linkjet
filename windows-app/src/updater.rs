use anyhow::{anyhow, Result};
#[cfg(windows)]
use serde::Deserialize;
#[cfg(windows)]
use std::io::{Read, Write};
use std::path::PathBuf;

pub const APP_VERSION: &str = match option_env!("LINKJET_APP_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub changelog: String,
    pub exe_download_url: String,
}

#[cfg(windows)]
#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[cfg(windows)]
#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    body: Option<String>,
    assets: Vec<GhAsset>,
}

pub fn parse_semver_tuple(raw: &str) -> (u64, u64, u64) {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let mut parts = trimmed.split('.');
    let maj = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let min = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let pat = parts
        .next()
        .and_then(|s| s.split('-').next())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (maj, min, pat)
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    parse_semver_tuple(latest) > parse_semver_tuple(current)
}

#[cfg(windows)]
pub fn check_latest_release() -> Result<Option<ReleaseInfo>> {
    let url = "https://api.github.com/repos/sumit0879-dev/linkjet/releases/latest";
    let resp: GhRelease = ureq::get(url)
        .set("User-Agent", "LinkJet-Windows-Updater")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| anyhow!("Update check failed: {e}"))?
        .into_json()?;

    let latest_ver = resp.tag_name.trim_start_matches(['v', 'V']).to_string();
    if !is_newer_version(&latest_ver, APP_VERSION) {
        return Ok(None);
    }

    let asset = resp
        .assets
        .into_iter()
        .find(|a| a.name.eq_ignore_ascii_case("LinkJet-Windows-x64.exe"))
        .ok_or_else(|| anyhow!("No Windows .exe asset found in release {}", resp.tag_name))?;

    Ok(Some(ReleaseInfo {
        version: latest_ver,
        tag_name: resp.tag_name,
        changelog: resp
            .body
            .filter(|b| !b.trim().is_empty())
            .unwrap_or_else(|| "Bug fixes and performance improvements.".to_string()),
        exe_download_url: asset.browser_download_url,
    }))
}

#[cfg(not(windows))]
pub fn check_latest_release() -> Result<Option<ReleaseInfo>> {
    Err(anyhow!("Self-update is only supported on Windows"))
}

#[cfg(windows)]
pub fn download_and_launch_self_update(download_url: &str, current_exe: PathBuf) -> Result<()> {
    let tmp_exe = std::env::temp_dir().join("LinkJet-update.exe");
    let resp = ureq::get(download_url)
        .set("User-Agent", "LinkJet-Windows-Updater")
        .call()
        .map_err(|e| anyhow!("Download failed: {e}"))?;

    let mut reader = resp.into_reader();
    let mut out = std::fs::File::create(&tmp_exe)?;
    let mut buf = [0u8; 65_536];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
    }
    out.flush()?;
    drop(out);

    let tmp_str = tmp_exe.to_string_lossy().to_string();
    let cur_str = current_exe.to_string_lossy().to_string();
    let script = format!(
        "timeout /t 2 /nobreak >nul & move /Y \"{tmp_str}\" \"{cur_str}\" & start \"\" \"{cur_str}\""
    );

    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("cmd.exe")
        .args(["/C", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;

    Ok(())
}

#[cfg(not(windows))]
pub fn download_and_launch_self_update(_download_url: &str, _current_exe: PathBuf) -> Result<()> {
    Err(anyhow!("Self-update is only supported on Windows"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("v0.2.15", "0.2.14"));
        assert!(is_newer_version("0.3.0", "0.2.99"));
        assert!(!is_newer_version("v0.2.14", "0.2.14"));
        assert!(!is_newer_version("v0.1.9", "0.2.0"));
    }
}
