//! GitHub Releases update checker with 24-hour throttling and persistent preferences.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/WelsonLiong/eFootball-CPK-Manager/releases/latest";
const CHECK_INTERVAL_SECS: u64 = 86_400; // 24 hours

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub html_url: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    pub auto_check: bool,
    pub last_checked_unix: u64,
    pub skipped_version: Option<String>,
    pub theme: String,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            auto_check: true,
            last_checked_unix: 0,
            skipped_version: None,
            theme: "dark".to_string(),
        }
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn state_file_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|d| d.join("eFootballCPKManager").join("update_state.json"))
}

pub fn load_update_state() -> UpdateState {
    let Some(path) = state_file_path() else {
        return UpdateState::default();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return UpdateState::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_update_state(state: &UpdateState) {
    let Some(path) = state_file_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = std::fs::write(path, json);
    }
}

/// Parse a tag like `v1.2.3` or `1.2.3-rc1` into `(major, minor, patch)`.
pub fn parse_semver(tag: &str) -> Option<(u64, u64, u64)> {
    let trimmed = tag.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

pub fn should_auto_check(state: &UpdateState, now_unix: u64) -> bool {
    state.auto_check && now_unix.saturating_sub(state.last_checked_unix) >= CHECK_INTERVAL_SECS
}

pub fn fetch_latest_release() -> Result<ReleaseInfo, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(4))
        .timeout_read(Duration::from_secs(4))
        .build();

    let resp = agent
        .get(LATEST_RELEASE_API)
        .set("User-Agent", "eFootball-CPK-Manager")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Failed to reach GitHub: {e}"))?;

    serde_json::from_reader(resp.into_reader())
        .map_err(|e| format!("Invalid GitHub response: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_semver() {
        assert_eq!(parse_semver("v1.0.0"), Some((1, 0, 0)));
        assert_eq!(parse_semver("1.2.10"), Some((1, 2, 10)));
        assert_eq!(parse_semver("V2.3.4-beta"), Some((2, 3, 4)));
        assert_eq!(parse_semver("invalid"), None);
    }

    #[test]
    fn test_is_newer_version() {
        assert!(is_newer_version("1.0.0", "v1.0.1"));
        assert!(is_newer_version("v1.2.0", "v1.10.0"));
        assert!(!is_newer_version("1.0.0", "v1.0.0"));
        assert!(!is_newer_version("1.1.0", "v1.0.9"));
    }

    #[test]
    fn test_should_auto_check() {
        let mut s = UpdateState::default();
        assert!(should_auto_check(&s, 100_000));

        s.last_checked_unix = 100_000;
        assert!(!should_auto_check(&s, 100_000 + 3600));
        assert!(should_auto_check(&s, 100_000 + 86_400));

        s.auto_check = false;
        assert!(!should_auto_check(&s, 100_000 + 200_000));
    }
}
