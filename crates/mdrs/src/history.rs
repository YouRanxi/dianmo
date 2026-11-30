//! On-disk snapshot store.
//!
//! History lives under the user's app-data directory, keyed by document path —
//! not inside the notes folder. A restart re-hydrates it, so version history
//! survives closing the app (and travels with backups of the app-data dir).

use std::fs;
use std::io;
use std::path::PathBuf;

/// Root directory for all history stores.
pub fn root() -> PathBuf {
    if let Ok(custom) = std::env::var("DIANMO_HOME") {
        return PathBuf::from(custom).join("history");
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.unwrap_or_else(std::env::temp_dir).join("dianmo").join("history")
}

fn key(doc: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    doc.hash(&mut h);
    format!("{:016x}", h.finish())
}

pub fn dir(doc: &str) -> PathBuf {
    // Same file reached by a relative or absolute path must share one history.
    let canonical = std::fs::canonicalize(doc)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| doc.to_string());
    root().join(key(&canonical))
}

/// Write one snapshot; the file name carries time and id so listing needs no index.
pub fn save(doc: &str, id: u64, time: u64, text: &str) -> io::Result<()> {
    let d = dir(doc);
    fs::create_dir_all(&d)?;
    let marker = d.join("origin.txt");
    if !marker.exists() {
        let _ = fs::write(&marker, doc);
    }
    fs::write(d.join(format!("{}-{}.md", time, id)), text)
}

/// Returns (time, id, text) sorted oldest to newest.
pub fn load(doc: &str) -> Vec<(u64, u64, String)> {
    let mut out = Vec::new();
    let rd = match fs::read_dir(dir(doc)) {
        Ok(rd) => rd,
        Err(_) => return out,
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let mut parts = stem.splitn(2, '-');
        let time = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let id = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(time);
        if let Ok(text) = fs::read_to_string(&path) {
            out.push((time, id, text));
        }
    }
    out.sort_by_key(|(time, _, _)| *time);
    out
}

/// Keep the newest N snapshots on disk.
pub fn prune(doc: &str, keep: usize) {
    let mut files: Vec<(u64, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(dir(doc)) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let time = stem.split('-').next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            files.push((time, path));
        }
    }
    files.sort_by_key(|(t, _)| *t);
    let excess = files.len().saturating_sub(keep);
    for (_, path) in files.into_iter().take(excess) {
        let _ = fs::remove_file(path);
    }
}

/// Tests that point DIANMO_HOME at a temp dir must not run concurrently:
/// the variable is process-global.
#[cfg(test)]
pub(crate) static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_roundtrip_and_prune() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("dianmo-hist-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        std::env::set_var("DIANMO_HOME", &home);

        let doc = "C:/notes/a.md";
        save(doc, 1, 100, "one").unwrap();
        save(doc, 2, 200, "two").unwrap();
        let all = load(doc);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].2, "one");

        prune(doc, 1);
        assert_eq!(load(doc).len(), 1);
        assert_eq!(load(doc)[0].2, "two");

        let _ = fs::remove_dir_all(&home);
        std::env::remove_var("DIANMO_HOME");
    }
}
