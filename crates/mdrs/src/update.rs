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

fn cnb_download_prefix_for(cnb_repo: &str) -> Option<String> {
    let r = cnb_repo.trim().trim_matches('/');
    if r.is_empty() {
        None
    } else {
        Some(format!("https://cnb.cool/{r}/-/releases/download/"))
    }
}

fn cnb_latest_json_url() -> Option<String> {
    cnb_download_prefix_for(version::CNB_REPO).map(|p| format!("{p}latest/latest.json"))
}

fn cnb_mirror_of(url: &str, cnb_repo: &str) -> Option<String> {
    let cnb_prefix = cnb_download_prefix_for(cnb_repo)?;
    let gh_prefix = format!("https://github.com/{}/releases/download/", version::REPO);
    url.strip_prefix(&gh_prefix)
        .map(|tail| format!("{cnb_prefix}{tail}"))
}

fn canonical_github_url(url: &str, cnb_repo: &str) -> String {
    if let Some(cnb_prefix) = cnb_download_prefix_for(cnb_repo) {
        if let Some(tail) = url.strip_prefix(&cnb_prefix) {
            return format!("https://github.com/{}/releases/download/{tail}", version::REPO);
        }
    }
    url.to_string()
}

fn is_trusted_release_asset(url: &str) -> bool {
    is_trusted_release_asset_with_cnb(url, version::CNB_REPO)
}

fn is_trusted_release_asset_with_cnb(url: &str, cnb_repo: &str) -> bool {
    let prefix = format!("https://github.com/{}/releases/download/", version::REPO);
    if url.starts_with(&prefix) {
        return true;
    }
    cnb_download_prefix_for(cnb_repo).is_some_and(|p| url.starts_with(&p))
}

fn is_trusted_release_page(url: &str) -> bool {
    let prefix = format!("https://github.com/{}/", version::REPO);
    if url.starts_with(&prefix) {
        return true;
    }
    let r = version::CNB_REPO.trim().trim_matches('/');
    !r.is_empty() && url.starts_with(&format!("https://cnb.cool/{r}/"))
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

/// A release manifest must at least carry a non-empty `tag_name`; anything else
/// (HTML error page, truncated upload, unrelated JSON) is not usable.
fn is_release_manifest(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|v| v.get("tag_name").and_then(|t| t.as_str()).map(|s| !s.trim().is_empty()))
        .unwrap_or(false)
}

fn fetch_latest() -> Result<String, String> {
    let direct = format!(
        "https://api.github.com/repos/{}/releases/latest",
        version::REPO
    );
    let mut tried: Vec<String> = Vec::new();
    let mut source = "github";
    let mut ok_stdout: Option<Vec<u8>> = None;

    // When a CNB.cool domestic mirror is configured, query its CDN-backed
    // latest.json first so mainland China update checks complete in < 0.3s.
    if let Some(cnb_url) = cnb_latest_json_url() {
        match curl_json(&cnb_url) {
            Ok(o) if o.status.success() && !o.stdout.is_empty() => {
                // Only accept a real release manifest: a CDN error page or a
                // half-written latest.json must not shadow the GitHub fallback.
                if is_release_manifest(&o.stdout) {
                    ok_stdout = Some(o.stdout);
                    source = "cnb";
                } else {
                    tried.push("cnb.cool（响应不是发行清单）".to_string());
                }
            }
            Ok(_) => tried.push("cnb.cool".to_string()),
            Err(e) => tried.push(format!("cnb.cool ({e})")),
        }
    }

    let mut first_out_opt: Option<std::process::Output> = None;
    if ok_stdout.is_none() {
        let first_out = curl_json(&direct)?;
        if first_out.status.success() {
            ok_stdout = Some(first_out.stdout.clone());
        } else {
            first_out_opt = Some(first_out);
        }
    }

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
        None => {
            if let Some(ref first_out) = first_out_opt {
                return Err(format_curl_failure(first_out, &tried));
            }
            return Err("无法连接更新服务".to_string());
        }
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

    let (raw_apk, apk_sha) = pick_apk(&v);
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let (raw_exe, exe_sha) = pick_desktop_asset(&v, os);
    let apk = canonical_github_url(&raw_apk, version::CNB_REPO);
    let exe = canonical_github_url(&raw_exe, version::CNB_REPO);
    Ok(json!({
        "current": version::VERSION,
        "latest": latest,
        "hasUpdate": is_newer(&latest, version::VERSION),
        "url": page,
        "apk": apk,
        "exe": exe,
        // Domestic CNB CDN comes first when configured, followed by GitHub proxies.
        "apkMirrors": mirrors_with_cnb(&apk, version::CNB_REPO),
        "exeMirrors": mirrors_with_cnb(&exe, version::CNB_REPO),
        "apkSha256": apk_sha,
        "exeSha256": exe_sha,
        "notes": v["body"].as_str().unwrap_or(""),
        "source": source,
    })
    .to_string())
}

/// Download mirrors for `url`: CNB domestic CDN first (if configured), then public proxies.
fn mirrors_with_cnb(url: &str, cnb_repo: &str) -> Vec<String> {
    if url.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(MIRRORS.len() + 1);
    if let Some(cnb) = cnb_mirror_of(url, cnb_repo) {
        out.push(cnb);
    }
    for m in MIRRORS {
        out.push(format!("{m}{url}"));
    }
    out
}

/// Asset URL plus the SHA-256 GitHub reports for it, when available.
fn asset_info(v: &Value, suffix: &str) -> (String, String) {
    asset_info_matching(v, |url| url.ends_with(suffix))
}

/// Like [`asset_info`], but the caller decides which asset names qualify.
/// Only assets hosted on this repository's own release pages are accepted.
fn asset_info_matching(v: &Value, matches: impl Fn(&str) -> bool) -> (String, String) {
    let found = v["assets"].as_array().and_then(|list| {
        list.iter().find_map(|a| {
            let url = a["browser_download_url"].as_str()?;
            if !matches(url) || !is_trusted_release_asset(url) {
                return None;
            }
            let digest = a["digest"].as_str().unwrap_or("");
            Some((url.to_string(), digest.trim_start_matches("sha256:").to_string()))
        })
    });
    found.unwrap_or_else(|| (String::new(), String::new()))
}

/// The Android APK a generic "give me the APK" caller should get: always the
/// universal build (all ABIs). The arm64-only slim build is named with
/// `arm64`/`aarch64` and is picked by the Android client itself on phones that
/// can use it, so it must never win here.
fn pick_apk(v: &Value) -> (String, String) {
    asset_info_matching(v, |url| {
        let lower = url.to_ascii_lowercase();
        lower.ends_with(".apk") && !lower.contains("arm64") && !lower.contains("aarch64")
    })
}

/// Which desktop download a release should point at for `os`.
///
/// Windows: a GNU-toolchain build cannot start without `WebView2Loader.dll`
/// beside it, so it ships a `.zip` (exe + DLL). An MSVC build links the loader
/// statically and ships a bare `.exe`. When a release carries both, the zip is
/// the one that is certain to run. macOS/Linux: the per-OS `.tar.gz`.
fn pick_desktop_asset(v: &Value, os: &str) -> (String, String) {
    match os {
        "windows" => {
            let (zip, zip_sha) = asset_info(v, ".zip");
            if !zip.is_empty() {
                (zip, zip_sha)
            } else {
                asset_info(v, ".exe")
            }
        }
        "macos" => {
            let (dmg, dmg_sha) =
                asset_info_matching(v, |u| u.ends_with(".dmg") && u.contains("-macos-"));
            if !dmg.is_empty() {
                (dmg, dmg_sha)
            } else {
                asset_info_matching(v, |u| u.ends_with(".tar.gz") && u.contains("-macos-"))
            }
        }
        _ => asset_info_matching(v, |u| u.ends_with(".tar.gz") && u.contains("-linux-")),
    }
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

    /// A release fixture: every name becomes a trusted asset URL with a
    /// digest that encodes its index ("00", "01", ...) so assertions can tell
    /// which asset was chosen.
    fn release(names: &[&str]) -> serde_json::Value {
        let assets: Vec<serde_json::Value> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                serde_json::json!({
                    "browser_download_url": format!(
                        "https://github.com/{}/releases/download/v1.8.50/{}",
                        super::version::REPO, n
                    ),
                    "digest": format!("sha256:{:02x}", i),
                })
            })
            .collect();
        serde_json::json!({ "assets": assets })
    }

    #[test]
    fn windows_prefers_zip_when_both_zip_and_exe_exist() {
        let v = release(&["dianmo-windows-1.8.50.exe", "dianmo-windows-1.8.50.zip"]);
        let (u, sha) = super::pick_desktop_asset(&v, "windows");
        assert!(u.ends_with(".zip"));
        assert_eq!(sha, "01");
    }

    #[test]
    fn windows_uses_exe_when_no_zip_is_published() {
        let v = release(&["dianmo-windows-1.8.50.exe"]);
        let (u, sha) = super::pick_desktop_asset(&v, "windows");
        assert!(u.ends_with(".exe"));
        assert_eq!(sha, "00");
    }

    #[test]
    fn desktop_asset_accepts_only_trusted_hosts() {
        let bad = serde_json::json!({ "assets": [
            { "browser_download_url": "https://evil.example.com/dianmo-windows-1.8.50.zip", "digest": "sha256:aa" },
            { "browser_download_url": "https://evil.example.com/dianmo-windows-1.8.50.exe", "digest": "sha256:bb" }
        ]});
        assert_eq!(super::pick_desktop_asset(&bad, "windows"), (String::new(), String::new()));
        let ok = serde_json::json!({ "assets": [
            { "browser_download_url": format!("https://github.com/{}/releases/download/v1.8.50/dianmo-windows-1.8.50.zip", super::version::REPO), "digest": "sha256:12" }
        ]});
        assert_eq!(super::pick_desktop_asset(&ok, "windows").1, "12");
    }

    #[test]
    fn apk_pick_skips_the_arm64_slim_build() {
        let v = release(&["dianmo-android-slim-arm64-1.8.50.apk", "dianmo-android-1.8.50.apk"]);
        let (u, sha) = super::pick_apk(&v);
        assert!(u.ends_with("dianmo-android-1.8.50.apk"));
        assert_eq!(sha, "01");
        // only the slim build present: nothing generic to hand out
        let only_slim = release(&["dianmo-android-slim-arm64-1.8.50.apk"]);
        assert_eq!(super::pick_apk(&only_slim), (String::new(), String::new()));
    }

    #[test]
    fn macos_and_linux_pick_their_own_tarball() {
        let v = release(&[
            "dianmo-linux-amd64-1.8.50.deb",
            "dianmo-linux-x86_64-1.8.50.tar.gz",
            "dianmo-macos-universal-1.8.50.tar.gz",
            "dianmo-windows-1.8.50.exe",
        ]);
        assert!(super::pick_desktop_asset(&v, "macos").0.ends_with("dianmo-macos-universal-1.8.50.tar.gz"));
        assert!(super::pick_desktop_asset(&v, "linux").0.ends_with("dianmo-linux-x86_64-1.8.50.tar.gz"));

        let with_dmg = release(&[
            "dianmo-macos-universal-1.8.50.dmg",
            "dianmo-macos-universal-1.8.50.tar.gz",
        ]);
        assert!(super::pick_desktop_asset(&with_dmg, "macos").0.ends_with("dianmo-macos-universal-1.8.50.dmg"));
    }

    #[test]
    fn cnb_mirror_prepends_domestic_cdn_and_normalizes_urls() {
        let gh = format!(
            "https://github.com/{}/releases/download/v1.8.50/dianmo-windows-1.8.50.exe",
            super::version::REPO
        );
        // Empty CNB_REPO leaves only public proxies
        let without = super::mirrors_with_cnb(&gh, "");
        assert_eq!(without.len(), super::MIRRORS.len());
        assert!(without[0].starts_with("https://gh-proxy.com/"));

        // Configured CNB_REPO puts Tencent CDN URL first and trusts it
        let with = super::mirrors_with_cnb(&gh, "YouRanxi/dianmo");
        assert_eq!(
            with[0],
            "https://cnb.cool/YouRanxi/dianmo/-/releases/download/v1.8.50/dianmo-windows-1.8.50.exe"
        );
        assert!(super::is_trusted_release_asset_with_cnb(&with[0], "YouRanxi/dianmo"));
        assert!(!super::is_trusted_release_asset_with_cnb(&with[0], ""));
        assert_eq!(super::canonical_github_url(&with[0], "YouRanxi/dianmo"), gh);
    }

    #[test]
    fn cnb_response_must_be_a_release_manifest_to_be_used() {
        assert!(super::is_release_manifest(br#"{"tag_name":"v1.8.50","assets":[]}"#));
        // an HTML error page served with 200, an empty object or a broken upload
        assert!(!super::is_release_manifest(b"<html><body>404</body></html>"));
        assert!(!super::is_release_manifest(br#"{"message":"not found"}"#));
        assert!(!super::is_release_manifest(br#"{"tag_name":"v1.8.50","#));
        assert!(!super::is_release_manifest(br#"{"tag_name":"  "}"#));
        assert!(!super::is_release_manifest(b""));
    }
}