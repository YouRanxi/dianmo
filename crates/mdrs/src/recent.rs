//! Recently opened documents, persisted next to the history store.

use std::path::PathBuf;

fn file() -> PathBuf {
    let mut root = crate::history::root();
    root.pop();
    root.push("recent.json");
    root
}

pub fn load() -> Vec<String> {
    let raw: Vec<String> = std::fs::read_to_string(file())
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
        .unwrap_or_default();
    // older builds stored the Windows \\?\ extended prefix; normalise on read
    let mut out: Vec<String> = Vec::new();
    for p in raw {
        let clean = p.strip_prefix(r"\\?\").unwrap_or(&p).to_string();
        if !out.contains(&clean) {
            out.push(clean);
        }
    }
    out
}

pub fn save(list: &[String]) {
    let _ = std::fs::create_dir_all(file().parent().unwrap_or(std::path::Path::new(".")));
    if let Ok(text) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(file(), text);
    }
}
