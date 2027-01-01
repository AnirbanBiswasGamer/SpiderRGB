use serde::Deserialize;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RELEASES_API_URL: &str =
    "https://api.github.com/repos/AnirbanBiswasGamer/SpiderRGB/releases?per_page=10";

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    pub tag: String,
    pub version: String,
    pub download_url: String,
    pub size_bytes: u64,
    pub notes: String,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// Parses a semantic version string like `"v2.1.0"` or `"2.1.0"` into `(major, minor, patch)`.
pub fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let s = raw.trim().trim_start_matches(['v', 'V']);
    let mut parts = s.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch_raw = parts.next().unwrap_or("0");
    let patch = patch_raw
        .split(['-', '+'])
        .next()
        .unwrap_or("0")
        .parse::<u32>()
        .ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => false,
    }
}

/// Checks GitHub Releases for a newer non-probe `SpiderRGB.exe` release.
/// Tries Windows built-in `curl.exe --ssl-no-revoke` first (avoids Schannel CRL failures),
/// and falls back to PowerShell `Invoke-RestMethod` (respects system proxy & TLS 1.2/1.3).
pub fn check_for_update(current_version: &str) -> Result<Option<UpdateInfo>, String> {
    let body = fetch_releases_json()?;
    let releases: Vec<GhRelease> =
        serde_json::from_slice(&body).map_err(|e| format!("Invalid update response: {e}"))?;

    let mut best: Option<(UpdateInfo, (u32, u32, u32))> = None;
    for rel in releases {
        if rel.draft || rel.prerelease {
            continue;
        }
        // Skip standalone probe releases (`probe-v1.0.0`).
        if rel.tag_name.to_ascii_lowercase().starts_with("probe-") {
            continue;
        }
        let Some(ver_tuple) = parse_semver(&rel.tag_name) else {
            continue;
        };
        if !is_newer_version(current_version, &rel.tag_name) {
            continue;
        }
        let Some(asset) = rel
            .assets
            .into_iter()
            .find(|a| a.name.eq_ignore_ascii_case("SpiderRGB.exe"))
        else {
            continue;
        };
        let replace = match &best {
            None => true,
            Some((_, prev)) => ver_tuple > *prev,
        };
        if replace {
            best = Some((
                UpdateInfo {
                    tag: rel.tag_name.clone(),
                    version: rel.tag_name.trim_start_matches(['v', 'V']).to_string(),
                    download_url: asset.browser_download_url,
                    size_bytes: asset.size,
                    notes: format_changelog_text(&rel.body),
                },
                ver_tuple,
            ));
        }
    }

    Ok(best.map(|(info, _)| info))
}

fn fetch_releases_json() -> Result<Vec<u8>, String> {
    let curl_err = match Command::new("curl.exe")
        .args([
            "-fsSL",
            "--ssl-no-revoke",
            "--max-time",
            "12",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: SpiderRGB-Updater",
            RELEASES_API_URL,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        Ok(out) if out.status.success() && !out.stdout.is_empty() => return Ok(out.stdout),
        Ok(out) => String::from_utf8_lossy(&out.stderr).trim().to_string(),
        Err(e) => e.to_string(),
    };

    let ps_cmd = format!(
        "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
         $ProgressPreference = 'SilentlyContinue'; \
         Invoke-WebRequest -UseBasicParsing -TimeoutSec 12 \
         -Headers @{{'Accept'='application/vnd.github+json';'User-Agent'='SpiderRGB-Updater'}} \
         -Uri '{}' | Select-Object -ExpandProperty Content",
        RELEASES_API_URL
    );
    match Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        Ok(out) if out.status.success() && !out.stdout.is_empty() => Ok(out.stdout),
        Ok(out) => {
            let ps_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let detail = if !curl_err.is_empty() {
                curl_err
            } else if !ps_err.is_empty() {
                ps_err
            } else {
                "offline or GitHub unreachable".into()
            };
            let short: String = detail.lines().next().unwrap_or("request failed").chars().take(72).collect();
            Err(format!("Update check failed: {short}"))
        }
        Err(_) => {
            let short: String = curl_err.lines().next().unwrap_or("request failed").chars().take(72).collect();
            Err(format!("Update check failed: {short}"))
        }
    }
}

/// Downloads the updated `SpiderRGB.exe` to a staging file beside the current executable,
/// verifies the PE header (`MZ`) and minimum size, then schedules a self-replacing restart.
pub fn download_and_launch_updater(info: &UpdateInfo) -> Result<(), String> {
    let exe_path = std::env::current_exe().map_err(|e| format!("Cannot resolve EXE path: {e}"))?;
    let dir = exe_path
        .parent()
        .ok_or_else(|| "Cannot resolve EXE directory.".to_string())?;
    let new_path = dir.join("SpiderRGB.exe.new");
    let bak_path = dir.join("SpiderRGB.exe.bak");

    let curl_ok = Command::new("curl.exe")
        .args([
            "-fsSL",
            "--ssl-no-revoke",
            "--max-time",
            "60",
            "-H",
            "User-Agent: SpiderRGB-Updater",
            "-o",
            &new_path.to_string_lossy(),
            &info.download_url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success());

    if !curl_ok {
        let _ = fs::remove_file(&new_path);
        let ps_dl = format!(
            "[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
             $ProgressPreference = 'SilentlyContinue'; \
             Invoke-WebRequest -UseBasicParsing -TimeoutSec 60 \
             -Headers @{{'User-Agent'='SpiderRGB-Updater'}} \
             -Uri '{}' -OutFile '{}'",
            info.download_url.replace('\'', "''"),
            new_path.to_string_lossy().replace('\'', "''")
        );
        let ps_ok = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps_dl])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|o| o.status.success());
        if !ps_ok {
            let _ = fs::remove_file(&new_path);
            return Err("Download failed. Check your connection and try again.".into());
        }
    }

    validate_downloaded_pe(&new_path)?;

    // Save the release notes beside the EXE so the relaunched version displays "What's new" automatically.
    let notes_path = dir.join("spiderrgb_changelog.txt");
    let header = format!("What's new in SpiderRGB v{}\n\n", info.version);
    let body = if info.notes.trim().is_empty() {
        "Bug fixes and performance improvements.".to_string()
    } else {
        info.notes.clone()
    };
    let _ = fs::write(&notes_path, format!("{header}{body}"));

    // Spawn detached cmd.exe that waits briefly for this process to exit, swaps the EXE, and relaunches.
    let pid = std::process::id();
    let script = format!(
        "for /L %%i in (1,1,30) do (tasklist /FI \"PID eq {pid}\" 2>NUL | find /I \"{pid}\" >NUL && timeout /T 1 /NOBREAK >NUL || goto swap) & :swap & move /Y \"{}\" \"{}\" >NUL 2>&1 & move /Y \"{}\" \"{}\" >NUL & start \"\" \"{}\"",
        exe_path.display(),
        bak_path.display(),
        new_path.display(),
        exe_path.display(),
        exe_path.display()
    );

    Command::new("cmd.exe")
        .args(["/C", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to start updater swapper: {e}"))?;

    Ok(())
}

/// Converts simple GitHub Markdown release notes into clean plain text for the Direct2D modal.
pub fn format_changelog_text(raw: &str) -> String {
    let mut lines = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            if lines.last().is_some_and(|l: &String| !l.is_empty()) {
                lines.push(String::new());
            }
            continue;
        }
        let cleaned = t
            .trim_start_matches('#')
            .trim()
            .replace("**", "")
            .replace('`', "");
        let formatted = if let Some(rest) = cleaned.strip_prefix("- ") {
            format!("• {rest}")
        } else if let Some(rest) = cleaned.strip_prefix("* ") {
            format!("• {rest}")
        } else {
            cleaned
        };
        lines.push(formatted);
    }
    lines.join("\n").trim().to_string()
}

pub fn default_changelog_path() -> std::path::PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("spiderrgb_changelog.txt")))
        .unwrap_or_else(|| std::path::PathBuf::from("spiderrgb_changelog.txt"))
}

pub fn take_pending_changelog() -> Option<String> {
    let p = default_changelog_path();
    let txt = fs::read_to_string(&p).ok()?;
    let _ = fs::remove_file(&p);
    let trimmed = txt.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

pub const CURRENT_VERSION_CHANGELOG: &str = "\
Highlights
• Profiles-first home screen & zero-scroll Master Mode Zone Editor (14 modes)
• Progress bar light strips for Steam downloads, file copies, renders & CLI --progress
• Independent GPU >= 80°C alert flash toggle & hover tooltips on icon buttons
• 82 ARGB fan/strip/AIO presets + optional OpenRGB SDK bridge (OFF by default)
• Built-in automatic updates with What's new changelog viewer
• Standalone SpiderRGB-Probe.exe & OpenMouse-style GitHub Pages support portal";

fn validate_downloaded_pe(path: &Path) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| format!("Could not read downloaded file: {e}"))?;
    if bytes.len() < 200_000 || bytes.len() < 2 || bytes[0] != b'M' || bytes[1] != b'Z' {
        let _ = fs::remove_file(path);
        return Err("Downloaded file failed integrity check.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_and_probe_tags() {
        assert_eq!(parse_semver("v2.0.0"), Some((2, 0, 0)));
        assert_eq!(parse_semver("2.1.3"), Some((2, 1, 3)));
        assert_eq!(parse_semver("probe-v1.0.0"), None);
        assert!(is_newer_version("2.0.0", "v2.0.1"));
        assert!(is_newer_version("2.0.0", "v2.1.0"));
        assert!(is_newer_version("2.0.0", "v3.0.0"));
        assert!(!is_newer_version("2.0.0", "v2.0.0"));
        assert!(!is_newer_version("2.1.0", "v2.0.9"));
        let fmt = format_changelog_text("### Highlights\n- **Fast** updates via `curl.exe`\n\n* Cleaner UI");
        assert!(fmt.contains("Highlights"));
        assert!(fmt.contains("• Fast updates via curl.exe"));
        assert!(fmt.contains("• Cleaner UI"));
    }
}
