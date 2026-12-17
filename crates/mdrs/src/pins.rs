//! Pinned notes: the short list at the top of the file panel.
//!
//! The file holds absolute paths only (`pinned.json` next to `keymap.json`),
//! so a pin survives a rename of the *folder* only as far as the path does —
//! the list is re-checked against the disk on every read and a missing entry is
//! reported instead of silently disappearing.

use std::io;
use std::path::PathBuf;

use serde::Serialize;

/// One pinned entry as the UI needs it: the path plus enough to draw a row.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PinItem {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub exists: bool,
}

pub fn path() -> PathBuf {
    if let Ok(custom) = std::env::var("DIANMO_HOME") {
        return PathBuf::from(custom).join("pinned.json");
    }
    crate::keymap::dir().join("pinned.json")
}

/// Windows compares paths without case; POSIX does not.
fn same(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().replace('\\', "/");
    let (a, b) = (norm(a), norm(b));
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// The stored list, in pin order (newest first), without duplicates.
pub fn load() -> Vec<String> {
    let text = match std::fs::read_to_string(path()) {
        Ok(t) => t,
        Err(_) => return Vec::new(),
    };
    let raw: Vec<String> = serde_json::from_str(&text).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        let item = item.trim().to_string();
        if item.is_empty() || out.iter().any(|x| same(x, &item)) {
            continue;
        }
        out.push(item);
    }
    out
}

/// Write through a temporary file and rename: a crash cannot leave a half list.
pub fn save(list: &[String]) -> io::Result<()> {
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(list).unwrap_or_else(|_| "[]".to_string());
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    match std::fs::rename(&tmp, &p) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Pin or unpin one path and return the resulting list.
pub fn set_pinned(target: &str, pinned: bool) -> Vec<String> {
    let target = target.trim();
    let mut list = load();
    if target.is_empty() {
        return list;
    }
    list.retain(|x| !same(x, target));
    if pinned {
        // newest first: the note just pinned is the one being worked on
        list.insert(0, target.to_string());
    }
    let _ = save(&list);
    list
}

/// Whether this exact path is on the list.
pub fn is_pinned(target: &str) -> bool {
    let target = target.trim();
    !target.is_empty() && load().iter().any(|x| same(x, target))
}

fn descendant_tail<'a>(item: &'a str, folder: &str) -> Option<String> {
    let norm_item = item.trim().replace('\\', "/");
    let norm_folder = folder.trim().replace('\\', "/");
    let norm_folder = norm_folder.trim_end_matches('/');
    if norm_folder.is_empty() {
        return None;
    }
    let prefix = format!("{}/", norm_folder);
    let matches_prefix = if cfg!(windows) {
        norm_item
            .to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
    } else {
        norm_item.starts_with(&prefix)
    };
    if matches_prefix {
        Some(norm_item[prefix.len()..].to_string())
    } else {
        None
    }
}

/// Follow a rename, so a pinned note (or pinned item inside a renamed folder)
/// does not turn into a dead row.
pub fn repath(old: &str, new: &str) -> Vec<String> {
    let mut list = load();
    let mut changed = false;
    for item in list.iter_mut() {
        if same(item, old) {
            *item = new.to_string();
            changed = true;
        } else if let Some(tail) = descendant_tail(item, old) {
            let mut rebuilt = PathBuf::from(new);
            for seg in tail.split('/').filter(|s| !s.is_empty()) {
                rebuilt.push(seg);
            }
            *item = rebuilt.display().to_string();
            changed = true;
        }
    }
    if changed {
        let _ = save(&list);
    }
    list
}

/// Drop the pin of a deleted file or folder (and any pins inside that folder).
pub fn forget(target: &str) -> Vec<String> {
    let mut list = load();
    let before = list.len();
    list.retain(|x| !same(x, target) && descendant_tail(x, target).is_none());
    if list.len() != before {
        let _ = save(&list);
    }
    list
}

/// The list decorated for the UI (name, whether it is a folder, still exists).
pub fn list() -> Vec<PinItem> {
    load()
        .into_iter()
        .map(|path| {
            let pb = PathBuf::from(&path);
            let exists = pb.exists();
            let is_dir = pb.is_dir();
            let name = pb
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| path.clone());
            PinItem { path, name, is_dir, exists }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_ends_with_pinned_json() {
        assert!(path().ends_with("pinned.json"));
    }

    #[test]
    fn pinning_is_ordered_deduplicated_and_removable() {
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-pins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("DIANMO_HOME", &home);

        let a = home.join("a.md");
        let b = home.join("b.md");
        std::fs::write(&a, "# a").unwrap();
        std::fs::write(&b, "# b").unwrap();
        let (a, b) = (a.display().to_string(), b.display().to_string());

        assert!(load().is_empty(), "nothing pinned yet");
        assert_eq!(set_pinned(&a, true), vec![a.clone()]);
        assert_eq!(set_pinned(&b, true), vec![b.clone(), a.clone()], "newest first");
        // pinning twice must not duplicate
        assert_eq!(set_pinned(&a, true), vec![a.clone(), b.clone()]);
        assert!(path().is_file());
        assert!(!path().with_extension("json.tmp").exists(), "temp file is renamed away");

        let items = list();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "a.md");
        assert!(items[0].exists && !items[0].is_dir);

        assert!(is_pinned(&a) && is_pinned(&b));
        assert_eq!(set_pinned(&a, false), vec![b.clone()]);
        assert!(!is_pinned(&a) && is_pinned(&b), "is_pinned follows the list");
        // unpinning something that is not pinned is a no-op, not an error
        assert_eq!(set_pinned(&a, false), vec![b.clone()]);

        // a rename carries the pin along; a delete drops it
        assert_eq!(repath(&b, &a), vec![a.clone()]);
        assert_eq!(load(), vec![a.clone()]);
        assert_eq!(forget(&a), Vec::<String>::new());
        assert!(load().is_empty());

        // a path that vanished is reported, not silently dropped
        set_pinned(&b, true);
        std::fs::remove_file(&b).unwrap();
        let items = list();
        assert_eq!(items.len(), 1);
        assert!(!items[0].exists);

        // a corrupt file reads as "nothing pinned" instead of failing the boot
        std::fs::write(path(), "not json").unwrap();
        assert!(load().is_empty());

        std::env::remove_var("DIANMO_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }
}
