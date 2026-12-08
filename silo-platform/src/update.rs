//! The "Check for Updates" row.
//!
//! The reference asks GitHub for the newest published release, compares it with
//! the running version and offers to open the download page. It installs
//! nothing: the update check is a read of a public releases list, so there is no
//! signing key and no updater endpoint involved.

use std::time::Duration;

/// The version this build reports.
///
/// SILO's released version lives in `src-tauri/tauri.conf.json`; the native
/// frontend ships as the same application, so it reports the same number. A test
/// below pins the value so a release bump cannot silently leave it behind.
pub const APP_VERSION: &str = "0.5.5";

/// Where the release notes and downloads live.
pub const RELEASES_URL: &str = "https://github.com/antnjhn/SILO/releases";
/// SteamGridDB's API-key page, the About block's other link.
pub const SGDB_KEY_URL: &str = "https://www.steamgriddb.com/profile/preferences/api";
/// The licence the About block links to.
pub const LICENSES_URL: &str = "https://github.com/antnjhn/SILO/blob/main/LICENSE";

/// A published release newer than this build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub latest: String,
    pub url: String,
}

/// Split a version into its numeric parts, ignoring a leading `v` and any
/// `-prerelease`/`+build` suffix.
fn parts(version: &str) -> Vec<u64> {
    version
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

/// Whether `latest` is a newer release than `current`.
///
/// Compared part by part with missing parts treated as zero, so `1.2` and
/// `1.2.0` are the same version.
pub fn is_newer(current: &str, latest: &str) -> bool {
    let current = parts(current);
    let latest = parts(latest);
    let width = current.len().max(latest.len());
    for index in 0..width {
        let ours = current.get(index).copied().unwrap_or(0);
        let theirs = latest.get(index).copied().unwrap_or(0);
        if theirs != ours {
            return theirs > ours;
        }
    }
    false
}

/// Read `releases/latest` from GitHub.
pub fn parse_release(json: &str) -> Result<UpdateInfo, String> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|error| format!("Could not read GitHub's answer: {error}"))?;
    let latest = value
        .get("tag_name")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .trim()
        .trim_start_matches('v')
        .to_string();
    if latest.is_empty() {
        return Err("GitHub did not name a version.".to_string());
    }
    let url = value
        .get("html_url")
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| RELEASES_URL.to_string());
    Ok(UpdateInfo { latest, url })
}

/// Ask GitHub for the newest release. Blocking: call it from a worker thread.
pub fn check(current: &str) -> Result<Option<UpdateInfo>, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|error| format!("Could not start the request: {error}"))?;
    let response = client
        .get("https://api.github.com/repos/antnjhn/SILO/releases/latest")
        .header("User-Agent", "SILO-update-check")
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|error| format!("Could not reach GitHub: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("GitHub answered HTTP {}.", response.status()));
    }
    let text = response
        .text()
        .map_err(|error| format!("Could not read GitHub's answer: {error}"))?;
    let info = parse_release(&text)?;
    Ok(is_newer(current, &info.latest).then_some(info))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reported_version_matches_the_desktop_application() {
        let manifest = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../src-tauri/tauri.conf.json"
        ))
        .expect("the Tauri configuration is part of the workspace");
        assert!(
            manifest.contains(&format!("\"version\": \"{APP_VERSION}\"")),
            "APP_VERSION must match src-tauri/tauri.conf.json"
        );
    }

    #[test]
    fn versions_compare_numerically_not_lexically() {
        assert!(is_newer("0.5.5", "0.5.10"));
        assert!(is_newer("0.5.5", "0.6.0"));
        assert!(is_newer("0.5.5", "1.0.0"));
        assert!(!is_newer("0.5.5", "0.5.5"));
        assert!(!is_newer("0.5.5", "0.5.4"));
        assert!(!is_newer("0.5.5", "v0.5.5"));
        assert!(!is_newer("1.2", "1.2.0"), "missing parts are zero");
    }

    #[test]
    fn a_release_answer_names_the_version_and_the_page() {
        let info = parse_release(
            r#"{"tag_name":"v0.6.0","html_url":"https://github.com/antnjhn/SILO/releases/tag/v0.6.0"}"#,
        )
        .unwrap();
        assert_eq!(info.latest, "0.6.0");
        assert!(info.url.ends_with("v0.6.0"));

        let info = parse_release(r#"{"tag_name":"0.6.0"}"#).unwrap();
        assert_eq!(info.url, RELEASES_URL);

        assert!(parse_release(r#"{"tag_name":""}"#).is_err());
        assert!(parse_release("not json").is_err());
    }
}
