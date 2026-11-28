use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
#[cfg(not(target_os = "android"))]
use std::path::PathBuf;
#[cfg(not(target_os = "android"))]
use std::process::Command;

pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/Arsh-Rana/Halfway/releases?per_page=10";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub update_available: bool,
    pub platform: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub asset_size_bytes: Option<u64>,
    pub release_url: Option<String>,
    pub release_notes: Option<String>,
}

pub fn current_platform_target() -> &'static str {
    if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "desktop"
    }
}

pub fn is_trusted_github_asset_url(url: &str) -> bool {
    if url.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    url.starts_with("https://github.com/Arsh-Rana/Halfway/")
        || url.starts_with("https://objects.githubusercontent.com/")
        || url.starts_with("https://release-assets.githubusercontent.com/")
}

pub fn sanitize_asset_filename(name: &str, platform: &str) -> Result<String, String> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.chars().any(|c| c.is_control())
    {
        return Err("Invalid update asset filename.".into());
    }
    let lower = name.to_ascii_lowercase();
    let valid_ext = match platform {
        "android" => lower.ends_with(".apk"),
        "windows" => lower.ends_with(".exe") || lower.ends_with(".msi"),
        _ => true,
    };
    if !valid_ext {
        return Err(format!(
            "Unexpected update package extension for {}: {}",
            platform, name
        ));
    }
    Ok(name.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedVersion {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<String>,
}

fn parse_version(raw: &str) -> Option<ParsedVersion> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match trimmed.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (trimmed, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let prerelease = pre
        .filter(|s| !s.is_empty())
        .map(|s| s.split('.').map(|id| id.to_ascii_lowercase()).collect())
        .unwrap_or_default();
    Some(ParsedVersion {
        major,
        minor,
        patch,
        prerelease,
    })
}

pub fn compare_semver(current: &str, candidate: &str) -> Ordering {
    let (Some(a), Some(b)) = (parse_version(current), parse_version(candidate)) else {
        return Ordering::Equal;
    };
    match a.major.cmp(&b.major) {
        Ordering::Equal => {}
        ord => return ord,
    }
    match a.minor.cmp(&b.minor) {
        Ordering::Equal => {}
        ord => return ord,
    }
    match a.patch.cmp(&b.patch) {
        Ordering::Equal => {}
        ord => return ord,
    }
    match (a.prerelease.is_empty(), b.prerelease.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            for (pa, pb) in a.prerelease.iter().zip(b.prerelease.iter()) {
                let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => na.cmp(&nb),
                    _ => pa.cmp(pb),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            a.prerelease.len().cmp(&b.prerelease.len())
        }
    }
}

fn pick_platform_asset(assets: &[Value], platform: &str) -> Option<(String, String, Option<u64>)> {
    let mut candidates: Vec<(u8, String, String, Option<u64>)> = Vec::new();
    for item in assets {
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(url) = item.get("browser_download_url").and_then(Value::as_str) else {
            continue;
        };
        if !is_trusted_github_asset_url(url) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let rank = match platform {
            "android" => {
                if lower == "app-universal-release.apk" {
                    Some(0)
                } else if lower.ends_with(".apk") {
                    Some(1)
                } else {
                    None
                }
            }
            "windows" => {
                if lower.ends_with("-setup.exe") {
                    Some(0)
                } else if lower.ends_with(".exe") {
                    Some(1)
                } else if lower.ends_with(".msi") {
                    Some(2)
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(r) = rank {
            let size = item.get("size").and_then(Value::as_u64);
            candidates.push((r, name.to_string(), url.to_string(), size));
        }
    }
    candidates.sort_by_key(|c| c.0);
    candidates
        .into_iter()
        .next()
        .map(|(_, name, url, size)| (name, url, size))
}

pub fn parse_releases_json(
    current_version: &str,
    platform: &str,
    json_body: &str,
) -> Result<UpdateCheckResult, String> {
    let parsed: Value = serde_json::from_str(json_body)
        .map_err(|e| format!("Invalid GitHub releases JSON: {}", e))?;
    let releases: Vec<&Value> = match &parsed {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(_) => vec![&parsed],
        _ => return Err("Unexpected GitHub releases payload shape.".into()),
    };

    let mut best: Option<(ParsedVersion, UpdateCheckResult)> = None;
    for rel in releases {
        if rel.get("draft").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let Some(tag_name) = rel.get("tag_name").and_then(Value::as_str) else {
            continue;
        };
        let Some(ver) = parse_version(tag_name) else {
            continue;
        };
        let normalized = tag_name.trim().trim_start_matches(['v', 'V']).to_string();
        let assets = rel
            .get("assets")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let picked = pick_platform_asset(assets, platform);
        let release_url = rel
            .get("html_url")
            .and_then(Value::as_str)
            .filter(|u| is_trusted_github_asset_url(u))
            .map(str::to_string);
        let release_notes = rel
            .get("body")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let (asset_name, asset_url, asset_size_bytes) = match picked {
            Some((n, u, sz)) => (Some(n), Some(u), sz),
            None => (None, None, None),
        };
        let candidate = UpdateCheckResult {
            current_version: current_version.to_string(),
            latest_version: normalized,
            tag_name: tag_name.to_string(),
            update_available: compare_semver(current_version, tag_name) == Ordering::Less,
            platform: platform.to_string(),
            asset_name,
            asset_url,
            asset_size_bytes,
            release_url,
            release_notes,
        };

        let replace = match &best {
            None => true,
            Some((_, prev)) => {
                let cmp = compare_semver(&prev.tag_name, &candidate.tag_name);
                cmp == Ordering::Less
                    || (cmp == Ordering::Equal
                        && prev.asset_url.is_none()
                        && candidate.asset_url.is_some())
            }
        };
        if replace {
            best = Some((ver, candidate));
        }
    }

    Ok(best.map(|(_, r)| r).unwrap_or_else(|| UpdateCheckResult {
        current_version: current_version.to_string(),
        latest_version: current_version.to_string(),
        tag_name: format!("v{}", current_version),
        update_available: false,
        platform: platform.to_string(),
        asset_name: None,
        asset_url: None,
        asset_size_bytes: None,
        release_url: None,
        release_notes: None,
    }))
}

#[cfg(not(target_os = "android"))]
fn curl_binary() -> &'static str {
    if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    }
}

pub fn check_for_update_blocking() -> Result<UpdateCheckResult, String> {
    let current = env!("CARGO_PKG_VERSION");
    let platform = current_platform_target();

    #[cfg(target_os = "android")]
    let body = crate::android_saf::fetch_releases_json(RELEASES_API_URL)?;

    #[cfg(not(target_os = "android"))]
    let body = {
        let out = Command::new(curl_binary())
            .args([
                "-fsSL",
                "--max-time",
                "15",
                "-A",
                concat!("Halfway/", env!("CARGO_PKG_VERSION")),
                "-H",
                "Accept: application/vnd.github+json",
                RELEASES_API_URL,
            ])
            .output()
            .map_err(|e| format!("Failed to invoke curl for update check: {}", e))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                format!("Update check failed (status {}).", out.status)
            } else {
                format!("Update check failed: {}", err)
            });
        }
        String::from_utf8(out.stdout)
            .map_err(|e| format!("Non-UTF8 response from GitHub releases API: {}", e))?
    };

    parse_releases_json(current, platform, &body)
}

pub fn install_update_blocking(asset_url: String, asset_name: String) -> Result<String, String> {
    if !is_trusted_github_asset_url(&asset_url) {
        return Err("Refused untrusted update download URL.".into());
    }
    let platform = current_platform_target();
    let safe_name = sanitize_asset_filename(&asset_name, platform)?;

    #[cfg(target_os = "android")]
    {
        crate::android_saf::download_and_install_apk(&asset_url, &safe_name)
    }

    #[cfg(not(target_os = "android"))]
    {
        let update_dir: PathBuf = std::env::temp_dir().join("fold-updates");
        std::fs::create_dir_all(&update_dir)
            .map_err(|e| format!("Failed to create update directory: {}", e))?;
        let part_path = update_dir.join(format!("{}.part", safe_name));
        let final_path = update_dir.join(&safe_name);
        let _ = std::fs::remove_file(&part_path);

        let out = Command::new(curl_binary())
            .args([
                "-fsSL",
                "--max-time",
                "300",
                "-A",
                concat!("Halfway/", env!("CARGO_PKG_VERSION")),
                "-o",
            ])
            .arg(&part_path)
            .arg(&asset_url)
            .output()
            .map_err(|e| format!("Failed to download update: {}", e))?;
        if !out.status.success() {
            let _ = std::fs::remove_file(&part_path);
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                format!("Update download failed (status {}).", out.status)
            } else {
                format!("Update download failed: {}", err)
            });
        }
        let meta = std::fs::metadata(&part_path)
            .map_err(|e| format!("Downloaded installer missing: {}", e))?;
        if meta.len() == 0 {
            let _ = std::fs::remove_file(&part_path);
            return Err("Downloaded update installer was empty.".into());
        }
        let _ = std::fs::remove_file(&final_path);
        std::fs::rename(&part_path, &final_path)
            .map_err(|e| format!("Failed to finalize downloaded installer: {}", e))?;

        #[cfg(target_os = "windows")]
        {
            let lower = safe_name.to_ascii_lowercase();
            let spawn_res = if lower.ends_with(".msi") {
                Command::new("msiexec").arg("/i").arg(&final_path).spawn()
            } else {
                Command::new(&final_path).spawn()
            };
            spawn_res.map_err(|e| format!("Failed to launch installer: {}", e))?;
            Ok(format!(
                "Downloaded {} and launched Windows installer.",
                safe_name
            ))
        }

        #[cfg(not(target_os = "windows"))]
        {
            Ok(format!(
                "Downloaded update package to {}.",
                final_path.display()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_handles_prerelease_and_tags() {
        assert_eq!(compare_semver("0.1.0-alpha", "v0.1.0"), Ordering::Less);
        assert_eq!(compare_semver("0.1.0", "v0.1.1-alpha"), Ordering::Less);
        assert_eq!(compare_semver("0.1.0", "v0.2.0"), Ordering::Less);
        assert_eq!(compare_semver("0.1.0", "v0.1.0"), Ordering::Equal);
        assert_eq!(compare_semver("0.2.0", "v0.1.9"), Ordering::Greater);
    }

    #[test]
    fn url_allowlist_and_filename_checks_reject_untrusted_targets() {
        assert!(is_trusted_github_asset_url(
            "https://github.com/Arsh-Rana/Halfway/releases/download/v0.2.0/Halfway_0.2.0_x64-setup.exe"
        ));
        assert!(!is_trusted_github_asset_url(
            "http://github.com/Arsh-Rana/Halfway/releases"
        ));
        assert!(!is_trusted_github_asset_url(
            "https://evil.example.com/Halfway_0.2.0_x64-setup.exe"
        ));
        assert!(sanitize_asset_filename("app-universal-release.apk", "android").is_ok());
        assert!(sanitize_asset_filename("../evil.apk", "android").is_err());
        assert!(sanitize_asset_filename("Halfway_0.2.0_x64-setup.exe", "android").is_err());
        assert!(sanitize_asset_filename("Halfway_0.2.0_x64-setup.exe", "windows").is_ok());
    }

    #[test]
    fn parse_releases_picks_matching_platform_asset_and_skips_drafts() {
        let sample = r#"[
          {
            "tag_name": "v9.9.9",
            "draft": true,
            "html_url": "https://github.com/Arsh-Rana/Halfway/releases/tag/v9.9.9",
            "assets": []
          },
          {
            "tag_name": "v0.2.0",
            "draft": false,
            "html_url": "https://github.com/Arsh-Rana/Halfway/releases/tag/v0.2.0",
            "body": "Bug fixes and faster verify.",
            "assets": [
              {
                "name": "Halfway_0.2.0_x64-setup.exe",
                "size": 2560000,
                "browser_download_url": "https://github.com/Arsh-Rana/Halfway/releases/download/v0.2.0/Halfway_0.2.0_x64-setup.exe"
              },
              {
                "name": "app-universal-release.apk",
                "size": 24192000,
                "browser_download_url": "https://github.com/Arsh-Rana/Halfway/releases/download/v0.2.0/app-universal-release.apk"
              }
            ]
          }
        ]"#;

        let win = parse_releases_json("0.1.0", "windows", sample).unwrap();
        assert!(win.update_available);
        assert_eq!(win.latest_version, "0.2.0");
        assert_eq!(
            win.asset_name.as_deref(),
            Some("Halfway_0.2.0_x64-setup.exe")
        );

        let and = parse_releases_json("0.1.0", "android", sample).unwrap();
        assert!(and.update_available);
        assert_eq!(and.asset_name.as_deref(), Some("app-universal-release.apk"));
    }
}
