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

fn decode_percent(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn canonical_doc(doc: &str) -> String {
    let trimmed = doc.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with("content://") {
        let rest = &trimmed["content://".len()..];
        let authority = rest.split('/').next().unwrap_or("");
        let prefix = format!("content://{}", authority);
        if let Some((_, doc_part)) = trimmed.rsplit_once("/document/") {
            return format!("{}/document/{}", prefix, decode_percent(doc_part));
        }
        return decode_percent(trimmed);
    }
    let clean_fallback = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    let p = PathBuf::from(clean_fallback);
    if let Ok(canon) = std::fs::canonicalize(&p) {
        let s = canon.display().to_string();
        return s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
    }
    if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            let joined = canon_parent.join(name);
            let s = joined.display().to_string();
            return s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
        }
    }
    clean_fallback.to_string()
}

fn key(doc: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    doc.hash(&mut h);
    format!("{:016x}", h.finish())
}

pub fn dir(doc: &str) -> PathBuf {
    let canonical = canonical_doc(doc);
    root().join(key(&canonical))
}

/// Write one snapshot; the file name carries time and id so listing needs no index.
pub fn save(doc: &str, id: u64, time: u64, text: &str) -> io::Result<()> {
    let canonical = canonical_doc(doc);
    if canonical.is_empty() {
        return Ok(());
    }
    let d = root().join(key(&canonical));
    fs::create_dir_all(&d)?;
    let marker = d.join("origin.txt");
    if !marker.exists() {
        let _ = fs::write(&marker, &canonical);
    }
    fs::write(d.join(format!("{}-{}.md", time, id)), text)
}

/// Returns (time, id, text) sorted oldest to newest.
pub fn load(doc: &str) -> Vec<(u64, u64, String)> {
    let canonical = canonical_doc(doc);
    if canonical.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let rd = match fs::read_dir(root().join(key(&canonical))) {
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
    out.sort_by_key(|(time, id, _)| (*time, *id));
    out
}

/// Keep the newest N snapshots on disk.
pub fn prune(doc: &str, keep: usize) {
    let canonical = canonical_doc(doc);
    if canonical.is_empty() {
        return;
    }
    let mut files: Vec<(u64, u64, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(root().join(key(&canonical))) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let mut parts = stem.splitn(2, '-');
            let time = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let id = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(time);
            files.push((time, id, path));
        }
    }
    files.sort_by_key(|(t, id, _)| (*t, *id));
    let excess = files.len().saturating_sub(keep);
    for (_, _, path) in files.into_iter().take(excess) {
        let _ = fs::remove_file(path);
    }
}

fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            copy_dir_recursive(&p, &target)?;
        } else {
            fs::copy(&p, &target)?;
        }
    }
    Ok(())
}

/// Move history snapshots when a document is renamed or moved.
pub fn migrate(old_doc: &str, new_doc: &str) {
    let old_canon = canonical_doc(old_doc);
    let new_canon = canonical_doc(new_doc);
    if old_canon.is_empty() || new_canon.is_empty() {
        return;
    }
    let old_dir = root().join(key(&old_canon));
    let new_dir = root().join(key(&new_canon));
    if old_dir == new_dir || !old_dir.is_dir() || new_dir.exists() {
        return;
    }
    if let Some(parent) = new_dir.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let moved = if fs::rename(&old_dir, &new_dir).is_ok() {
        true
    } else if copy_dir_recursive(&old_dir, &new_dir).is_ok() {
        let _ = fs::remove_dir_all(&old_dir);
        true
    } else {
        false
    };
    if moved {
        let _ = fs::write(new_dir.join("origin.txt"), &new_canon);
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

    #[test]
    fn saf_uris_isolate_distinct_docs_and_unify_tree_vs_direct() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("dianmo-hist-saf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        std::env::set_var("DIANMO_HOME", &home);

        let tree_a = "content://com.android.externalstorage.documents/tree/primary%3Anotes/document/primary%3Anotes%2Fa.md";
        let direct_a = "content://com.android.externalstorage.documents/document/primary%3Anotes%2Fa.md";
        let tree_b = "content://com.android.externalstorage.documents/tree/primary%3Anotes/document/primary%3Anotes%2Fb.md";

        save(tree_a, 1, 100, "alpha").unwrap();
        save(tree_b, 1, 100, "beta").unwrap();
        save("", 1, 100, "empty").unwrap();

        let loaded_a = load(direct_a);
        assert_eq!(loaded_a.len(), 1);
        assert_eq!(loaded_a[0].2, "alpha");

        let loaded_b = load(tree_b);
        assert_eq!(loaded_b.len(), 1);
        assert_eq!(loaded_b[0].2, "beta");

        assert!(load("").is_empty());

        let _ = fs::remove_dir_all(&home);
        std::env::remove_var("DIANMO_HOME");
    }

    #[test]
    fn migrate_moves_history_to_new_path() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("dianmo-hist-mig-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        std::env::set_var("DIANMO_HOME", &home);

        let old_doc = "content://com.android.externalstorage.documents/tree/primary%3Anotes/document/primary%3Anotes%2Fold.md";
        let new_doc = "content://com.android.externalstorage.documents/tree/primary%3Anotes/document/primary%3Anotes%2Fnew.md";

        save(old_doc, 1, 100, "v1").unwrap();
        migrate(old_doc, new_doc);

        assert!(load(old_doc).is_empty());
        let moved = load(new_doc);
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].2, "v1");

        let _ = fs::remove_dir_all(&home);
        std::env::remove_var("DIANMO_HOME");
    }
}
