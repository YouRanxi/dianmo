//! Crash-recovery drafts: the editor's current text is mirrored to disk while
//! the document is dirty, so a kill -9 or battery pull does not lose the session.

use std::path::PathBuf;

pub fn key(doc_path: Option<&str>) -> String {
    match doc_path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => {
            use std::collections::hash_map::DefaultHasher;
            use std::hash::{Hash, Hasher};
            let canonical = crate::history::canonical_doc(p);
            if canonical.is_empty() {
                return "untitled".to_string();
            }
            let mut h = DefaultHasher::new();
            canonical.hash(&mut h);
            format!("{:016x}", h.finish())
        }
        None => "untitled".to_string(),
    }
}

fn file(key: &str) -> PathBuf {
    let mut root = crate::history::root();
    root.pop();
    root.push("drafts");
    root.join(format!("{}.md", key))
}

pub fn save(key: &str, text: &str) {
    let path = file(key);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, text);
}

pub fn load(key: &str) -> Option<String> {
    std::fs::read_to_string(file(key)).ok()
}

pub fn clear(key: &str) {
    let _ = std::fs::remove_file(file(key));
}
