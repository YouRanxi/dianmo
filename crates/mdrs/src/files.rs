//! Folder browsing and markdown discovery for the sidebar.
//!
//! Notes are plain files in real folders, so the app
//! only needs a directory listing and a bounded recursive search. Nothing here
//! writes; opening and saving still go through the engine.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

const MD_EXT: [&str; 4] = ["md", "markdown", "mdown", "txt"];
const SKIP_DIRS: [&str; 6] = ["node_modules", "target", ".git", ".trash", "vendor", "dist"];
const MAX_ENTRIES: usize = 5000;

#[derive(Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: u64,
}

fn is_markdown(p: &Path) -> bool {
    match p.extension() {
        Some(ext) => MD_EXT.contains(&ext.to_string_lossy().to_lowercase().as_str()),
        None => false,
    }
}

fn entry_of(path: &Path, is_dir: bool) -> Entry {
    let meta = std::fs::metadata(path).ok();
    let modified = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Entry {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string()),
        path: path.display().to_string(),
        is_dir,
        size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
        modified,
    }
}

/// Directories and markdown files directly inside one folder.
pub fn list_dir(dir: &str) -> Result<(Vec<Entry>, Vec<Entry>), String> {
    let base = PathBuf::from(dir);
    if !base.is_dir() {
        return Err(format!("不是文件夹: {}", dir));
    }
    let reader = std::fs::read_dir(&base).map_err(|e| format!("读取失败: {}", e))?;
    let mut dirs: Vec<Entry> = Vec::new();
    let mut files: Vec<Entry> = Vec::new();

    for item in reader.flatten() {
        let path = item.path();
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.ends_with('~') {
            continue;
        }
        let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            dirs.push(entry_of(&path, true));
        } else if is_markdown(&path) {
            files.push(entry_of(&path, false));
        }
    }

    dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok((dirs, files))
}

/// Recursive markdown search under a root, newest first, capped.
pub fn find(root: &str, query: &str, limit: usize) -> Vec<Entry> {
    let base = PathBuf::from(root);
    if !base.is_dir() {
        return Vec::new();
    }
    let needle = query.trim().to_lowercase();
    let limit = if limit == 0 { 200 } else { limit.min(1000) };
    let mut found: Vec<Entry> = Vec::new();
    let mut stack = vec![base.clone()];
    let mut seen = 0usize;

    while let Some(dir) = stack.pop() {
        if seen >= MAX_ENTRIES {
            break;
        }
        let reader = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        for item in reader.flatten() {
            seen += 1;
            if seen >= MAX_ENTRIES {
                break;
            }
            let path = item.path();
            let name = item.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name.ends_with('~') {
                continue;
            }
            let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(path);
                }
                continue;
            }
            if !is_markdown(&path) {
                continue;
            }
            let rel = path.strip_prefix(&base).unwrap_or(&path);
            let haystack = rel.to_string_lossy().to_lowercase();
            if needle.is_empty() || haystack.contains(&needle) {
                found.push(entry_of(&path, false));
            }
        }
    }

    found.sort_by(|a, b| b.modified.cmp(&a.modified));
    found.truncate(limit);
    found
}

/// Validate a simple file name (no path traversal or directory separators).
fn valid_filename(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err("无效的文件名".into());
    }
    if trimmed.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Err("文件名包含非法字符".into());
    }
    Ok(if trimmed.contains('.') {
        trimmed.to_string()
    } else {
        format!("{}.md", trimmed)
    })
}

/// Create a new markdown file inside `dir`.
pub fn create_file(dir: &str, name: &str) -> Result<PathBuf, String> {
    let base = PathBuf::from(dir);
    if !base.is_dir() {
        return Err(format!("不是有效文件夹: {}", dir));
    }
    let clean = valid_filename(name)?;
    let target = base.join(&clean);
    if target.exists() {
        return Err(format!("文件已存在: {}", clean));
    }
    let title = Path::new(&clean)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "新笔记".to_string());
    std::fs::write(&target, format!("# {}\n\n", title)).map_err(|e| format!("创建失败: {}", e))?;
    Ok(target)
}

/// Rename a file inside the same directory.
pub fn rename_file(old_path: &str, new_name: &str) -> Result<PathBuf, String> {
    let src = PathBuf::from(old_path);
    if !src.is_file() {
        return Err("原文件不存在".into());
    }
    let parent = src.parent().ok_or_else(|| "无法获取父目录".to_string())?;
    let clean = valid_filename(new_name)?;
    let dst = parent.join(&clean);
    if dst.exists() && dst != src {
        return Err(format!("目标文件已存在: {}", clean));
    }
    std::fs::rename(&src, &dst).map_err(|e| format!("重命名失败: {}", e))?;
    Ok(dst)
}

/// Delete a markdown file.
pub fn delete_file(path: &str) -> Result<(), String> {
    let target = PathBuf::from(path);
    if !target.is_file() {
        return Err("文件不存在".into());
    }
    if !is_markdown(&target) {
        return Err("仅允许删除 Markdown/文本笔记文件".into());
    }
    std::fs::remove_file(&target).map_err(|e| format!("删除失败: {}", e))
}

/// Resolve or create a `[[WikiLink]]` target inside `root` (or `doc_dir`).
pub fn resolve_wikilink(root: &str, doc_dir: &Path, target: &str) -> Result<PathBuf, String> {
    let clean_target = target
        .split('|')
        .next()
        .unwrap_or(target)
        .split('#')
        .next()
        .unwrap_or(target)
        .trim();
    if clean_target.is_empty() {
        return Err("链接目标为空".into());
    }
    let want_stem = clean_target
        .strip_suffix(".md")
        .or_else(|| clean_target.strip_suffix(".markdown"))
        .unwrap_or(clean_target)
        .to_lowercase();
    let search_root = if !root.trim().is_empty() && Path::new(root).is_dir() {
        PathBuf::from(root)
    } else {
        doc_dir.to_path_buf()
    };
    let candidates = find(&search_root.display().to_string(), &want_stem, 200);
    for entry in &candidates {
        let p = Path::new(&entry.path);
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        if stem == want_stem {
            return Ok(p.to_path_buf());
        }
    }
    // Not found: create it in doc_dir (or search_root)
    create_file(&doc_dir.display().to_string(), clean_target)
        .or_else(|_| create_file(&search_root.display().to_string(), clean_target))
}

/// Scan `assets/` inside `doc_dir` and remove images not referenced by any markdown file in `doc_dir`.
pub fn clean_unused_assets(doc_dir: &Path) -> Result<Vec<String>, String> {
    let assets_dir = doc_dir.join("assets");
    if !assets_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut all_md = String::new();
    if let Ok(reader) = std::fs::read_dir(doc_dir) {
        for item in reader.flatten() {
            let p = item.path();
            if p.is_file() && is_markdown(&p) {
                if let Ok(text) = std::fs::read_to_string(&p) {
                    all_md.push_str(&text);
                    all_md.push('\n');
                }
            }
        }
    }
    let mut removed = Vec::new();
    let reader = std::fs::read_dir(&assets_dir).map_err(|e| format!("读取 assets 失败: {}", e))?;
    for item in reader.flatten() {
        let p = item.path();
        if !p.is_file() {
            continue;
        }
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if !all_md.contains(&name) {
            if std::fs::remove_file(&p).is_ok() {
                removed.push(name);
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("mdrs-files-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("a.md"), "# a").unwrap();
        std::fs::write(base.join("skip.txtx"), "x").unwrap();
        std::fs::write(base.join("sub").join("b.md"), "# b").unwrap();
        std::fs::write(base.join("sub").join("note.txt"), "t").unwrap();
        std::fs::write(base.join(".hidden.md"), "h").unwrap();
        base
    }

    #[test]
    fn lists_dirs_and_markdown_only() {
        let base = temp_dir("list");
        let (dirs, files) = list_dir(&base.display().to_string()).unwrap();
        assert_eq!(dirs.len(), 1);
        assert_eq!(dirs[0].name, "sub");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "a.md");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn find_is_recursive_and_filters_hidden() {
        let base = temp_dir("find");
        let hits = find(&base.display().to_string(), "b.md", 50);
        assert_eq!(hits.len(), 1, "{:?}", hits.iter().map(|e| &e.path).collect::<Vec<_>>());
        assert!(hits[0].path.ends_with("b.md"));
        let all = find(&base.display().to_string(), "", 50);
        assert!(all.iter().all(|e| !e.name.starts_with('.')));
        assert!(all.len() >= 2);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_folder_is_an_error() {
        assert!(list_dir("Z:\\definitely-not-here").is_err());
    }

    #[test]
    fn create_rename_and_delete_markdown_file() {
        let base = temp_dir("crud");
        let base_str = base.display().to_string();
        let created = create_file(&base_str, "new_note").unwrap();
        assert!(created.ends_with("new_note.md"));
        assert!(created.is_file());
        // Path traversal is rejected
        assert!(create_file(&base_str, "../evil.md").is_err());
        let renamed = rename_file(&created.display().to_string(), "renamed.md").unwrap();
        assert!(renamed.ends_with("renamed.md"));
        assert!(!created.exists());
        delete_file(&renamed.display().to_string()).unwrap();
        assert!(!renamed.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
