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
    pub is_installer: bool,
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

pub fn is_installed_via_setup(current_exe: &std::path::Path) -> bool {
    current_exe
        .parent()
        .map(|p| p.join("unins000.exe").exists())
        .unwrap_or(false)
}

#[cfg(windows)]
pub fn check_latest_release(current_exe: &std::path::Path) -> Result<Option<ReleaseInfo>> {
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

    let prefer_installer = is_installed_via_setup(current_exe);
    let setup_asset = resp
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("LinkJet-Setup-x64.exe"));
    let portable_asset = resp
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("LinkJet-Windows-x64.exe"));

    let (chosen, is_installer) = if prefer_installer {
        match (setup_asset, portable_asset) {
            (Some(s), _) => (s, true),
            (None, Some(p)) => (p, false),
            _ => return Err(anyhow!("No Windows asset found in release {}", resp.tag_name)),
        }
    } else {
        match (portable_asset, setup_asset) {
            (Some(p), _) => (p, false),
            (None, Some(s)) => (s, true),
            _ => return Err(anyhow!("No Windows asset found in release {}", resp.tag_name)),
        }
    };

    Ok(Some(ReleaseInfo {
        version: latest_ver,
        tag_name: resp.tag_name,
        changelog: resp
            .body
            .filter(|b| !b.trim().is_empty())
            .unwrap_or_else(|| crate::prefs::default_whats_new_notes(APP_VERSION)),
        exe_download_url: chosen.browser_download_url.clone(),
        is_installer,
    }))
}

#[cfg(not(windows))]
pub fn check_latest_release(_current_exe: &std::path::Path) -> Result<Option<ReleaseInfo>> {
    Err(anyhow!("Self-update is only supported on Windows"))
}

#[cfg(windows)]
pub fn fetch_release_changelog(tag: &str) -> Result<String> {
    let url = format!(
        "https://api.github.com/repos/sumit0879-dev/linkjet/releases/tags/{tag}"
    );
    let resp: GhRelease = ureq::get(&url)
        .set("User-Agent", "LinkJet-Windows-Updater")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| anyhow!("Failed to fetch release notes: {e}"))?
        .into_json()?;
    Ok(resp
        .body
        .filter(|b| !b.trim().is_empty())
        .unwrap_or_else(|| crate::prefs::default_whats_new_notes(APP_VERSION)))
}

#[cfg(not(windows))]
pub fn fetch_release_changelog(_tag: &str) -> Result<String> {
    Ok(String::new())
}

#[cfg(windows)]
pub fn download_and_launch_self_update(
    download_url: &str,
    current_exe: PathBuf,
    is_installer: bool,
) -> Result<()> {
    let file_name = if is_installer {
        "LinkJet-Setup-update.exe"
    } else {
        "LinkJet-update.exe"
    };
    let tmp_exe = std::env::temp_dir().join(file_name);
    let resp = ureq::get(download_url)
        .set("User-Agent", "LinkJet-Windows-Updater")
        .call()
        .map_err(|e| anyhow!("Download failed: {e}"))?;

    let mut reader = resp.into_reader();
    let mut out = std::fs::File::create(&tmp_exe)?;
    let mut buf = [0u8; 65_536];
    let mut total_written = 0usize;
    let mut magic = [0u8; 2];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if total_written < 2 {
            let take = (2 - total_written).min(n);
            for i in 0..take {
                magic[total_written + i] = buf[i];
            }
        }
        out.write_all(&buf[..n])?;
        total_written += n;
    }
    out.flush()?;
    drop(out);

    if total_written < 512 * 1024 || magic != *b"MZ" {
        let _ = std::fs::remove_file(&tmp_exe);
        return Err(anyhow!("Downloaded file failed executable header verification"));
    }

    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let pid = std::process::id();
    let esc_ps = |p: &std::path::Path| p.to_string_lossy().replace('\'', "''");

    if is_installer {
        let installer_ps = esc_ps(&tmp_exe);
        let script = format!(
            "Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue; \
            Start-Sleep -Milliseconds 300; \
            Start-Process -FilePath '{installer_ps}' -ArgumentList '/SILENT','/SUPPRESSMSGBOXES','/NORESTART','/CLOSEAPPLICATIONS','/RESTARTAPPLICATIONS'"
        );
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
    } else {
        let tmp_ps = esc_ps(&tmp_exe);
        let cur_ps = esc_ps(&current_exe);
        let script = format!(
            "Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue; \
            Start-Sleep -Milliseconds 350; \
            Move-Item -Force -LiteralPath '{tmp_ps}' -Destination '{cur_ps}'; \
            Start-Process -FilePath '{cur_ps}' -ArgumentList '--updated'"
        );
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
    }

    Ok(())
}

#[cfg(not(windows))]
pub fn download_and_launch_self_update(
    _download_url: &str,
    _current_exe: PathBuf,
    _is_installer: bool,
) -> Result<()> {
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
