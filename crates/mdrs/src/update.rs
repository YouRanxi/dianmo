//! Update check against the GitHub releases API.
//!
//! The desktop shell has no HTTP client of its own (the crate is dependency
//! light on purpose), so this shells out to curl, which ships with Windows 10+,
//! macOS and every mainstream Linux. A missing or failing curl degrades to an
//! error message instead of breaking the editor.

use std::process::Command;

use serde_json::{json, Value};

use crate::version;

/// Returns the JSON payload for GET /api/update.
pub fn check() -> String {
    match fetch_latest() {
        Ok(v) => v,
        Err(e) => json!({
            "current": version::VERSION,
            "error": e,
        })
        .to_string(),
    }
}

/// GitHub is unreliable from mainland China, so a failed request is retried
/// through a public proxy. The proxy only forwards bytes; the JSON is the same.
const MIRRORS: [&str; 3] = ["https://gh-proxy.com/", "https://ghfast.top/", "https://ghproxy.net/"];

fn curl_json(url: &str) -> Result<std::process::Output, String> {
    Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "12",
            "-H",
            "Accept: application/vnd.github+json",
            "-A",
            "dianmo-updater",
            url,
        ])
        .output()
        .map_err(|e| format!("无法运行 curl：{e}"))
}

fn is_trusted_release_asset(url: &str) -> bool {
    let prefix = format!("https://github.com/{}/releases/download/", version::REPO);
    url.starts_with(&prefix)
}

fn is_trusted_release_page(url: &str) -> bool {
    let prefix = format!("https://github.com/{}/", version::REPO);
    url.starts_with(&prefix)
}

fn format_curl_failure(first_out: &std::process::Output, tried: &[String]) -> String {
    let err = String::from_utf8_lossy(&first_out.stderr).trim().to_string();
    let friendly = match first_out.status.code() {
        Some(28) => "请求超时：GitHub 响应太慢，请稍后重试",
        Some(22) => "还没有发布版本（或 Release 被删除）",
        Some(6) => "无法解析 github.com，请检查网络",
        Some(7) => "连不上 github.com，请检查网络或代理",
        Some(35) => "TLS 握手失败，可能是代理拦截",
        _ => "",
    };
    let base = if !friendly.is_empty() {
        friendly.to_string()
    } else if err.is_empty() {
        "GitHub 与镜像均不可达".to_string()
    } else {
        format!("请求失败：{err}")
    };
    if tried.is_empty() {
        base
    } else {
        format!("{base}（已尝试镜像：{}）", tried.join("、"))
    }
}

fn fetch_latest() -> Result<String, String> {
    let direct = format!(
        "https://api.github.com/repos/{}/releases/latest",
        version::REPO
    );
    let mut tried: Vec<String> = Vec::new();
    let first_out = curl_json(&direct)?;
    let mut ok_stdout: Option<Vec<u8>> = if first_out.status.success() {
        Some(first_out.stdout.clone())
    } else {
        None
    };

    if ok_stdout.is_none() {
        for mirror in MIRRORS {
            let proxied = format!("{mirror}{direct}");
            match curl_json(&proxied) {
                Ok(o) if o.status.success() => {
                    ok_stdout = Some(o.stdout);
                    break;
                }
                Ok(_) => tried.push(mirror.to_string()),
                Err(e) => tried.push(format!("{mirror} ({e})")),
            }
        }
    }

    let stdout = match ok_stdout {
        Some(b) => b,
        None => return Err(format_curl_failure(&first_out, &tried)),
    };

    let v: Value = serde_json::from_slice(&stdout).map_err(|e| format!("响应解析失败：{e}"))?;
    let latest = v["tag_name"]
        .as_str()
        .unwrap_or("")
        .trim_start_matches('v')
        .to_string();
    let raw_page = v["html_url"].as_str().unwrap_or("");
    let page = if is_trusted_release_page(raw_page) {
        raw_page.to_string()
    } else {
        format!("https://github.com/{}/releases", version::REPO)
    };

    let (apk, apk_sha) = asset_info(&v, ".apk");
    let (exe, exe_sha) = asset_info(&v, ".exe");
    Ok(json!({
        "current": version::VERSION,
        "latest": latest,
        "hasUpdate": is_newer(&latest, version::VERSION),
        "url": page,
        "apk": apk,
        "exe": exe,
        // GitHub is unreliable from mainland China: the client tries these in
        // order and keeps the first download whose SHA-256 matches.
        "apkMirrors": mirrors(&apk),
        "exeMirrors": mirrors(&exe),
        "apkSha256": apk_sha,
        "exeSha256": exe_sha,
        "notes": v["body"].as_str().unwrap_or(""),
        "source": "github",
    })
    .to_string())
}

/// The same asset URL behind a public mirror that works from mainland China.
fn mirrors(url: &str) -> Vec<String> {
    if url.is_empty() {
        return Vec::new();
    }
    MIRRORS
        .iter()
        .map(|m| format!("{m}{url}"))
        .collect()
}

/// Asset URL plus the SHA-256 GitHub reports for it, when available.
fn asset_info(v: &Value, suffix: &str) -> (String, String) {
    let found = v["assets"].as_array().and_then(|list| {
        list.iter().find_map(|a| {
            let url = a["browser_download_url"].as_str()?;
            if !url.ends_with(suffix) || !is_trusted_release_asset(url) {
                return None;
            }
            let digest = a["digest"].as_str().unwrap_or("");
            Some((url.to_string(), digest.trim_start_matches("sha256:").to_string()))
        })
    });
    found.unwrap_or_else(|| (String::new(), String::new()))
}

#[allow(dead_code)]
fn asset(v: &Value, suffix: &str) -> String {
    v["assets"]
        .as_array()
        .and_then(|list| {
            list.iter()
                .filter_map(|a| a["browser_download_url"].as_str())
                .find(|u| u.ends_with(suffix))
        })
        .unwrap_or("")
        .to_string()
}

/// Compare dotted versions: 0.7.10 is newer than 0.7.9.
pub fn is_newer(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.split(['.', '-', '+'])
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    };
    let (x, y) = (parse(a), parse(b));
    for i in 0..x.len().max(y.len()) {
        let xi = *x.get(i).unwrap_or(&0);
        let yi = *y.get(i).unwrap_or(&0);
        if xi != yi {
            return xi > yi;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn compares_dotted_versions() {
        assert!(is_newer("0.7.2", "0.7.1"));
        assert!(is_newer("0.8.0", "0.7.9"));
        assert!(is_newer("0.7.10", "0.7.9"));
        assert!(!is_newer("0.7.1", "0.7.1"));
        assert!(!is_newer("0.6.9", "0.7.0"));
    }

    #[test]
    fn validates_release_asset_urls_and_sha_extraction() {
        let bad = serde_json::json!({
            "assets": [{ "browser_download_url": "https://evil.example.com/a.apk", "digest": "sha256:abc" }]
        });
        assert_eq!(super::asset_info(&bad, ".apk"), (String::new(), String::new()));

        let ok = serde_json::json!({
            "assets": [{
                "browser_download_url": format!("https://github.com/{}/releases/download/v1.8.39/dianmo.apk", super::version::REPO),
                "digest": "sha256:deadbeef"
            }]
        });
        let (u, sha) = super::asset_info(&ok, ".apk");
        assert!(u.ends_with("dianmo.apk"));
        assert_eq!(sha, "deadbeef");
    }
}