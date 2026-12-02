//! Folder browsing and markdown discovery for the sidebar.
//!
//! Notes are plain files in real folders, so the app only needs a directory
//! listing and a bounded recursive search. Nothing here writes; opening and
//! saving still go through the engine.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

const MD_EXT: [&str; 4] = ["md", "markdown", "mdown", "txt"];
// Hidden entries are skipped separately (see `list_dir`/`find`), so this list
// only names the visible directories worth ignoring.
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

/// Concatenate every markdown file under `dir` (bounded depth) so a picture
/// referenced from a note in a sub-folder still counts as used.
fn collect_referencing_text(dir: &Path, depth: usize, out: &mut String) {
    if depth > 8 {
        return;
    }
    let reader = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return,
    };
    for item in reader.flatten() {
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = item.path();
        let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            if name == "assets" || SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            collect_referencing_text(&path, depth + 1, out);
        } else if is_markdown(&path) {
            if let Ok(text) = std::fs::read_to_string(&path) {
                out.push_str(&text);
                out.push('\n');
            }
        }
    }
}

/// Scan `assets/` inside `doc_dir` and move images that no markdown file under
/// `doc_dir` references into `assets/.trash/`.
///
/// This used to delete them outright, and it only looked at the top level, so a
/// note in `sub/` lost its pictures. Moving (not deleting) keeps the operation
/// undoable in the file manager even though Markdown has no undo for it.
pub fn clean_unused_assets(doc_dir: &Path) -> Result<Vec<String>, String> {
    let assets_dir = doc_dir.join("assets");
    if !assets_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut all_md = String::new();
    collect_referencing_text(doc_dir, 0, &mut all_md);

    let trash = assets_dir.join(".trash");
    let stamp = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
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
        if all_md.contains(&name) {
            continue;
        }
        std::fs::create_dir_all(&trash).map_err(|e| format!("无法创建回收目录: {}", e))?;
        let mut dest = trash.join(format!("{}-{}", stamp, name));
        let mut seq = 1usize;
        while dest.exists() {
            dest = trash.join(format!("{}-{}-{}", stamp, seq, name));
            seq += 1;
        }
        let moved = std::fs::rename(&p, &dest).is_ok()
            || (std::fs::copy(&p, &dest).is_ok() && std::fs::remove_file(&p).is_ok());
        if moved {
            removed.push(name);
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
// ----- create / rename / delete (desktop file tree) -----

fn valid_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("名称不能为空".into());
    }
    if n == "." || n == ".." || n.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '\0']) {
        return Err("名称里不能带非法字符或路径分隔符".into());
    }
    Ok(())
}

/// Create an empty markdown file or a folder inside the given directory.
pub fn create(dir: &str, name: &str, is_dir: bool) -> Result<String, String> {
    valid_name(name)?;
    let base = PathBuf::from(dir);
    if !base.is_dir() {
        return Err(format!("不是文件夹: {}", dir));
    }
    let mut target = base.join(name.trim());
    if !is_dir && target.extension().is_none() {
        target.set_extension("md");
    }
    if target.exists() {
        return Err(format!("已存在: {}", target.display()));
    }
    if is_dir {
        std::fs::create_dir(&target).map_err(|e| e.to_string())?;
    } else {
        std::fs::write(&target, "").map_err(|e| e.to_string())?;
    }
    Ok(target.display().to_string())
}

/// Rename in place; returns the new path.
pub fn rename(path: &str, name: &str) -> Result<String, String> {
    valid_name(name)?;
    let src = PathBuf::from(path);
    if !src.exists() {
        return Err(format!("不存在: {}", path));
    }
    let parent = src.parent().ok_or_else(|| "无法确定父目录".to_string())?;
    let mut target = parent.join(name.trim());
    if !target.exists() && src.extension().is_some() && target.extension().is_none() {
        if let Some(ext) = src.extension() {
            target.set_extension(ext);
        }
    }
    if target.exists() && target != src {
        return Err(format!("已存在: {}", target.display()));
    }
    std::fs::rename(&src, &target).map_err(|e| e.to_string())?;
    Ok(target.display().to_string())
}

fn trash_root() -> PathBuf {
    let mut root = crate::history::root();
    root.pop();
    root.push("trash");
    root
}

/// Move to the app trash instead of unlinking, so a mis-click is recoverable.
pub fn delete(path: &str) -> Result<String, String> {
    let src = PathBuf::from(path);
    if !src.exists() {
        return Err(format!("不存在: {}", path));
    }
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "item".into());
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let trash = trash_root();
    std::fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
    let mut target = trash.join(format!("{}-{}", stamp, name));
    let mut seq = 1usize;
    while target.exists() {
        target = trash.join(format!("{}-{}-{}", stamp, seq, name));
        seq += 1;
    }
    if std::fs::rename(&src, &target).is_err() {
        // different volume: copy then remove
        if src.is_dir() {
            copy_dir(&src, &target).map_err(|e| e.to_string())?;
            std::fs::remove_dir_all(&src).map_err(|e| e.to_string())?;
        } else {
            std::fs::copy(&src, &target).map_err(|e| e.to_string())?;
            std::fs::remove_file(&src).map_err(|e| e.to_string())?;
        }
    }
    Ok(target.display().to_string())
}

#[cfg(test)]
mod ops_tests {
    use super::*;

    #[test]
    fn create_rename_and_trash() {
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("dianmo-ops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("DIANMO_HOME", &home);

        let dir = home.join("notes");
        std::fs::create_dir_all(&dir).unwrap();
        let dirs = dir.display().to_string();

        let made = create(&dirs, "test-note", false).unwrap();
        assert!(made.ends_with("test-note.md"));
        assert!(std::path::Path::new(&made).exists());

        let renamed = rename(&made, "renamed").unwrap();
        assert!(renamed.ends_with("renamed.md"));
        assert!(!std::path::Path::new(&made).exists());

        let trashed = delete(&renamed).unwrap();
        assert!(!std::path::Path::new(&renamed).exists());
        assert!(std::path::Path::new(&trashed).exists());

        assert!(create(&dirs, "../escape", false).is_err());

        // Same-second trash collision disambiguation and directory deletion
        let f1 = create(&dirs, "dup", false).unwrap();
        let t1 = delete(&f1).unwrap();
        let f2 = create(&dirs, "dup", false).unwrap();
        let t2 = delete(&f2).unwrap();
        assert_ne!(t1, t2);
        assert!(std::path::Path::new(&t1).exists());
        assert!(std::path::Path::new(&t2).exists());

        let sub = create(&dirs, "sub-folder", true).unwrap();
        let inside = create(&sub, "inner", false).unwrap();
        assert!(std::path::Path::new(&inside).exists());
        let sub_trash = delete(&sub).unwrap();
        assert!(!std::path::Path::new(&sub).exists());
        assert!(std::path::Path::new(&sub_trash).is_dir());

        let _ = std::fs::remove_dir_all(&home);
        std::env::remove_var("DIANMO_HOME");
    }
}
/// Move (or rename across folders) one file/dir into the given directory.
pub fn move_to(path: &str, dir: &str) -> Result<String, String> {
    let src = PathBuf::from(path);
    if !src.exists() {
        return Err(format!("不存在: {}", path));
    }
    let dest_dir = PathBuf::from(dir);
    if !dest_dir.is_dir() {
        return Err(format!("不是文件夹: {}", dir));
    }
    // refuse to drop a folder into itself or its own subtree
    let src_canon = std::fs::canonicalize(&src).unwrap_or_else(|_| src.clone());
    let dest_canon = std::fs::canonicalize(&dest_dir).unwrap_or_else(|_| dest_dir.clone());
    if dest_canon.starts_with(&src_canon) {
        return Err("不能移动到自身或其子目录".into());
    }
    let name = src
        .file_name()
        .ok_or_else(|| "无法确定名称".to_string())?
        .to_string_lossy()
        .to_string();
    // Same folder is a no-op, not a collision: check it before the exists() test
    // so "move into the folder it already lives in" stops reporting an error.
    if src.parent() == Some(dest_dir.as_path()) {
        return Ok(src.display().to_string());
    }
    let target = dest_dir.join(&name);
    if target.exists() {
        return Err(format!("目标已存在: {}", target.display()));
    }
    if std::fs::rename(&src, &target).is_err() {
        if src.is_dir() {
            copy_dir(&src, &target).map_err(|e| e.to_string())?;
            std::fs::remove_dir_all(&src).map_err(|e| e.to_string())?;
        } else {
            std::fs::copy(&src, &target).map_err(|e| e.to_string())?;
            std::fs::remove_file(&src).map_err(|e| e.to_string())?;
        }
    }
    Ok(target.display().to_string())
}

/// One trashed item: where it lives now, its original-looking name, when.
#[derive(serde::Serialize)]
pub struct TrashItem {
    pub path: String,
    pub name: String,
    pub time: u64,
    pub is_dir: bool,
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)?.flatten() {
        let src = entry.path();
        let dst = to.join(entry.file_name());
        if src.is_dir() {
            copy_dir(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

pub fn list_trash() -> Vec<TrashItem> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(trash_root()) {
        for entry in rd.flatten() {
            let path = entry.path();
            // file_name keeps the extension; the prefix is the delete timestamp
            let full = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let (stamp, name) = match full.split_once('-') {
                Some((t, n)) => (t.parse::<u64>().unwrap_or(0), n.to_string()),
                None => (0, full.to_string()),
            };
            let is_dir = path.is_dir();
            out.push(TrashItem {
                path: path.display().to_string(),
                name: if is_dir { format!("{}/", name) } else { name },
                time: stamp,
                is_dir,
            });
        }
    }
    out.sort_by(|a, b| b.time.cmp(&a.time));
    out
}

/// Restore a trashed item into the given directory.
pub fn restore(path: &str, dir: &str) -> Result<String, String> {
    let src = PathBuf::from(path);
    if !src.exists() {
        return Err(format!("回收站里没有: {}", path));
    }
    let trash_canon = std::fs::canonicalize(trash_root()).map_err(|_| "回收站不存在".to_string())?;
    let src_canon = std::fs::canonicalize(&src).map_err(|e| format!("无法访问回收站条目: {}", e))?;
    if src_canon == trash_canon || !src_canon.starts_with(&trash_canon) {
        return Err("只能恢复回收站中的项目".into());
    }
    let full = src.file_name().and_then(|s| s.to_str()).unwrap_or("item");
    let name = full.split_once('-').map(|(_, n)| n).unwrap_or(full);
    valid_name(name)?;
    let dest = PathBuf::from(dir).join(name);
    if dest.exists() {
        return Err(format!("目标已存在: {}", dest.display()));
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    if std::fs::rename(&src, &dest).is_err() {
        // the trash lives on the system drive; notes may not: copy then remove
        if src.is_dir() {
            copy_dir(&src, &dest).map_err(|e| e.to_string())?;
            std::fs::remove_dir_all(&src).map_err(|e| e.to_string())?;
        } else {
            std::fs::copy(&src, &dest).map_err(|e| e.to_string())?;
            std::fs::remove_file(&src).map_err(|e| e.to_string())?;
        }
    }
    Ok(dest.display().to_string())
}


// ----- whole-library text search -----

/// One match inside a file, shaped for the result list.
#[derive(Serialize)]
pub struct LibraryHit {
    pub line: usize,
    pub col: usize,
    /// The line around the match, already windowed by the engine.
    pub text: String,
    pub before: String,
    pub matched: String,
    pub after: String,
}

/// Every hit in one file.
#[derive(Serialize)]
pub struct LibraryFile {
    pub path: String,
    pub name: String,
    pub hits: Vec<LibraryHit>,
    /// Hits found (capped at `per_file + 1` once the list is cut), used to rank.
    pub total: usize,
    pub truncated: bool,
}

/// Search every markdown file under `root` for `q`.
///
/// The matching itself is [`mdcore::search::search`], so a library-wide hit
/// and an in-document hit agree on what "whole word" or a regex means. Hidden
/// folders, the app's own trash and the attachment folder are skipped: a
/// search that walks `assets/` would report binary noise and take forever.
pub fn search_tree(
    root: &str,
    q: &str,
    opts: mdcore::search::Options,
    max_files: usize,
    per_file: usize,
) -> Result<Vec<LibraryFile>, String> {
    let base = PathBuf::from(root);
    if !base.is_dir() {
        return Err(format!("不是文件夹: {}", root));
    }
    if q.trim().is_empty() {
        return Ok(Vec::new());
    }
    let max_files = if max_files == 0 { 200 } else { max_files.min(2000) };
    let per_file = if per_file == 0 { 5 } else { per_file.min(200) };

    let mut out: Vec<LibraryFile> = Vec::new();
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
                if name == "assets" || SKIP_DIRS.contains(&name.as_str()) {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if !is_markdown(&path) {
                continue;
            }
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(_) => continue,   // unreadable or not UTF-8: skip, do not fail the sweep
            };
            // one extra hit tells us whether the file had more than we show
            let hits = mdcore::search::search(&text, q, &opts, per_file + 1)?;
            if hits.is_empty() {
                continue;
            }
            let truncated = hits.len() > per_file;
            let total = hits.len();
            let hits: Vec<LibraryHit> = hits
                .into_iter()
                .take(per_file)
                .map(|h| LibraryHit {
                    line: h.line,
                    col: h.col,
                    text: h.preview,
                    before: h.before,
                    matched: h.matched,
                    after: h.after,
                })
                .collect();
            out.push(LibraryFile {
                path: path.display().to_string(),
                name,
                hits,
                total,
                truncated,
            });
        }
    }

    // most hits first; the path breaks ties so the list is stable
    out.sort_by(|a, b| b.total.cmp(&a.total).then_with(|| a.path.cmp(&b.path)));
    out.truncate(max_files);
    Ok(out)
}

#[cfg(test)]
mod library_tests {
    use super::*;
    use mdcore::search::Options;

    fn lit() -> Options {
        Options { case_sensitive: false, whole_word: false, regex: false }
    }

    /// A small tree with a sub-folder, a hidden folder and an assets folder.
    fn corpus(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("mdrs-lib-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::create_dir_all(base.join(".hidden")).unwrap();
        std::fs::create_dir_all(base.join("assets")).unwrap();
        std::fs::write(base.join("a.md"), "# Alpha\n\nneedle once\n").unwrap();
        std::fs::write(base.join("sub").join("b.md"), "needle twice\nneedle again\n").unwrap();
        std::fs::write(base.join("sub").join("c.md"), "Needle in caps\n").unwrap();
        std::fs::write(base.join("notes.txt"), "needle in text\n").unwrap();
        std::fs::write(base.join("other.md"), "nothing here\n").unwrap();
        std::fs::write(base.join(".hidden").join("h.md"), "needle hidden\n").unwrap();
        std::fs::write(base.join("assets").join("x.md"), "needle asset\n").unwrap();
        base
    }

    #[test]
    fn finds_across_files_and_ranks_by_hit_count() {
        let base = corpus("rank");
        let found = search_tree(&base.display().to_string(), "needle", lit(), 200, 5).unwrap();
        // most hits first, then by path (c.md lives in sub/, so it sorts last)
        let names: Vec<&str> = found.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["b.md", "a.md", "notes.txt", "c.md"], "{:?}", names);
        assert_eq!(found[0].hits.len(), 2);
        assert_eq!(found[0].hits[0].line, 0);
        assert_eq!(found[0].hits[0].matched, "needle");
        // case-insensitive by default: "Needle" in sub/c.md is a hit
        assert!(found.iter().any(|f| f.name == "c.md"));
        // the hidden folder and assets/ are never searched
        assert!(found.iter().all(|f| !f.path.contains(".hidden")));
        assert!(found.iter().all(|f| !f.path.contains("assets")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn honours_case_word_and_regex_modes() {
        let base = corpus("modes");
        let root = base.display().to_string();

        let cased = Options { case_sensitive: true, ..lit() };
        let found = search_tree(&root, "needle", cased, 200, 5).unwrap();
        assert!(found.iter().all(|f| f.name != "c.md"), "Needle must not match when case matters");

        // whole word: "need" is inside "needle" and must not match
        let word = Options { whole_word: true, ..lit() };
        assert!(search_tree(&root, "need", word, 200, 5).unwrap().is_empty());
        let word_needle = Options { whole_word: true, ..lit() };
        assert_eq!(search_tree(&root, "needle", word_needle, 200, 5).unwrap().len(), 4);

        // regex: alternation across the same files
        let re = Options { regex: true, ..lit() };
        let found = search_tree(&root, "needle (once|twice)", re, 200, 5).unwrap();
        assert_eq!(found.len(), 2, "{:?}", found.iter().map(|f| &f.name).collect::<Vec<_>>());

        // a broken pattern is reported, not silently empty
        assert!(search_tree(&root, "needle (", re, 200, 5).is_err());
        // an empty query is not a search of everything
        assert!(search_tree(&root, "   ", lit(), 200, 5).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn caps_hits_per_file_and_files_in_total() {
        let base = std::env::temp_dir().join(format!("mdrs-lib-caps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let mut many = String::new();
        for i in 0..20 {
            many.push_str(&format!("hit {}\n", i));
        }
        std::fs::write(base.join("many.md"), &many).unwrap();
        std::fs::write(base.join("one.md"), "hit\n").unwrap();

        let found = search_tree(&base.display().to_string(), "hit", lit(), 200, 5).unwrap();
        assert_eq!(found[0].name, "many.md");
        assert_eq!(found[0].hits.len(), 5, "only 5 hits are sent");
        assert!(found[0].truncated, "and the list says it was cut");
        assert_eq!(found[1].hits.len(), 1);
        assert!(!found[1].truncated);

        let one = search_tree(&base.display().to_string(), "hit", lit(), 1, 5).unwrap();
        assert_eq!(one.len(), 1, "limit caps the number of files");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn stays_under_half_a_second_on_a_ten_thousand_line_corpus() {
        let base = std::env::temp_dir().join(format!("mdrs-lib-perf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        for f in 0..10 {
            let mut text = String::with_capacity(64 * 1024);
            for line in 0..1000 {
                text.push_str(&format!("第 {} 行，普通的一段中文内容，没有关键词。\n", line));
            }
            text.push_str("最后一行 needle 命中\n");
            std::fs::write(base.join(format!("doc-{}.md", f)), text).unwrap();
        }

        let started = std::time::Instant::now();
        let found = search_tree(&base.display().to_string(), "needle", lit(), 200, 5).unwrap();
        let elapsed = started.elapsed();
        assert_eq!(found.len(), 10);
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "10k lines took {:?}",
            elapsed
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Seconds since the Unix epoch, or 0 if the clock is before it.
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Age the trash out: delete every entry whose mtime is older than
/// `keep_days` days. `0` means "keep everything" (the user empties it).
///
/// mtime is what the file system reports for the trashed entry. A rename keeps
/// it, so for a file that *is* the moment it was deleted; a folder's mtime
/// moves with its contents, which is close enough for a retention rule and
/// never surprises the user by deleting something they just touched.
pub fn purge_trash(keep_days: u32) -> usize {
    purge_trash_at(keep_days, now_secs())
}

/// The testable core of [`purge_trash`]: "now" is a parameter so a test can
/// age a file without writing timestamps into the file system.
fn purge_trash_at(keep_days: u32, now: u64) -> usize {
    if keep_days == 0 {
        return 0;
    }
    let cutoff = now.saturating_sub(u64::from(keep_days).saturating_mul(86_400));
    let mut removed = 0;
    if let Ok(rd) = std::fs::read_dir(trash_root()) {
        for entry in rd.flatten() {
            let path = entry.path();
            let stamp = entry
                .metadata()
                .or_else(|_| std::fs::metadata(&path))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            // A stamp of 0 means "unknown", which must never be read as
            // "ancient": leave it for the user to clear.
            if stamp == 0 || stamp >= cutoff {
                continue;
            }
            let ok = if path.is_dir() {
                std::fs::remove_dir_all(&path).is_ok()
            } else {
                std::fs::remove_file(&path).is_ok()
            };
            if ok {
                removed += 1;
            }
        }
    }
    removed
}

#[cfg(test)]
mod purge_tests {
    use super::*;

    #[test]
    fn purge_trash_drops_only_items_past_the_retention_window() {
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-purge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let trash = home.join("trash");
        std::fs::create_dir_all(&trash).unwrap();
        std::env::set_var("DIANMO_HOME", &home);

        std::fs::write(trash.join("1000-old.md"), "old").unwrap();
        std::fs::write(trash.join("1001-fresh.md"), "fresh").unwrap();

        // freshly written entries are younger than the window
        assert_eq!(purge_trash(7), 0);
        assert_eq!(std::fs::read_dir(&trash).unwrap().count(), 2);

        // 0 = never clean up
        assert_eq!(purge_trash_at(0, now_secs() + 9_000 * 86_400), 0);
        assert_eq!(std::fs::read_dir(&trash).unwrap().count(), 2);

        // eight days later both are past a 7-day window
        assert_eq!(purge_trash_at(7, now_secs() + 8 * 86_400), 2);
        assert_eq!(std::fs::read_dir(&trash).unwrap().count(), 0);

        // a clock that cannot resolve the window must not sweep everything:
        // the cutoff saturates at 0 and every real entry stays above it
        std::fs::write(trash.join("1002-again.md"), "again").unwrap();
        assert_eq!(purge_trash_at(30, 0), 0);
        assert_eq!(std::fs::read_dir(&trash).unwrap().count(), 1);

        std::env::remove_var("DIANMO_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }
}

/// Permanently delete everything in the trash; returns how many items went.
pub fn empty_trash() -> usize {
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(trash_root()) {
        for entry in rd.flatten() {
            let path = entry.path();
            let ok = if path.is_dir() {
                std::fs::remove_dir_all(&path).is_ok()
            } else {
                std::fs::remove_file(&path).is_ok()
            };
            if ok {
                n += 1;
            }
        }
    }
    n
}

#[cfg(test)]
mod asset_tests {
    use super::*;

    #[test]
    fn clean_keeps_assets_referenced_from_a_sub_folder() {
        let base = std::env::temp_dir().join(format!("mdrs-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let assets = base.join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(assets.join("used.png"), b"used").unwrap();
        std::fs::write(assets.join("orphan.png"), b"orphan").unwrap();
        std::fs::write(base.join("sub").join("deep.md"), "![](assets/used.png)\n").unwrap();

        let removed = clean_unused_assets(&base).unwrap();
        assert_eq!(removed, vec!["orphan.png".to_string()]);
        assert!(assets.join("used.png").is_file(), "referenced asset must survive");
        assert!(!assets.join("orphan.png").exists(), "orphan is moved out");
        assert_eq!(
            std::fs::read_dir(assets.join(".trash")).unwrap().count(),
            1,
            "and it is still recoverable"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn restore_rejects_paths_outside_trash() {
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-restore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("trash")).unwrap();
        std::env::set_var("DIANMO_HOME", &home);

        let outside = home.join("outside.md");
        std::fs::write(&outside, "secret").unwrap();
        assert!(restore(&outside.display().to_string(), &home.display().to_string()).is_err());

        let _ = std::fs::remove_dir_all(&home);
        std::env::remove_var("DIANMO_HOME");
    }
}
