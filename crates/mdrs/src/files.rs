//! Folder browsing and markdown discovery for the sidebar.
//!
//! Notes are plain files in real folders, so the app only needs a directory
//! listing and a bounded recursive search. Nothing here writes; opening and
//! saving still go through the engine.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;

const MD_EXT: [&str; 4] = ["md", "markdown", "mdown", "txt"];
const IMG_EXT: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp"];
pub const ATTACHMENT_DIR_NAMES: [&str; 7] = [
    "assets",
    "attachment",
    "attachments",
    "images",
    "img",
    "media",
    "attchment",
];
// Hidden entries are skipped separately (see `list_dir`/`find`), so this list
// only names the visible directories worth ignoring.
const SKIP_DIRS: [&str; 6] = ["node_modules", "target", ".git", ".trash", "vendor", "dist"];
const MAX_ENTRIES: usize = 5000;

/// Format a filesystem path cleanly for display/JSON without Windows `\\?\` verbatim prefixes.
pub fn clean_display_path(p: &Path) -> String {
    let s = p.display().to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", rest)
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        s
    }
}

fn is_attachment_dir_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ATTACHMENT_DIR_NAMES.contains(&lower.as_str())
}

/// Decode `%XX` UTF-8 sequences without altering `+`, so URL-encoded Chinese
/// or space-containing asset filenames still match on-disk filenames.
fn percent_decode_str(raw: &str) -> String {
    if !raw.contains('%') {
        return raw.to_string();
    }
    let mut bytes = Vec::with_capacity(raw.len());
    let b = raw.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(hex) = std::str::from_utf8(&b[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    bytes.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        bytes.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_image: bool,
}

pub(crate) fn is_markdown(p: &Path) -> bool {
    match p.extension() {
        Some(ext) => MD_EXT.contains(&ext.to_string_lossy().to_lowercase().as_str()),
        None => false,
    }
}

pub fn is_image(p: &Path) -> bool {
    match p.extension() {
        Some(ext) => IMG_EXT.contains(&ext.to_string_lossy().to_lowercase().as_str()),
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
        is_image: !is_dir && is_image(path),
    }
}

/// Directories and markdown files directly inside one folder.
pub fn list_dir(dir: &str) -> Result<(Vec<Entry>, Vec<Entry>), String> {
    list_dir_with_images(dir, false)
}

/// Directories and markdown files (plus image assets when `include_images` is true)
/// directly inside one folder.
pub fn list_dir_with_images(dir: &str, include_images: bool) -> Result<(Vec<Entry>, Vec<Entry>), String> {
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
        } else if is_markdown(&path) || (include_images && is_image(&path)) {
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
    let same_target = dst == src
        || (dst.exists()
            && std::fs::canonicalize(&dst).ok().as_ref()
                == std::fs::canonicalize(&src).ok().as_ref());
    if dst.exists() && !same_target {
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

fn find_wikilink_by_stem(dir: &Path, want_stem: &str, depth: usize, seen: &mut usize) -> Option<PathBuf> {
    if depth > 12 || *seen >= 20_000 {
        return None;
    }
    let rd = std::fs::read_dir(dir).ok()?;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            if is_attachment_dir_name(&name) || SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            if let Some(hit) = find_wikilink_by_stem(&path, want_stem, depth + 1, seen) {
                return Some(hit);
            }
        } else if is_markdown(&path) {
            *seen += 1;
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if stem == want_stem {
                return Some(path);
            }
        }
    }
    None
}

fn direct_wikilink_candidate(base: &Path, clean_target: &str) -> Option<PathBuf> {
    let norm = clean_target.replace('\\', "/");
    let rel_raw = norm.trim_start_matches('/');
    let mut candidate = base.to_path_buf();
    let segs: Vec<&str> = rel_raw.split('/').collect();
    if segs.is_empty() {
        return None;
    }
    for (idx, seg) in segs.iter().enumerate() {
        let is_last = idx + 1 == segs.len();
        if *seg == "." || *seg == ".." || seg.trim().is_empty() {
            return None;
        }
        let clean = if is_last {
            valid_filename(seg).ok()?
        } else {
            sanitize_dir_name(seg).ok()?
        };
        candidate.push(clean);
    }
    Some(candidate)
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
    let search_root = if !root.trim().is_empty() && Path::new(root).is_dir() {
        PathBuf::from(root)
    } else {
        doc_dir.to_path_buf()
    };
    if clean_target.contains('/') || clean_target.contains('\\') {
        for base in [doc_dir, search_root.as_path()] {
            if let Some(p) = direct_wikilink_candidate(base, clean_target) {
                if p.is_file() {
                    return Ok(p);
                }
            }
        }
        let create_base = if search_root.is_dir() { &search_root } else { doc_dir };
        let rel_path = direct_wikilink_candidate(create_base, clean_target)
            .ok_or_else(|| format!("链接路径不合法: {}", clean_target))?;
        if rel_path.is_file() {
            return Ok(rel_path);
        }
        if let Some(parent) = rel_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("无法创建目录: {}", e))?;
        }
        std::fs::write(&rel_path, "").map_err(|e| format!("无法创建笔记: {}", e))?;
        return Ok(rel_path);
    }

    if let Some(direct) = direct_wikilink_candidate(doc_dir, clean_target) {
        if direct.is_file() {
            return Ok(direct);
        }
    }
    let want_stem = clean_target
        .strip_suffix(".md")
        .or_else(|| clean_target.strip_suffix(".markdown"))
        .unwrap_or(clean_target)
        .to_lowercase();
    let mut seen = 0usize;
    if let Some(hit) = find_wikilink_by_stem(&search_root, &want_stem, 0, &mut seen) {
        return Ok(hit);
    }
    // Not found: create it in doc_dir (or search_root).
    let base_dir = if doc_dir.is_dir() { doc_dir } else { search_root.as_path() };
    create_file(&base_dir.display().to_string(), clean_target)
}

#[derive(Debug, Serialize)]
pub struct CleanResult {
    pub removed: Vec<String>,
    pub scanned_dirs: Vec<String>,
    pub notes_root: String,
    pub trash_dir: String,
    pub permanently_deleted: bool,
}

#[derive(Default)]
pub struct CleanOptions<'a> {
    pub notes_root_hint: Option<&'a Path>,
    pub attachment_dirs: Option<&'a [String]>,
    pub trash_dir: Option<&'a str>,
    pub permanent_delete: bool,
    pub extra_md_texts: &'a [&'a str],
}

#[derive(Debug, Clone, Serialize)]
pub struct ImageRef {
    pub path: String,
    pub name: String,
    pub line: usize,
    pub preview: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BacklinkRef {
    pub path: String,
    pub name: String,
    pub line: usize,
    pub preview: String,
    pub kind: String,
}

fn sanitize_dir_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_matches(|c| c == '/' || c == '\\');
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.chars().any(|c| {
            matches!(
                c,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
            ) || c.is_control()
        })
    {
        return Err(format!("目录名称不合法: {}", raw.trim()));
    }
    Ok(trimmed.to_string())
}

fn matches_dir_list(name: &str, dirs: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    dirs.iter().any(|d| d.to_ascii_lowercase() == lower)
}

fn matches_opt_dir(name: &str, target: Option<&str>) -> bool {
    target.is_some_and(|t| name.eq_ignore_ascii_case(t))
}

/// Concatenate every markdown file under `dir` (bounded depth) so a picture
/// referenced from a note in a sub-folder still counts as used.
fn collect_referencing_text(
    dir: &Path,
    depth: usize,
    att_dirs: &[String],
    skip_default_att: bool,
    skip_extra: Option<&str>,
    out: &mut String,
    file_count: &mut usize,
) -> Result<(), String> {
    if depth > 8 {
        return Err("笔记目录层级过深，为防止误删已中止清理".to_string());
    }
    let reader = std::fs::read_dir(dir)
        .map_err(|e| format!("读取笔记目录失败 ({}): {}", dir.display(), e))?;
    for item in reader.flatten() {
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = item.path();
        let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            if (skip_default_att && is_attachment_dir_name(&name))
                || matches_dir_list(&name, att_dirs)
                || matches_opt_dir(&name, skip_extra)
                || SKIP_DIRS.contains(&name.as_str())
            {
                continue;
            }
            collect_referencing_text(
                &path,
                depth + 1,
                att_dirs,
                skip_default_att,
                skip_extra,
                out,
                file_count,
            )?;
        } else if is_markdown(&path) {
            *file_count += 1;
            if *file_count > 10_000 {
                return Err("笔记数量过多（超过 10000 篇），为防止误删已中止清理".to_string());
            }
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("读取笔记失败 ({}): {}", path.display(), e))?;
            out.push_str(&text);
            out.push('\n');
        }
    }
    Ok(())
}

fn find_attachment_dirs(
    root: &Path,
    depth: usize,
    att_dirs: &[String],
    skip_extra: Option<&str>,
    out: &mut Vec<PathBuf>,
) {
    if depth > 8 || out.len() >= 512 {
        return;
    }
    let reader = match std::fs::read_dir(root) {
        Ok(r) => r,
        Err(_) => return,
    };
    for item in reader.flatten() {
        let name = item.file_name().to_string_lossy().to_string();
        let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if !is_dir || matches_opt_dir(&name, skip_extra) || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        let path = item.path();
        if matches_dir_list(&name, att_dirs) {
            out.push(path);
        } else if !name.starts_with('.') {
            find_attachment_dirs(&path, depth + 1, att_dirs, skip_extra, out);
        }
    }
}

fn is_standalone_attachment_dir(
    dir: &Path,
    found_subdirs: &[PathBuf],
    att_dirs: &[String],
) -> bool {
    if !found_subdirs.is_empty() {
        return false;
    }
    let Ok(reader) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut has_image = false;
    for item in reader.flatten() {
        let p = item.path();
        if p.is_file() {
            if is_markdown(&p) {
                return false;
            }
            if is_image(&p) {
                has_image = true;
            }
        }
    }
    if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
        if is_attachment_dir_name(name) || matches_dir_list(name, att_dirs) {
            return true;
        }
    }
    has_image
}

/// Scan `target_dir` with custom attachment subfolder names and trash behavior.
/// When `opts.trash_dir` is empty/None and `opts.permanent_delete` is true,
/// unreferenced images are permanently deleted instead of moved to a trash subfolder.
pub fn clean_unused_assets_with_options(
    target_dir: &Path,
    opts: CleanOptions<'_>,
) -> Result<CleanResult, String> {
    if !target_dir.is_dir() {
        return Err(format!("目标路径不存在或不是文件夹: {}", target_dir.display()));
    }
    if target_dir.parent().is_none() {
        return Err("不能直接清理磁盘根目录".to_string());
    }

    let att_dirs: Vec<String> = match opts.attachment_dirs {
        Some(list) => {
            let mut out = Vec::new();
            for raw in list {
                if raw.trim().is_empty() {
                    continue;
                }
                let clean = sanitize_dir_name(raw)?;
                if !matches_dir_list(&clean, &out) {
                    out.push(clean);
                }
            }
            out
        }
        None => ATTACHMENT_DIR_NAMES.iter().map(|s| s.to_string()).collect(),
    };

    let effective_trash: Option<String> = match opts.trash_dir.map(str::trim).filter(|s| !s.is_empty()) {
        Some(t) => Some(sanitize_dir_name(t)?),
        None => {
            if !opts.permanent_delete {
                return Err("未设置回收目录，需确认永久删除后才能继续清理".to_string());
            }
            None
        }
    };

    let mut sub_att_dirs = Vec::new();
    if !att_dirs.is_empty() {
        find_attachment_dirs(target_dir, 0, &att_dirs, effective_trash.as_deref(), &mut sub_att_dirs);
        sub_att_dirs.sort();
    }

    let canon_target = std::fs::canonicalize(target_dir).unwrap_or_else(|_| target_dir.to_path_buf());
    let valid_hint = opts
        .notes_root_hint
        .filter(|p| p.is_dir() && p.parent().is_some())
        .map(|p| {
            let canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            (p.to_path_buf(), canon)
        });
    let hint_contains_target = valid_hint
        .as_ref()
        .is_some_and(|(_, canon_hint)| canon_target.starts_with(canon_hint));

    let is_standalone = is_standalone_attachment_dir(target_dir, &sub_att_dirs, &att_dirs);
    if !is_standalone && att_dirs.is_empty() {
        return Err("请至少保留一个附件目录名称，或直接指定图片所在文件夹".to_string());
    }

    let (scan_dirs, effective_notes_root) = if is_standalone {
        let notes_root = if hint_contains_target {
            valid_hint.as_ref().unwrap().0.clone()
        } else if let Some(parent) = target_dir.parent().filter(|p| p.parent().is_some()) {
            parent.to_path_buf()
        } else if let Some((hint, _)) = valid_hint.as_ref() {
            hint.clone()
        } else {
            return Err("无法确定对应的笔记目录，请先打开笔记工作区或选择笔记根目录".to_string());
        };
        (vec![target_dir.to_path_buf()], notes_root)
    } else {
        let notes_root = if hint_contains_target {
            valid_hint.as_ref().unwrap().0.clone()
        } else {
            target_dir.to_path_buf()
        };
        (sub_att_dirs, notes_root)
    };

    if scan_dirs.is_empty() {
        return Ok(CleanResult {
            removed: Vec::new(),
            scanned_dirs: Vec::new(),
            notes_root: clean_display_path(&effective_notes_root),
            trash_dir: effective_trash.clone().unwrap_or_default(),
            permanently_deleted: effective_trash.is_none(),
        });
    }

    let mut all_md = String::new();
    let mut md_count = 0usize;
    collect_referencing_text(
        &effective_notes_root,
        0,
        &att_dirs,
        opts.attachment_dirs.is_none(),
        effective_trash.as_deref(),
        &mut all_md,
        &mut md_count,
    )?;
    for extra in opts.extra_md_texts {
        if !extra.is_empty() {
            md_count += 1;
            all_md.push_str(extra);
            all_md.push('\n');
        }
    }
    if is_standalone && md_count == 0 {
        return Err("未在对应笔记目录中找到任何 Markdown 笔记，为防止误删已中止清理".to_string());
    }

    let all_md_lower = all_md.to_lowercase();
    let all_md_decoded_lower = percent_decode_str(&all_md).to_lowercase();
    let stamp = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let single_dir = scan_dirs.len() == 1;
    let mut removed = Vec::new();

    for att_dir in &scan_dirs {
        let reader = std::fs::read_dir(att_dir)
            .map_err(|e| format!("读取附件目录失败 ({}): {}", att_dir.display(), e))?;
        let trash = effective_trash.as_ref().map(|t| att_dir.join(t));
        for item in reader.flatten() {
            let p = item.path();
            if !p.is_file() || !is_image(&p) {
                continue;
            }
            let name = item.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let name_lower = name.to_lowercase();
            if all_md_lower.contains(&name_lower) || all_md_decoded_lower.contains(&name_lower) {
                continue;
            }
            let acted = if let Some(ref trash_path) = trash {
                std::fs::create_dir_all(trash_path).map_err(|e| format!("无法创建回收目录: {}", e))?;
                let mut dest = trash_path.join(format!("{}-{}", stamp, name));
                let mut seq = 1usize;
                while dest.exists() {
                    dest = trash_path.join(format!("{}-{}-{}", stamp, seq, name));
                    seq += 1;
                }
                std::fs::rename(&p, &dest).is_ok()
                    || (std::fs::copy(&p, &dest).is_ok() && std::fs::remove_file(&p).is_ok())
            } else {
                std::fs::remove_file(&p).is_ok()
            };
            if acted {
                if single_dir {
                    removed.push(name);
                } else if let Ok(rel) = p.strip_prefix(target_dir) {
                    removed.push(rel.display().to_string().replace('\\', "/"));
                } else {
                    removed.push(name);
                }
            }
        }
    }

    Ok(CleanResult {
        removed,
        scanned_dirs: scan_dirs.iter().map(|p| clean_display_path(p)).collect(),
        notes_root: clean_display_path(&effective_notes_root),
        trash_dir: effective_trash.clone().unwrap_or_default(),
        permanently_deleted: effective_trash.is_none(),
    })
}

/// Scan `target_dir` (either a vault/note directory containing attachment subfolders
/// such as `assets/` or `attachment/`, or a standalone attachment directory itself)
/// and move unreferenced images into `<attachment_dir>/.trash/`.
pub fn clean_unused_assets_in(
    target_dir: &Path,
    notes_root_hint: Option<&Path>,
) -> Result<CleanResult, String> {
    clean_unused_assets_with_options(
        target_dir,
        CleanOptions {
            notes_root_hint,
            attachment_dirs: None,
            trash_dir: Some(".trash"),
            permanent_delete: false,
            ..Default::default()
        },
    )
}

/// Scan attachment folders (`assets/`, `attachment/`, etc.) inside `doc_dir` and
/// move images that no markdown file under `doc_dir` references into `.trash/`.
pub fn clean_unused_assets(doc_dir: &Path) -> Result<Vec<String>, String> {
    clean_unused_assets_in(doc_dir, None).map(|r| r.removed)
}

fn has_delimited_match(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let mut from = 0;
    while let Some(rel) = haystack[from..].find(needle) {
        let start = from + rel;
        let end = start + needle.len();
        let left_ok = start == 0
            || matches!(
                bytes[start - 1],
                b'/' | b'\\' | b'(' | b'[' | b'"' | b'\'' | b'=' | b'<' | b' ' | b'\t' | b':'
            );
        let right_ok = end == bytes.len()
            || matches!(
                bytes[end],
                b')' | b']' | b'|' | b'#' | b'?' | b'"' | b'\'' | b'>' | b' ' | b'\t' | b'\r' | b'\n'
            );
        if left_ok && right_ok {
            return true;
        }
        from = start + 1;
    }
    false
}

fn collect_image_refs(
    dir: &Path,
    depth: usize,
    raw_lower: &str,
    decoded_lower: &str,
    files_seen: &mut usize,
    out: &mut Vec<ImageRef>,
) {
    if depth > 10 || *files_seen >= 3000 || out.len() >= 100 {
        return;
    }
    let reader = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return,
    };
    for item in reader.flatten() {
        if *files_seen >= 3000 || out.len() >= 100 {
            break;
        }
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = item.path();
        let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            if is_attachment_dir_name(&name) || SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            collect_image_refs(&path, depth + 1, raw_lower, decoded_lower, files_seen, out);
        } else if is_markdown(&path) {
            *files_seen += 1;
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let note_path = clean_display_path(&path);
            for (line_idx, line) in text.lines().enumerate() {
                if out.len() >= 100 {
                    break;
                }
                let line_lower = line.to_lowercase();
                let hit = has_delimited_match(&line_lower, raw_lower)
                    || (line.contains('%')
                        && has_delimited_match(&percent_decode_str(line).to_lowercase(), decoded_lower));
                if hit {
                    out.push(ImageRef {
                        path: note_path.clone(),
                        name: name.clone(),
                        line: line_idx,
                        preview: line.trim().chars().take(120).collect(),
                    });
                }
            }
        }
    }
}

/// Find every markdown note and 0-based line under `search_root` referencing the
/// given image filename/path (handles Obsidian wikilinks, Markdown links, and URL-encoding).
pub fn find_image_references(image_path: &str, search_root: &Path) -> Vec<ImageRef> {
    let trimmed = image_path.trim();
    if trimmed.is_empty() || !search_root.is_dir() {
        return Vec::new();
    }
    let raw_name = Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(trimmed)
        .trim();
    let decoded_input = percent_decode_str(trimmed);
    let file_name = Path::new(&decoded_input)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&decoded_input)
        .trim();
    if file_name.is_empty() {
        return Vec::new();
    }
    let raw_lower = raw_name.to_lowercase();
    let decoded_lower = file_name.to_lowercase();
    let mut files_seen = 0usize;
    let mut out = Vec::new();
    collect_image_refs(search_root, 0, &raw_lower, &decoded_lower, &mut files_seen, &mut out);
    out.sort_by(|a, b| {
        a.path
            .to_lowercase()
            .cmp(&b.path.to_lowercase())
            .then_with(|| a.line.cmp(&b.line))
    });
    out
}

fn strip_md_ext_lower(s: &str) -> String {
    let lower = s.trim().replace('\\', "/").to_lowercase();
    for ext in MD_EXT {
        let suf = format!(".{}", ext);
        if let Some(stripped) = lower.strip_suffix(&suf) {
            return stripped.to_string();
        }
    }
    lower
}

fn line_matches_backlink(
    line: &str,
    target_stem: &str,
    target_name: &str,
    target_rel_stem: Option<&str>,
    target_rel_name: Option<&str>,
) -> Option<&'static str> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    // 1. Scan [[wikilinks]] (skipping ![[embeds]])
    while i + 1 < bytes.len() {
        if bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let is_embed = i > 0 && bytes[i - 1] == b'!';
            if let Some(end_rel) = line[i + 2..].find("]]") {
                let raw = &line[i + 2..i + 2 + end_rel];
                if !is_embed {
                    let clean = raw
                        .split('|')
                        .next()
                        .unwrap_or(raw)
                        .split('#')
                        .next()
                        .unwrap_or(raw)
                        .trim();
                    let norm_full = clean.replace('\\', "/").trim_start_matches("./").trim_start_matches('/').to_lowercase();
                    let norm_stem = strip_md_ext_lower(&norm_full);
                    if !norm_stem.is_empty()
                        && (norm_stem == target_stem
                            || norm_full == target_name
                            || target_rel_stem.is_some_and(|r| norm_stem == r)
                            || target_rel_name.is_some_and(|r| norm_full == r))
                    {
                        return Some("wikilink");
                    }
                }
                i = i + 2 + end_rel + 2;
                continue;
            }
        }
        i += 1;
    }

    // 2. Scan standard markdown links [text](href) (skipping ![alt](href))
    i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            let is_img = i > 0 && bytes[i - 1] == b'!';
            if !is_img {
                if let Some(close_br) = line[i + 1..].find("](") {
                    let href_start = i + 1 + close_br + 2;
                    if let Some(close_par) = line[href_start..].find(')') {
                        let raw_href = line[href_start..href_start + close_par].trim();
                        let href_path = raw_href
                            .split_whitespace()
                            .next()
                            .unwrap_or(raw_href)
                            .trim_matches(|c| c == '<' || c == '>')
                            .split('#')
                            .next()
                            .unwrap_or("")
                            .split('?')
                            .next()
                            .unwrap_or("");
                        let lower_href = href_path.to_ascii_lowercase();
                        if !lower_href.starts_with("http://")
                            && !lower_href.starts_with("https://")
                            && !lower_href.starts_with("mailto:")
                            && !href_path.is_empty()
                        {
                            let decoded = percent_decode_str(href_path).replace('\\', "/");
                            let trimmed = decoded.trim_start_matches("./").trim_start_matches('/');
                            let lower_dec = trimmed.to_lowercase();
                            let file_part = lower_dec.rsplit('/').next().unwrap_or(&lower_dec);
                            if file_part == target_name
                                || target_rel_name.is_some_and(|r| lower_dec == r || lower_dec.ends_with(&format!("/{}", r)))
                            {
                                return Some("link");
                            }
                        }
                        i = href_start + close_par + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn collect_backlinks(
    dir: &Path,
    depth: usize,
    self_canon: Option<&Path>,
    target_stem: &str,
    target_name: &str,
    target_rel_stem: Option<&str>,
    target_rel_name: Option<&str>,
    files_seen: &mut usize,
    out: &mut Vec<BacklinkRef>,
) {
    if depth > 10 || *files_seen >= 4000 || out.len() >= 200 {
        return;
    }
    let Ok(reader) = std::fs::read_dir(dir) else {
        return;
    };
    for item in reader.flatten() {
        if *files_seen >= 4000 || out.len() >= 200 {
            break;
        }
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = item.path();
        let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            if is_attachment_dir_name(&name) || SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            collect_backlinks(
                &path,
                depth + 1,
                self_canon,
                target_stem,
                target_name,
                target_rel_stem,
                target_rel_name,
                files_seen,
                out,
            );
        } else if is_markdown(&path) {
            if let Some(sc) = self_canon {
                if std::fs::canonicalize(&path).ok().as_deref() == Some(sc) {
                    continue;
                }
            }
            *files_seen += 1;
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let note_path = clean_display_path(&path);
            for (line_idx, line) in text.lines().enumerate() {
                if out.len() >= 200 {
                    break;
                }
                if let Some(kind) = line_matches_backlink(
                    line,
                    target_stem,
                    target_name,
                    target_rel_stem,
                    target_rel_name,
                ) {
                    out.push(BacklinkRef {
                        path: note_path.clone(),
                        name: name.clone(),
                        line: line_idx,
                        preview: line.trim().chars().take(120).collect(),
                        kind: kind.to_string(),
                    });
                }
            }
        }
    }
}

/// Find every markdown note under `search_root` that links to `doc_path`
/// via `[[wikilink]]` or standard `[label](target.md)` links.
pub fn find_backlinks(doc_path: &str, search_root: &Path) -> Vec<BacklinkRef> {
    let trimmed = doc_path.trim();
    if trimmed.is_empty() || trimmed.contains("://") || !search_root.is_dir() {
        return Vec::new();
    }
    let target = Path::new(trimmed);
    let target_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase();
    let target_stem = strip_md_ext_lower(&target_name);
    if target_stem.is_empty() {
        return Vec::new();
    }
    let self_canon = std::fs::canonicalize(target).ok();
    let root_canon = std::fs::canonicalize(search_root).ok();
    let rel_name = self_canon
        .as_deref()
        .and_then(|sc| root_canon.as_deref().and_then(|rc| sc.strip_prefix(rc).ok()))
        .map(|r| r.to_string_lossy().replace('\\', "/").to_lowercase());
    let rel_stem = rel_name.as_deref().map(strip_md_ext_lower);

    let mut files_seen = 0usize;
    let mut out = Vec::new();
    collect_backlinks(
        search_root,
        0,
        self_canon.as_deref(),
        &target_stem,
        &target_name,
        rel_stem.as_deref(),
        rel_name.as_deref(),
        &mut files_seen,
        &mut out,
    );
    out.sort_by(|a, b| {
        a.path
            .to_lowercase()
            .cmp(&b.path.to_lowercase())
            .then_with(|| a.line.cmp(&b.line))
    });
    out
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
        assert!(!files[0].is_image);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn lists_images_when_requested() {
        let base = temp_dir("list-imgs");
        std::fs::write(base.join("pic.PNG"), b"png").unwrap();
        std::fs::write(base.join("shot.jpg"), b"jpg").unwrap();

        let (_, md_only) = list_dir(&base.display().to_string()).unwrap();
        assert_eq!(md_only.len(), 1);
        assert_eq!(md_only[0].name, "a.md");

        let (_, with_imgs) = list_dir_with_images(&base.display().to_string(), true).unwrap();
        assert_eq!(with_imgs.len(), 3);
        let imgs: Vec<&Entry> = with_imgs.iter().filter(|e| e.is_image).collect();
        assert_eq!(imgs.len(), 2);
        assert!(imgs.iter().any(|e| e.name == "pic.PNG"));
        assert!(imgs.iter().any(|e| e.name == "shot.jpg"));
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

    #[test]
    fn finds_wikilink_and_markdown_backlinks_excluding_self_and_embeds() {
        let base = temp_dir("backlinks");
        let target = base.join("机器学习.md");
        std::fs::write(&target, "# 机器学习\nSelf link [[机器学习]] should be ignored\n").unwrap();
        std::fs::write(
            base.join("a.md"),
            "参考 [[机器学习|ML 笔记]] 和 ![[机器学习.png]]\n",
        )
        .unwrap();
        std::fs::write(
            base.join("sub").join("b.md"),
            "详见 [教程](../机器学习.md#intro) 与 ![图片](../机器学习.md)\n",
        )
        .unwrap();

        let refs = find_backlinks(&target.display().to_string(), &base);
        assert_eq!(refs.len(), 2, "{:?}", refs);
        assert!(refs.iter().any(|r| r.name == "a.md" && r.kind == "wikilink"));
        assert!(refs.iter().any(|r| r.name == "b.md" && r.kind == "link"));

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
    if src.is_file() && !target.exists() && src.extension().is_some() && target.extension().is_none() {
        if let Some(ext) = src.extension() {
            target.set_extension(ext);
        }
    }
    let same_target = target == src
        || (target.exists()
            && std::fs::canonicalize(&target).ok().as_ref()
                == std::fs::canonicalize(&src).ok().as_ref());
    if target.exists() && !same_target {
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

fn parse_trash_entry_name(full: &str) -> (u64, &str) {
    if let Some((head, rest)) = full.split_once('-') {
        let ts_str = head.split('_').next().unwrap_or(head);
        if let Ok(ts) = ts_str.parse::<u64>() {
            return (ts, rest);
        }
    }
    (0, full)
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
        target = trash.join(format!("{}_{}-{}", stamp, seq, name));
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
    if src_canon.parent() == Some(dest_canon.as_path()) {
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
            let (stamp, parsed_name) = parse_trash_entry_name(full);
            let name = parsed_name.to_string();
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
    let (_, name) = parse_trash_entry_name(full);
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
            let full = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let (name_stamp, _) = parse_trash_entry_name(full);
            let mtime = entry
                .metadata()
                .or_else(|_| std::fs::metadata(&path))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let stamp = name_stamp.max(mtime);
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

    #[test]
    fn clean_custom_attachment_folder_and_percent_encoded_refs() {
        let vault = std::env::temp_dir().join(format!("mdrs-clean-custom-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        let att = vault.join("机器学习").join("attachment");
        let notes = vault.join("机器学习").join("基础");
        std::fs::create_dir_all(&att).unwrap();
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(att.join("测试.png"), b"enc").unwrap();
        std::fs::write(att.join("kept.jpg"), b"kept").unwrap();
        std::fs::write(att.join("unused.png"), b"unused").unwrap();
        std::fs::write(
            notes.join("note.md"),
            "![](../attachment/%E6%B5%8B%E8%AF%95.png)\n![[kept.jpg]]\n",
        )
        .unwrap();

        // Point directly at the custom attachment folder while passing vault as notes root hint.
        let res = clean_unused_assets_in(&att, Some(&vault)).unwrap();
        assert_eq!(res.removed, vec!["unused.png".to_string()]);
        assert!(att.join("测试.png").is_file(), "percent-encoded ref must survive");
        assert!(att.join("kept.jpg").is_file(), "wikilink ref must survive");
        assert!(!att.join("unused.png").exists(), "orphan moved to .trash");
        assert_eq!(std::fs::read_dir(att.join(".trash")).unwrap().count(), 1);

        // Put another orphan and scan at the vault root level as well.
        std::fs::write(att.join("unused2.png"), b"unused2").unwrap();
        let res_vault = clean_unused_assets_in(&vault, None).unwrap();
        assert_eq!(res_vault.removed, vec!["unused2.png".to_string()]);

        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn find_image_references_matches_obsidian_markdown_and_encoded() {
        let vault = std::env::temp_dir().join(format!("mdrs-img-refs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        let att = vault.join("机器学习").join("attachment");
        let notes = vault.join("机器学习").join("基础");
        std::fs::create_dir_all(&att).unwrap();
        std::fs::create_dir_all(&notes).unwrap();
        let img = att.join("图1.jpg");
        std::fs::write(&img, b"jpg").unwrap();
        std::fs::write(
            notes.join("alpha.md"),
            "# Alpha\nintro\n![[图1.jpg]]\nend\n",
        )
        .unwrap();
        std::fs::write(
            vault.join("beta.md"),
            "line0\n![](机器学习/attachment/%E5%9B%BE1.jpg)\n",
        )
        .unwrap();

        let refs = find_image_references(&img.display().to_string(), &vault);
        assert_eq!(refs.len(), 2, "{:?}", refs);
        assert_eq!(refs[0].name, "beta.md");
        assert_eq!(refs[0].line, 1);
        assert_eq!(refs[1].name, "alpha.md");
        assert_eq!(refs[1].line, 2);

        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn clean_with_custom_attachment_dirs_and_custom_trash_name() {
        let vault = std::env::temp_dir().join(format!("mdrs-clean-dirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        let pics = vault.join("pics");
        let assets = vault.join("assets");
        std::fs::create_dir_all(&pics).unwrap();
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(pics.join("used.png"), b"u").unwrap();
        std::fs::write(pics.join("orphan.png"), b"o").unwrap();
        std::fs::write(assets.join("untouched.png"), b"a").unwrap();
        std::fs::write(vault.join("doc.md"), "![](pics/used.png)\n").unwrap();

        let custom_dirs = vec!["pics".to_string()];
        let res = clean_unused_assets_with_options(
            &vault,
            CleanOptions {
                notes_root_hint: None,
                attachment_dirs: Some(&custom_dirs),
                trash_dir: Some("old_imgs"),
                permanent_delete: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(res.removed, vec!["orphan.png".to_string()]);
        assert_eq!(res.trash_dir, "old_imgs");
        assert!(!res.permanently_deleted);
        assert!(pics.join("used.png").is_file());
        assert!(!pics.join("orphan.png").exists());
        assert_eq!(std::fs::read_dir(pics.join("old_imgs")).unwrap().count(), 1);
        assert!(assets.join("untouched.png").is_file(), "unlisted default folder must stay untouched");

        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn clean_permanent_delete_requires_confirmation_and_deletes_without_trash() {
        let vault = std::env::temp_dir().join(format!("mdrs-clean-perm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        let att = vault.join("attachment");
        std::fs::create_dir_all(&att).unwrap();
        std::fs::write(att.join("used.png"), b"u").unwrap();
        std::fs::write(att.join("orphan.png"), b"o").unwrap();
        std::fs::write(vault.join("doc.md"), "![[used.png]]\n").unwrap();

        let err = clean_unused_assets_with_options(
            &vault,
            CleanOptions {
                notes_root_hint: None,
                attachment_dirs: None,
                trash_dir: None,
                permanent_delete: false,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("永久删除"), "{}", err);
        assert!(att.join("orphan.png").is_file());

        let res = clean_unused_assets_with_options(
            &vault,
            CleanOptions {
                notes_root_hint: None,
                attachment_dirs: None,
                trash_dir: None,
                permanent_delete: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(res.removed, vec!["orphan.png".to_string()]);
        assert!(res.permanently_deleted);
        assert!(res.trash_dir.is_empty());
        assert!(att.join("used.png").is_file());
        assert!(!att.join("orphan.png").exists());
        assert!(!att.join(".trash").exists());

        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn clean_rejects_traversal_in_custom_dir_or_trash_name() {
        let vault = std::env::temp_dir().join(format!("mdrs-clean-sec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        std::fs::create_dir_all(vault.join("assets")).unwrap();

        assert!(clean_unused_assets_with_options(
            &vault,
            CleanOptions {
                notes_root_hint: None,
                attachment_dirs: None,
                trash_dir: Some("../escape"),
                permanent_delete: false,
                ..Default::default()
            },
        )
        .is_err());

        let bad = vec!["a/b".to_string()];
        assert!(clean_unused_assets_with_options(
            &vault,
            CleanOptions {
                notes_root_hint: None,
                attachment_dirs: Some(&bad),
                trash_dir: Some(".trash"),
                permanent_delete: false,
                ..Default::default()
            },
        )
        .is_err());

        let _ = std::fs::remove_dir_all(&vault);
    }
}
