//! Minimal HTTP server: static assets from the binary, JSON API backed by mdcore.
//!
//! There is deliberately no web framework here. The whole surface is a handful of
//! routes over a single session engine, which keeps the dependency graph small and
//! makes the Rust engine -- not the browser -- the owner of document state.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mdcore::{search, Engine};
use serde_json::{json, Value};

// Assets are embedded at compile time; touching this file re-embeds them.
const INDEX_HTML: &str = include_str!("../../../frontend/index.html");
const APP_CSS: &str = include_str!("../../../frontend/app.css");
const APP_JS: &str = include_str!("../../../frontend/app.js");
const KATEX_JS: &str = include_str!("../../../frontend/vendor/katex.min.js");
const KATEX_CSS: &str = include_str!("../../../frontend/vendor/katex.min.css");
const HLJS_JS: &str = include_str!("../../../frontend/vendor/hljs.min.js");
/// Desktop embeds gzip-compressed Mermaid (~970 KB) and serves it with
/// `Content-Encoding: gzip`. Android ships `assets/web/vendor/mermaid.min.js`
/// inside the APK (DEFLATE-compressed) so `libmdrs.so` does not carry a duplicate copy.
#[cfg(not(target_os = "android"))]
const MERMAID_JS_GZ: &[u8] = include_bytes!("../../../frontend/vendor/mermaid.min.js.gz");

/// KaTeX needs its own fonts: without them the browser falls back to a system
/// serif and every em-based metric in a formula drifts apart.
const FONTS: &[(&str, &[u8])] = &[
    ("KaTeX_AMS-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_AMS-Regular.woff2")),
    ("KaTeX_Caligraphic-Bold.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Caligraphic-Bold.woff2")),
    ("KaTeX_Caligraphic-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Caligraphic-Regular.woff2")),
    ("KaTeX_Fraktur-Bold.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Fraktur-Bold.woff2")),
    ("KaTeX_Fraktur-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Fraktur-Regular.woff2")),
    ("KaTeX_Main-Bold.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Main-Bold.woff2")),
    ("KaTeX_Main-BoldItalic.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Main-BoldItalic.woff2")),
    ("KaTeX_Main-Italic.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Main-Italic.woff2")),
    ("KaTeX_Main-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Main-Regular.woff2")),
    ("KaTeX_Math-BoldItalic.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Math-BoldItalic.woff2")),
    ("KaTeX_Math-Italic.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Math-Italic.woff2")),
    ("KaTeX_SansSerif-Bold.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_SansSerif-Bold.woff2")),
    ("KaTeX_SansSerif-Italic.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_SansSerif-Italic.woff2")),
    ("KaTeX_SansSerif-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_SansSerif-Regular.woff2")),
    ("KaTeX_Script-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Script-Regular.woff2")),
    ("KaTeX_Size1-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Size1-Regular.woff2")),
    ("KaTeX_Size2-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Size2-Regular.woff2")),
    ("KaTeX_Size3-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Size3-Regular.woff2")),
    ("KaTeX_Size4-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Size4-Regular.woff2")),
    ("KaTeX_Typewriter-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/KaTeX_Typewriter-Regular.woff2")),
    ("JetBrainsMono-Regular.woff2", include_bytes!("../../../frontend/vendor/fonts/JetBrainsMono-Regular.woff2")),
    ("JetBrainsMono-Bold.woff2", include_bytes!("../../../frontend/vendor/fonts/JetBrainsMono-Bold.woff2")),
];

fn font_bytes(name: &str) -> Option<&'static [u8]> {
    FONTS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

fn encode_base64(bytes: &[u8]) -> String {
    const TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TBL[(n >> 18) & 0x3f] as char);
        out.push(TBL[(n >> 12) & 0x3f] as char);
        out.push(if chunk.len() > 1 { TBL[(n >> 6) & 0x3f] as char } else { '=' });
        out.push(if chunk.len() > 2 { TBL[n & 0x3f] as char } else { '=' });
    }
    out
}

pub fn embedded_katex_css() -> &'static str {
    static EMBEDDED: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    EMBEDDED
        .get_or_init(|| {
            let mut css = KATEX_CSS.to_string();
            for (name, bytes) in FONTS {
                if !name.starts_with("KaTeX_") || !name.ends_with(".woff2") {
                    continue;
                }
                let stem = &name[..name.len() - ".woff2".len()];
                let data_uri = format!(
                    "url(data:font/woff2;base64,{}) format(\"woff2\")",
                    encode_base64(bytes)
                );
                let full_src = format!(
                    "url(fonts/{0}.woff2) format(\"woff2\"),url(fonts/{0}.woff) format(\"woff\"),url(fonts/{0}.ttf) format(\"truetype\")",
                    stem
                );
                if css.contains(&full_src) {
                    css = css.replace(&full_src, &data_uri);
                } else {
                    let single = format!("url(fonts/{})", name);
                    if css.contains(&single) {
                        css = css.replace(&single, &format!("url(data:font/woff2;base64,{})", encode_base64(bytes)));
                    }
                }
            }
            css
        })
        .as_str()
}

pub fn export_html_with_katex(text: &str, allow_raw_html: bool) -> String {
    let opts = mdcore::export::ExportOptions {
        allow_raw_html,
        katex_css: Some(embedded_katex_css().to_string()),
        katex_js: Some(KATEX_JS.to_string()),
        ..Default::default()
    };
    mdcore::export::to_html(text, &opts)
}

const MAX_HEADER_LINE: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_BODY_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, serde::Serialize)]
pub struct SnapshotEntry {
    pub id: u64,
    pub time: u64,
    pub lines: usize,
    pub chars: usize,
    pub text: String,
}

/// Lightweight disk fingerprint so the server can detect external edits
/// (e.g. from Cursor / VS Code / CLI tools) without holding OS watch handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiskStamp {
    modified_ns: u128,
    len: u64,
}

fn read_disk_stamp(path: Option<&std::path::Path>) -> Option<DiskStamp> {
    let p = path?;
    if p.to_string_lossy().contains("://") {
        return None;
    }
    let meta = std::fs::metadata(p).ok()?;
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some(DiskStamp {
        modified_ns,
        len: meta.len(),
    })
}

/// A document that is not in the foreground. The active document lives in the
/// Session fields themselves, so every existing route keeps working unchanged.
struct ParkedDoc {
    engine: Engine,
    snapshots: Vec<SnapshotEntry>,
    next_snap_id: u64,
    disk_stamp: Option<DiskStamp>,
}

struct PdfStageEntry {
    html: String,
    base_dir: PathBuf,
    workspace_root: Option<PathBuf>,
}

pub struct Session {
    pub engine: Engine,
    /// Verbatim source mode (the </> toggle in the toolbar).
    pub source: bool,
    /// command id -> accelerator, loaded from the user config at startup.
    pub keymap: std::collections::BTreeMap<String, String>,
    /// Per-process CSRF token required on mutating POST requests.
    pub token: String,
    /// Saved version snapshots (up to 25 per session).
    pub snapshots: Vec<SnapshotEntry>,
    pub next_snap_id: u64,
    /// Index of the foreground tab.
    pub active: usize,
    /// One slot per tab; the active slot holds None while its document lives in
    /// the fields above.
    parked: Vec<Option<ParkedDoc>>,
    /// Recently opened / saved paths, newest first.
    pub recent: Vec<String>,
    /// Listening port of the local HTTP server (0 for embedded JNI sessions).
    pub port: u16,
    /// Short-lived staged HTML pages for headless PDF rendering.
    pdf_stage: std::collections::HashMap<String, PdfStageEntry>,
    /// Root folder opened in the desktop/sidebar workspace tree, if any.
    pub workspace_root: Option<PathBuf>,
    /// User-configured custom image directories authorized during this session.
    custom_image_dirs: Vec<PathBuf>,
    /// Last known on-disk metadata for the active document (external-edit detection).
    disk_stamp: Option<DiskStamp>,
}

fn generate_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hash, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    // RandomState is seeded from OS entropy for every instance, so a token
    // stays unpredictable even to someone who knows the start time and pid
    // (DefaultHasher is a fixed-key SipHash and would not be).
    let mut out = String::with_capacity(32);
    for salt in 0u64..2 {
        let mut h = RandomState::new().build_hasher();
        (nanos, pid, salt).hash(&mut h);
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

impl Session {
    pub(crate) fn new(engine: Engine) -> Self {
        let mut s = Session {
            engine,
            source: false,
            keymap: crate::keymap::load(),
            token: generate_token(),
            snapshots: Vec::new(),
            next_snap_id: 1,
            active: 0,
            parked: vec![None],
            recent: crate::recent::load(),
            port: 0,
            pdf_stage: std::collections::HashMap::new(),
            workspace_root: None,
            custom_image_dirs: Vec::new(),
            disk_stamp: None,
        };
        s.refresh_disk_stamp();
        s.hydrate_history();
        s.record_snapshot();
        if let Some(path) = s.engine.path().map(|p| p.display().to_string()) {
            s.remember_recent(&path);
        }
        s
    }

    pub fn doc_identity(&self) -> String {
        self.engine
            .path()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    }

    pub fn refresh_disk_stamp(&mut self) {
        self.disk_stamp = read_disk_stamp(self.engine.path());
    }

    pub fn load_document(&mut self, engine: Engine) {
        self.engine = engine;
        self.refresh_disk_stamp();
        self.hydrate_history();
        self.record_snapshot();
        if let Some(path) = self.engine.path().map(|p| p.display().to_string()) {
            self.remember_recent(&path);
        }
    }

    // ----- tabs -----

    fn doc_title(engine: &Engine) -> String {
        if let Some(p) = engine.path() {
            let raw = p.to_string_lossy();
            if raw.starts_with("content://") {
                let decoded = decode_percent(&raw);
                let tail = decoded
                    .rsplit_once("/document/")
                    .map(|(_, r)| r)
                    .unwrap_or(decoded.as_str());
                let leaf = tail.rsplit(['/', ':']).find(|s| !s.is_empty()).unwrap_or("");
                if !leaf.is_empty() {
                    return leaf.to_string();
                }
            }
            return p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string());
        }
        let first = engine.text().lines().next().unwrap_or("").trim();
        let t: String = first.trim_start_matches('#').trim().chars().take(24).collect();
        if t.is_empty() {
            "未命名".to_string()
        } else {
            t
        }
    }

    /// Every tab, with the foreground one read from the session fields.
    fn tabs_json(&self) -> Value {
        let mut list = Vec::new();
        for i in 0..self.parked.len() {
            let engine = if i == self.active {
                &self.engine
            } else {
                match self.parked.get(i).and_then(|s| s.as_ref()) {
                    Some(p) => &p.engine,
                    None => continue,
                }
            };
            list.push(json!({
                "index": i,
                "title": Session::doc_title(engine),
                "path": engine.path().map(|p| p.display().to_string()).unwrap_or_default(),
                "dirty": engine.dirty(),
                "active": i == self.active,
            }));
        }
        json!({ "tabs": list, "active": self.active })
    }

    fn park_active(&mut self) {
        let i = self.active;
        // resize() needs Clone; a loop does not
        while self.parked.len() <= i {
            self.parked.push(None);
        }
        let engine = std::mem::replace(&mut self.engine, Engine::new(""));
        let snapshots = std::mem::take(&mut self.snapshots);
        let disk_stamp = self.disk_stamp.take();
        self.parked[i] = Some(ParkedDoc {
            engine,
            snapshots,
            next_snap_id: self.next_snap_id,
            disk_stamp,
        });
    }

    fn switch_to(&mut self, index: usize) -> bool {
        if index == self.active {
            return true;
        }
        if self.parked.get(index).and_then(|s| s.as_ref()).is_none() {
            return false;
        }
        self.park_active();
        let parked = self.parked[index].take().expect("checked above");
        self.engine = parked.engine;
        self.snapshots = parked.snapshots;
        self.next_snap_id = parked.next_snap_id;
        self.disk_stamp = parked.disk_stamp;
        self.active = index;
        true
    }

    pub fn new_tab(&mut self, engine: Engine) -> usize {
        self.park_active();
        let stamp = read_disk_stamp(engine.path());
        let index = self.parked.len();
        self.parked.push(Some(ParkedDoc {
            engine,
            snapshots: Vec::new(),
            next_snap_id: 1,
            disk_stamp: stamp,
        }));
        let parked = self.parked[index].take().expect("just pushed");
        self.engine = parked.engine;
        self.snapshots = parked.snapshots;
        self.next_snap_id = parked.next_snap_id;
        self.disk_stamp = parked.disk_stamp;
        self.active = index;
        index
    }

    pub fn close_tab(&mut self, index: usize) -> bool {
        if self.parked.len() <= 1 || index >= self.parked.len() {
            return false;
        }
        if index == self.active {
            let closing_key = crate::draft::key(
                self.engine.path().map(|p| p.display().to_string()).as_deref(),
            );
            let neighbour = if index + 1 < self.parked.len() { index + 1 } else { index - 1 };
            if !self.switch_to(neighbour) {
                return false;
            }
            crate::draft::clear(&closing_key);
        } else if let Some(slot) = self.parked.get(index).and_then(|s| s.as_ref()) {
            let closing_key = crate::draft::key(
                slot.engine.path().map(|p| p.display().to_string()).as_deref(),
            );
            crate::draft::clear(&closing_key);
        }
        self.parked.remove(index);
        if self.active > index {
            self.active -= 1;
        }
        true
    }

    fn find_open_tab(&self, path: &str) -> Option<usize> {
        let target = std::fs::canonicalize(path).ok()?;
        if let Some(p) = self.engine.path() {
            if std::fs::canonicalize(p).ok().as_deref() == Some(target.as_path()) {
                return Some(self.active);
            }
        }
        for (i, slot) in self.parked.iter().enumerate() {
            if let Some(p) = slot.as_ref().and_then(|d| d.engine.path()) {
                if std::fs::canonicalize(p).ok().as_deref() == Some(target.as_path()) {
                    return Some(i);
                }
            }
        }
        None
    }

    fn norm_cmp_path(p: &std::path::Path) -> String {
        let raw = p.to_string_lossy();
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        let s = stripped.replace('\\', "/");
        let s = s.trim_end_matches('/');
        if cfg!(windows) { s.to_lowercase() } else { s.to_string() }
    }

    fn rewrite_path_string(cur_str: &str, old_norm: &str, new_raw: &str) -> Option<PathBuf> {
        let cur_norm = Self::norm_cmp_path(std::path::Path::new(cur_str));
        if cur_norm == old_norm {
            return Some(PathBuf::from(new_raw));
        }
        let prefix = format!("{}/", old_norm);
        if let Some(tail_norm) = cur_norm.strip_prefix(&prefix) {
            let cur_parts: Vec<String> = cur_str
                .strip_prefix(r"\\?\")
                .unwrap_or(cur_str)
                .replace('\\', "/")
                .split('/')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect();
            let tail_count = tail_norm.split('/').filter(|s| !s.is_empty()).count();
            if tail_count > 0 && cur_parts.len() >= tail_count {
                let mut rebuilt = PathBuf::from(new_raw);
                for seg in &cur_parts[cur_parts.len() - tail_count..] {
                    rebuilt.push(seg);
                }
                return Some(rebuilt);
            }
        }
        None
    }

    fn rewrite_engine_path(engine: &mut Engine, old_norm: &str, new_raw: &str) {
        let Some(cur) = engine.path().map(|p| p.to_path_buf()) else { return };
        let cur_str = cur.to_string_lossy();
        if let Some(rebuilt) = Self::rewrite_path_string(&cur_str, old_norm, new_raw) {
            engine.set_path_preserving_state(Some(rebuilt));
        }
    }

    fn migrate_folder_histories(old_dir: &std::path::Path, new_dir: &std::path::Path, depth: usize) {
        if depth > 12 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(new_dir) else { return };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                Self::migrate_folder_histories(&old_dir.join(entry.file_name()), &p, depth + 1);
            } else if crate::files::is_markdown(&p) {
                let old_file = old_dir.join(entry.file_name());
                crate::history::migrate(&old_file.display().to_string(), &p.display().to_string());
            }
        }
    }

    /// Keep open tabs (foreground + parked), history, and recent list aligned when a file or folder is renamed/moved.
    fn repath_open_tabs(&mut self, old_path: &str, new_path: &str) {
        crate::history::migrate(old_path, new_path);
        if std::path::Path::new(new_path).is_dir() {
            Self::migrate_folder_histories(
                std::path::Path::new(old_path),
                std::path::Path::new(new_path),
                0,
            );
        }
        let old_norm = Self::norm_cmp_path(std::path::Path::new(old_path));
        Self::rewrite_engine_path(&mut self.engine, &old_norm, new_path);
        for slot in &mut self.parked {
            if let Some(p) = slot.as_mut() {
                Self::rewrite_engine_path(&mut p.engine, &old_norm, new_path);
            }
        }
        let mut recent_changed = false;
        for r in &mut self.recent {
            if let Some(rebuilt) = Self::rewrite_path_string(r, &old_norm, new_path) {
                let s = rebuilt.display().to_string();
                *r = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
                recent_changed = true;
            }
        }
        if recent_changed {
            crate::recent::save(&self.recent);
        }
    }

    /// Detach any open tab backed by a deleted file or folder so autosave cannot recreate it.
    fn detach_deleted_tabs(&mut self, deleted_path: &str) {
        let del_norm = Self::norm_cmp_path(std::path::Path::new(deleted_path));
        let prefix = format!("{}/", del_norm);
        let matches = |e: &Engine| {
            e.path().map(|p| {
                let n = Self::norm_cmp_path(p);
                n == del_norm || n.starts_with(&prefix)
            }).unwrap_or(false)
        };
        if matches(&self.engine) {
            self.engine.set_path_preserving_state(None);
        }
        for slot in &mut self.parked {
            if let Some(p) = slot.as_mut() {
                if matches(&p.engine) {
                    p.engine.set_path_preserving_state(None);
                }
            }
        }
    }

    pub fn remember_recent(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        let canonical = std::fs::canonicalize(path)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| path.to_string());
        // Windows canonicalisation adds the \\?\ extended prefix; keep the list readable
        let canonical = canonical.strip_prefix(r"\\?\").unwrap_or(&canonical).to_string();
        self.recent.retain(|p| p != &canonical);
        self.recent.insert(0, canonical);
        self.recent.truncate(20);
        crate::recent::save(&self.recent);
    }

    fn record_snapshot(&mut self) {
        let text = self.engine.text().to_string();
        if self.snapshots.last().map(|last| last.text == text).unwrap_or(false) {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // The id is derived from the timestamp so the same entry keeps its id
        // across restarts; a same-second collision bumps by one.
        let mut id = now.max(1);
        while self.snapshots.iter().any(|s| s.id == id) {
            id += 1;
        }
        let entry = SnapshotEntry {
            id,
            time: now,
            lines: self.engine.doc().line_count(),
            chars: self.engine.doc().char_len(),
            text,
        };
        self.snapshots.push(entry);
        if self.snapshots.len() > 25 {
            self.snapshots.remove(0);
        }
        if let Some(path) = self.engine.path() {
            let path = path.display().to_string();
            let text = self.engine.text().to_string();
            let _ = crate::history::save(&path, id, now, &text);
            crate::history::prune(&path, 25);
        }
    }

    /// Load the persisted history for the currently open document.
    fn hydrate_history(&mut self) {
        self.snapshots.clear();
        self.next_snap_id = 1;
        let path = match self.engine.path() {
            Some(p) => p.display().to_string(),
            None => return,
        };
        let disk = crate::history::load(&path);
        if disk.is_empty() {
            return;
        }
        self.snapshots = disk
            .into_iter()
            .map(|(time, id, text)| SnapshotEntry {
                id,
                time,
                lines: text.lines().count(),
                chars: text.chars().count(),
                text,
            })
            .collect();
        self.next_snap_id = self.snapshots.iter().map(|s| s.id).max().unwrap_or(0) + 1;
    }

    pub fn view_json(&self, active: Option<usize>) -> Value {
        let view = if self.source {
            self.engine.source_view(active)
        } else {
            self.engine.view(active)
        };
        serde_json::to_value(view).unwrap_or(Value::Null)
    }

    fn state_json(&self) -> Value {
        serde_json::to_value(self.engine.state()).unwrap_or(Value::Null)
    }

    /// A slice of the view, for documents too large to ship whole.
    ///
    /// Everything below `lines` carries absolute line indices (`start`/`end`),
    /// so sending only the entries that touch the window lets the client splice
    /// the answer into the full view it already holds.
    fn view_window_json(&self, active: Option<usize>, from: usize, to: usize, margin: usize) -> Value {
        if self.source {
            // source mode is a plain listing; slice it after building
            let view = self.engine.source_view(active);
            let total = view.lines.len();
            let start = from.saturating_sub(margin).min(total);
            let end = to.saturating_add(margin).min(total).max(start);
            return json!({
                "windowed": true, "from": start, "to": end, "total": total,
                "lines": &view.lines[start..end], "blocks": [], "tables": [],
                "render_blocks": [], "title": view.title, "stats": view.stats,
                "active": view.active,
            });
        }
        let total = self.engine.line_count();
        let start = from.saturating_sub(margin).min(total);
        let end = to.saturating_add(margin).min(total).max(start);
        // render only the window; parsing the block structure stays whole
        let view = self.engine.view_window(active, start, end);
        json!({
            "windowed": true,
            "from": start,
            "to": end,
            "total": total,
            "lines": view.lines,
            "blocks": view.blocks,
            "tables": view.tables,
            "render_blocks": view.render_blocks,
            "title": view.title,
            "stats": view.stats,
            "active": view.active,
        })
    }

    /// The outline and counters alone; refreshed once typing pauses.
    fn meta_json(&self, _active: Option<usize>) -> Value {
        let (outline, stats, title, total) = self.engine.meta();
        json!({
            "outline": outline,
            "stats": stats,
            "title": title,
            "total": total,
        })
    }

    fn snapshot(&self, active: Option<usize>) -> Value {
        json!({
            "text": self.engine.text(),
            "view": self.view_json(active),
            "state": self.state_json(),
            "source": self.source,
            "keymap": self.keymap,
            "token": self.token,
            "tabs": self.tabs_json(),
        })
    }

    fn edit_response(&self, active: Option<usize>) -> Value {
        json!({
            "view": self.view_json(active),
            "state": self.state_json(),
            "source": self.source,
        })
    }
}

/// Recover from a poisoned mutex: one panicking request must not take the
/// editor down for every later request (that is exactly what happened when a
/// UTF-8 slicing bug was hit while opening a file).
fn lock_session(session: &Arc<Mutex<Session>>) -> std::sync::MutexGuard<'_, Session> {
    match session.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

pub fn serve_ephemeral(engine: Engine) -> std::io::Result<String> {
    serve(engine, 0, false)
}

pub fn serve(engine: Engine, port: u16, open: bool) -> std::io::Result<String> {
    // Startup housekeeping: the trash has a retention window, so an item
    // deleted weeks ago must not sit there forever. `0` means the user asked
    // for it to stay until they empty it by hand.
    let startup = crate::prefs::load();
    let _ = crate::files::purge_trash(startup.trash_keep_days);

    let mut actual_port = port;
    let listener = loop {
        match TcpListener::bind(("127.0.0.1", actual_port)) {
            Ok(l) => break l,
            Err(e) if port != 0 && e.kind() == std::io::ErrorKind::AddrInUse && actual_port < port.saturating_add(50) => {
                actual_port += 1;
            }
            Err(e) => return Err(e),
        }
    };
    actual_port = listener.local_addr()?.port();
    let url = format!("http://127.0.0.1:{}", actual_port);
    let session_init = Session::new(engine);
    let shared = Arc::new(Mutex::new(session_init));
    lock_session(&shared).port = actual_port;

    if open {
        let target = url.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(220));
            open_browser(&target);
        });
    }

    let (tx, rx) = std::sync::mpsc::sync_channel::<TcpStream>(128);
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..8 {
        let rx = Arc::clone(&rx);
        let session = Arc::clone(&shared);
        std::thread::spawn(move || loop {
            let stream = {
                let guard = match rx.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                guard.recv()
            };
            match stream {
                Ok(s) => {
                    let _ = handle(s, Arc::clone(&session));
                }
                Err(_) => break,
            }
        });
    }

    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_nodelay(true);
            let _ = tx.send(stream);
        }
    });

    Ok(url)
}

#[cfg(windows)]
fn open_browser(url: &str) {
    let app_arg = format!("--app={}", url);
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ];
    for bin in candidates {
        if std::path::Path::new(bin).is_file() {
            if std::process::Command::new(bin)
                .args([&app_arg, "--window-size=1280,840"])
                .spawn()
                .is_ok()
            {
                return;
            }
        }
    }
    let _ = std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn();
}

#[cfg(target_os = "macos")]
fn open_browser(url: &str) {
    let _ = std::process::Command::new("open").arg(url).spawn();
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_browser(url: &str) {
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

fn read_bounded_line(reader: &mut BufReader<TcpStream>, max_len: usize) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > max_len {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "header line too long"));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        } else {
            let take = available.len();
            if buf.len() + take > max_len {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "header line too long"));
            }
            buf.extend_from_slice(available);
            reader.consume(take);
        }
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn is_local_host(h: &str) -> bool {
    let t = h.trim();
    if let Some(rest) = t.strip_prefix('[') {
        // [::1]:7801 — the split below would only see "["
        return rest.find(']').map(|end| &rest[..end] == "::1").unwrap_or(false);
    }
    matches!(t.split(':').next().unwrap_or(""), "127.0.0.1" | "localhost")
}

fn is_local_origin(o: &str) -> bool {
    let o = o.trim();
    if let Some(rest) = o.strip_prefix("http://") {
        is_local_host(rest)
    } else {
        false
    }
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        if b.is_ascii_whitespace() || b == b'=' {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn decode_percent(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let b = s.as_bytes();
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

fn image_mime(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        _ => None,
    }
}

fn doc_base_dir(s: &Session) -> PathBuf {
    if let Some(p) = s.engine.path() {
        let raw = p.to_string_lossy();
        if !raw.contains("://") {
            if let Some(parent) = p.parent().filter(|pp| !pp.as_os_str().is_empty()) {
                return parent.to_path_buf();
            }
        }
    }
    if let Some(ref ws) = s.workspace_root {
        if ws.is_dir() {
            return ws.clone();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn sniff_image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("jpg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("webp");
    }
    if bytes.starts_with(b"BM") {
        return Some("bmp");
    }
    if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return Some("ico");
    }
    if let Ok(head) = std::str::from_utf8(&bytes[..bytes.len().min(512)]) {
        let lower = head.trim_start().to_ascii_lowercase();
        if lower.starts_with("<svg") || (lower.starts_with("<?xml") && lower.contains("<svg")) {
            return Some("svg");
        }
    }
    None
}

fn encode_markdown_url_path(rel: &str) -> String {
    let mut out = String::with_capacity(rel.len());
    for ch in rel.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '[' => out.push_str("%5B"),
            ']' => out.push_str("%5D"),
            _ => out.push(ch),
        }
    }
    out
}

fn sanitize_single_segment(raw: &str) -> Result<String, String> {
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

fn sanitize_image_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if matches!(
            ch,
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'
        ) || ch.is_control()
        {
            out.push('-');
        } else {
            out.push(ch);
        }
    }
    out.trim_matches(|c: char| c == ' ' || c == '.').to_string()
}

fn components_equal(a: std::path::Component<'_>, b: std::path::Component<'_>) -> bool {
    if cfg!(windows) {
        a.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
    } else {
        a == b
    }
}

fn canonical_or_ancestor(p: &std::path::Path) -> PathBuf {
    if p.exists() {
        let c = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = c.to_string_lossy();
        return PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s));
    }
    let mut skipped: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = Some(p);
    while let Some(path) = cur {
        if path.exists() {
            let c = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let s = c.to_string_lossy();
            let mut out = PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s));
            for seg in skipped.iter().rev() {
                out.push(seg);
            }
            return out;
        }
        if let Some(name) = path.file_name() {
            skipped.push(name.to_os_string());
        }
        cur = path.parent().filter(|pp| !pp.as_os_str().is_empty());
    }
    p.to_path_buf()
}

fn relative_posix_path(from_dir: &std::path::Path, to_target: &std::path::Path) -> Option<String> {
    let canon_from = canonical_or_ancestor(from_dir);
    let canon_to = canonical_or_ancestor(to_target);

    let from_parts: Vec<_> = canon_from.components().collect();
    let to_parts: Vec<_> = canon_to.components().collect();
    if from_parts.is_empty() || to_parts.is_empty() || !components_equal(from_parts[0], to_parts[0]) {
        return None;
    }

    let mut common = 0usize;
    while common < from_parts.len()
        && common < to_parts.len()
        && components_equal(from_parts[common], to_parts[common])
    {
        common += 1;
    }

    let mut segs: Vec<String> = Vec::new();
    for part in &from_parts[common..] {
        if matches!(part, std::path::Component::Normal(_)) {
            segs.push("..".to_string());
        }
    }
    for part in &to_parts[common..] {
        if let std::path::Component::Normal(s) = part {
            segs.push(s.to_string_lossy().into_owned());
        }
    }
    Some(segs.join("/"))
}

fn resolve_image_save_dir(
    doc_dir: &std::path::Path,
    workspace_root: Option<&std::path::Path>,
    save_mode: &str,
    save_dir: &str,
) -> Result<PathBuf, String> {
    const PROBE_NAMES: [&str; 7] = [
        "attachment",
        "assets",
        "attachments",
        "images",
        "img",
        "media",
        "attchment",
    ];
    match save_mode {
        "custom" => {
            let trimmed = save_dir.trim();
            if trimmed.is_empty() {
                return Err("请填写自定义图片保存目录".to_string());
            }
            let raw = PathBuf::from(trimmed);
            let resolved = if raw.is_absolute() {
                raw
            } else {
                workspace_root
                    .filter(|w| w.is_dir())
                    .unwrap_or(doc_dir)
                    .join(raw)
            };
            if resolved.parent().is_none() {
                return Err("不能直接将图片保存到磁盘根目录".to_string());
            }
            Ok(resolved)
        }
        "vault" => {
            let seg = if save_dir.trim().is_empty() {
                "attachment".to_string()
            } else {
                sanitize_single_segment(save_dir)?
            };
            let root = workspace_root
                .filter(|p| p.is_dir())
                .unwrap_or(doc_dir);
            Ok(root.join(seg))
        }
        "sub" => {
            let seg = if save_dir.trim().is_empty() {
                "assets".to_string()
            } else {
                sanitize_single_segment(save_dir)?
            };
            Ok(doc_dir.join(seg))
        }
        _ => {
            // "auto": check current document directory first, then walk ancestor folders up to workspace root.
            for name in PROBE_NAMES {
                let candidate = doc_dir.join(name);
                if candidate.is_dir() {
                    return Ok(candidate);
                }
            }
            let canon_doc = std::fs::canonicalize(doc_dir).unwrap_or_else(|_| doc_dir.to_path_buf());
            let canon_ws = workspace_root
                .filter(|p| p.is_dir())
                .and_then(|p| std::fs::canonicalize(p).ok())
                .filter(|w| canon_doc.starts_with(w));
            if let Some(ref ws) = canon_ws {
                let mut cur = canon_doc.parent();
                while let Some(anc) = cur {
                    if !anc.starts_with(ws) {
                        break;
                    }
                    for name in PROBE_NAMES {
                        let candidate = anc.join(name);
                        if candidate.is_dir() {
                            return Ok(candidate);
                        }
                    }
                    if anc == ws.as_path() {
                        break;
                    }
                    cur = anc.parent();
                }
            } else {
                // Without an open workspace, only walk ancestors inside a real vault marker (.obsidian / .git).
                let mut vault_root: Option<PathBuf> = None;
                let mut probe = canon_doc.parent();
                for _ in 0..6 {
                    let Some(anc) = probe else { break };
                    if anc.join(".obsidian").is_dir() || anc.join(".git").exists() {
                        vault_root = Some(anc.to_path_buf());
                        break;
                    }
                    probe = anc.parent();
                }
                if let Some(ref vr) = vault_root {
                    let mut cur = canon_doc.parent();
                    while let Some(anc) = cur {
                        if !anc.starts_with(vr) {
                            break;
                        }
                        for name in PROBE_NAMES {
                            let candidate = anc.join(name);
                            if candidate.is_dir() {
                                return Ok(candidate);
                            }
                        }
                        if anc == vr.as_path() {
                            break;
                        }
                        cur = anc.parent();
                    }
                }
            }
            Ok(doc_dir.join("assets"))
        }
    }
}

/// Resolve an image reference against the document directory (and optionally the
/// open workspace root).
///
/// Everything outside the confined boundary (the workspace root / vault root when
/// known, otherwise the document directory) is refused: any absolute path, any
/// escape via `..`, and anything outside the boundary after canonicalisation.
#[cfg(test)]
fn resolve_local_image(base: &std::path::Path, raw_src: &str) -> Option<(Vec<u8>, &'static str)> {
    resolve_local_image_in_workspace(base, None, raw_src)
}

fn resolve_local_image_path_with_extras(
    base: &std::path::Path,
    workspace_root: Option<&std::path::Path>,
    extra_dirs: &[PathBuf],
    raw_src: &str,
) -> Option<(PathBuf, &'static str)> {
    // Strip unencoded query/fragment suffixes (`?v=1`, `#center`) before percent-decoding
    // so `%23` inside an actual filename (like `C#`) survives as `#`.
    let no_frag = raw_src.split('#').next().unwrap_or(raw_src);
    let no_query = no_frag.split('?').next().unwrap_or(no_frag).trim();
    let decoded = decode_percent(no_query);
    let normalized = decoded.replace('\\', "/");
    // Tolerate the leading slash the browser gives "/assets/x.png" or "./x.png".
    let mut rel = normalized.trim_start_matches('/');
    while let Some(rest) = rel.strip_prefix("./") {
        rel = rest;
    }
    let candidate = PathBuf::from(rel);
    if candidate.is_absolute() || candidate.as_os_str().is_empty() {
        return None;
    }
    if !candidate.components().all(|c| {
        matches!(
            c,
            std::path::Component::Normal(_) | std::path::Component::ParentDir
        )
    }) {
        return None;
    }
    let ext = candidate.extension()?.to_str()?;
    let mime = image_mime(ext)?;
    let canon_base = std::fs::canonicalize(base).ok()?;

    let canon_ws = workspace_root.and_then(|w| std::fs::canonicalize(w).ok());
    let mut confine_root = canon_ws
        .as_ref()
        .filter(|w| canon_base.starts_with(w))
        .cloned()
        .unwrap_or_else(|| canon_base.clone());
    if confine_root == canon_base {
        let mut probe = canon_base.as_path();
        for _ in 0..6 {
            if probe.join(".obsidian").is_dir() || probe.join(".git").is_dir() {
                confine_root = probe.to_path_buf();
                break;
            }
            let Some(p) = probe.parent() else { break };
            probe = p;
        }
    }

    let check_confined = |root: &std::path::Path, p: &std::path::Path| -> Option<(PathBuf, &'static str)> {
        let full = std::fs::canonicalize(p).ok()?;
        if !full.starts_with(root) || !full.is_file() {
            return None;
        }
        Some((full, mime))
    };

    let has_parent_dir = candidate
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir));
    if confine_root == canon_base && has_parent_dir {
        if let Ok(full) = std::fs::canonicalize(canon_base.join(&candidate)) {
            if full.is_file() {
                // Allow parent-relative traversal only into explicitly configured custom image dirs.
                for extra in extra_dirs {
                    if let Ok(ce) = std::fs::canonicalize(extra) {
                        if full.starts_with(&ce) {
                            return Some((full, mime));
                        }
                    }
                }
            }
        }
        return None;
    }

    if let Some(hit) = check_confined(&confine_root, &canon_base.join(&candidate)) {
        return Some(hit);
    }
    if confine_root != canon_base {
        if let Some(hit) = check_confined(&confine_root, &confine_root.join(&candidate)) {
            return Some(hit);
        }
    }
    if let Some(ref ws) = canon_ws {
        if !has_parent_dir {
            if let Some(hit) = check_confined(ws, &ws.join(&candidate)) {
                return Some(hit);
            }
        }
    }

    // Obsidian `![[image.png]]` or bare `![](image.png)` embeds often live inside
    // `attachment/` / `assets/` or an ancestor/sibling folder within the vault.
    let is_single_name = candidate.components().count() == 1
        && matches!(candidate.components().next(), Some(std::path::Component::Normal(_)));
    if is_single_name {
        let file_name = candidate.file_name()?.to_string_lossy().to_string();
        for extra in extra_dirs {
            if let Ok(ce) = std::fs::canonicalize(extra) {
                if let Some(hit) = check_confined(&ce, &ce.join(&file_name)) {
                    return Some(hit);
                }
            }
        }
        for sub in crate::files::ATTACHMENT_DIR_NAMES {
            if let Some(hit) = check_confined(&canon_base, &canon_base.join(sub).join(&file_name)) {
                return Some(hit);
            }
        }
        if let Some(hit) = find_image_in_tree(&canon_base, &canon_base, &file_name, 500, &check_confined) {
            return Some(hit);
        }

        // Walk upward through ancestor vault folders (`../attachment/img`, etc.).
        if confine_root != canon_base {
            let mut cur = canon_base.parent();
            while let Some(anc) = cur {
                if !anc.starts_with(&confine_root) {
                    break;
                }
                if let Some(hit) = check_confined(&confine_root, &anc.join(&file_name)) {
                    return Some(hit);
                }
                for sub in crate::files::ATTACHMENT_DIR_NAMES {
                    if let Some(hit) = check_confined(&confine_root, &anc.join(sub).join(&file_name)) {
                        return Some(hit);
                    }
                }
                cur = anc.parent();
            }
            if let Some(hit) = find_image_in_tree(&confine_root, &confine_root, &file_name, 3000, &check_confined) {
                return Some(hit);
            }
        } else {
            let mut cur = canon_base.parent();
            for _ in 0..3 {
                let Some(anc) = cur else { break };
                // Never climb into a filesystem root (e.g. C:\ or /).
                if anc.parent().is_none() {
                    break;
                }
                if let Some(hit) = check_confined(anc, &anc.join(&file_name)) {
                    return Some(hit);
                }
                for sub in crate::files::ATTACHMENT_DIR_NAMES {
                    if let Some(hit) = check_confined(anc, &anc.join(sub).join(&file_name)) {
                        return Some(hit);
                    }
                }
                cur = anc.parent();
            }
        }
    }
    None
}

#[cfg(test)]
fn resolve_local_image_in_workspace(
    base: &std::path::Path,
    workspace_root: Option<&std::path::Path>,
    raw_src: &str,
) -> Option<(Vec<u8>, &'static str)> {
    resolve_local_image_in_workspace_with_extras(base, workspace_root, &[], raw_src)
}

fn resolve_local_image_in_workspace_with_extras(
    base: &std::path::Path,
    workspace_root: Option<&std::path::Path>,
    extra_dirs: &[PathBuf],
    raw_src: &str,
) -> Option<(Vec<u8>, &'static str)> {
    let (full, mime) =
        resolve_local_image_path_with_extras(base, workspace_root, extra_dirs, raw_src)?;
    let bytes = std::fs::read(&full).ok()?;
    Some((bytes, mime))
}

fn find_image_in_tree<T, F>(
    confine_root: &std::path::Path,
    start_dir: &std::path::Path,
    file_name: &str,
    max_entries: usize,
    check_confined: &F,
) -> Option<T>
where
    F: Fn(&std::path::Path, &std::path::Path) -> Option<T>,
{
    let mut stack = vec![start_dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            seen += 1;
            if seen > max_entries {
                return None;
            }
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if name_str.eq_ignore_ascii_case(file_name) {
                if let Some(hit) = check_confined(confine_root, &path) {
                    return Some(hit);
                }
            }
        }
    }
    None
}

fn handle(mut stream: TcpStream, session: Arc<Mutex<Session>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);

    let request_line = match read_bounded_line(&mut reader, MAX_HEADER_LINE) {
        Ok(Some(line)) => line,
        Ok(None) => return Ok(()),
        Err(_) => {
            write_response(&mut stream, 400, "text/plain; charset=utf-8", "request line too long")?;
            return Ok(());
        }
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let path = parts.next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    let mut host_ok = true;
    let mut origin_ok = true;
    let mut req_token: Option<String> = None;
    let mut req_referer = String::new();
    let mut header_count = 0usize;

    loop {
        header_count += 1;
        if header_count > MAX_HEADERS {
            write_response(&mut stream, 400, "text/plain; charset=utf-8", "too many headers")?;
            return Ok(());
        }
        let header = match read_bounded_line(&mut reader, MAX_HEADER_LINE) {
            Ok(Some(h)) => h,
            Ok(None) => break,
            Err(_) => {
                write_response(&mut stream, 400, "text/plain; charset=utf-8", "header too long")?;
                return Ok(());
            }
        };
        let h = header.trim();
        if h.is_empty() {
            break;
        }
        let lower = h.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("content-length:") {
            content_length = rest.trim().parse().unwrap_or(0);
        } else if let Some(rest) = lower.strip_prefix("host:") {
            host_ok = is_local_host(rest);
        } else if let Some(rest) = lower.strip_prefix("origin:") {
            origin_ok = is_local_origin(rest);
        } else if let Some(rest) = lower.strip_prefix("referer:") {
            req_referer = rest.trim().to_string();
        } else if lower.starts_with("x-mdrs-token:") {
            if let Some((_, val)) = h.split_once(':') {
                req_token = Some(val.trim().to_string());
            }
        }
    }

    if !host_ok || !origin_ok {
        write_response(&mut stream, 403, "application/json", r#"{"error":"forbidden origin or host"}"#)?;
        return Ok(());
    }

    if content_length > MAX_BODY_BYTES {
        write_response(&mut stream, 413, "application/json", r#"{"error":"payload too large"}"#)?;
        return Ok(());
    }

    let mut raw = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut raw)?;
    }
    let body = String::from_utf8_lossy(&raw).to_string();

    if method == "POST" {
        let expected = lock_session(&session).token.clone();
        if req_token.as_deref() != Some(expected.as_str()) {
            write_response(&mut stream, 403, "application/json", r#"{"error":"invalid or missing session token"}"#)?;
            return Ok(());
        }
    }

    // Binary assets are served before routing so the JSON path stays text-only.
    if method == "GET" {
        let (clean, query) = match path.split_once('?') {
            Some((p, q)) => (p, q),
            None => (path.as_str(), ""),
        };
        #[cfg(not(target_os = "android"))]
        if clean == "/vendor/mermaid.min.js" {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/javascript; charset=utf-8\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nCache-Control: max-age=31536000\r\nConnection: close\r\n\r\n",
                MERMAID_JS_GZ.len()
            );
            stream.write_all(head.as_bytes())?;
            stream.write_all(MERMAID_JS_GZ)?;
            stream.flush()?;
            return Ok(());
        }
        if let Some(name) = clean.strip_prefix("/vendor/fonts/") {
            if let Some(bytes) = font_bytes(name) {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: font/woff2\r\nContent-Length: {}\r\nCache-Control: max-age=31536000\r\nConnection: close\r\n\r\n",
                    bytes.len()
                );
                stream.write_all(head.as_bytes())?;
                stream.write_all(bytes)?;
                stream.flush()?;
                return Ok(());
            }
        }
        let img_target = if clean == "/api/asset" {
            query
                .split('&')
                .find_map(|kv| kv.strip_prefix("path="))
                .map(decode_percent)
        } else if !clean.starts_with("/api/pdf-stage/")
            && !matches!(
                clean,
                "/" | "/index.html" | "/app.css" | "/app.js" | "/vendor/katex.min.js" | "/vendor/katex.min.css" | "/vendor/hljs.min.js" | "/vendor/mermaid.min.js" | "/api/boot"
            )
        {
            Some(clean.trim_start_matches('/').to_string())
        } else {
            None
        };
        if let Some(rel) = img_target {
            let stage_tok = req_referer
                .split("/api/pdf-stage/")
                .nth(1)
                .map(|s| s.split(['?', '#']).next().unwrap_or(s).trim().to_string());
            let (base, workspace_root, extras) = {
                let s = lock_session(&session);
                if let Some(ref entry) = stage_tok.as_deref().and_then(|t| s.pdf_stage.get(t)) {
                    (
                        entry.base_dir.clone(),
                        entry.workspace_root.clone(),
                        s.custom_image_dirs.clone(),
                    )
                } else {
                    (
                        doc_base_dir(&s),
                        s.workspace_root.clone(),
                        s.custom_image_dirs.clone(),
                    )
                }
            };
            if let Some((bytes, mime)) = resolve_local_image_in_workspace_with_extras(
                &base,
                workspace_root.as_deref(),
                &extras,
                &rel,
            ) {
                // no-sniff stops the browser from second-guessing the type.
                // An SVG served from this origin would otherwise run its own
                // script with full access to /api/*: sandbox + script-src none
                // keeps it a picture even when the user navigates to it.
                let guard = if mime == "image/svg+xml" {
                    "X-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; sandbox\r\n"
                } else {
                    "X-Content-Type-Options: nosniff\r\n"
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\n{}Connection: close\r\n\r\n",
                    mime,
                    bytes.len(),
                    guard
                );
                stream.write_all(head.as_bytes())?;
                stream.write_all(&bytes)?;
                stream.flush()?;
                return Ok(());
            }
        }
    }

    let (status, ctype, payload) = route(&method, &path, &body, &session);
    write_response(&mut stream, status, ctype, &payload)
}

fn write_response(stream: &mut TcpStream, status: u16, ctype: &str, payload: &str) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        status,
        status_text(status),
        ctype,
        payload.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(payload.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

pub(crate) fn route(method: &str, path: &str, body: &str, session: &Arc<Mutex<Session>>) -> (u16, &'static str, String) {
    let path = path.split('?').next().unwrap_or("/");
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => (200, "text/html; charset=utf-8", INDEX_HTML.to_string()),
        ("GET", "/app.css") => (200, "text/css; charset=utf-8", APP_CSS.to_string()),
        ("GET", "/app.js") => (200, "application/javascript; charset=utf-8", APP_JS.to_string()),
        ("GET", "/vendor/katex.min.js") => (200, "application/javascript; charset=utf-8", KATEX_JS.to_string()),
        ("GET", "/vendor/katex.min.css") => (200, "text/css; charset=utf-8", KATEX_CSS.to_string()),
        ("GET", "/vendor/hljs.min.js") => (200, "application/javascript; charset=utf-8", HLJS_JS.to_string()),
        ("GET", "/api/boot") => {
            let s = lock_session(&session);
            let mut payload = s.snapshot(None);
            let draft_key = crate::draft::key(s.engine.path().map(|p| p.display().to_string()).as_deref());
            let draft = crate::draft::load(&draft_key).filter(|t| t != s.engine.text());
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("version".into(), serde_json::json!(crate::version::VERSION));
                obj.insert("repo".into(), serde_json::json!(crate::version::REPO));
                // The shell paints the settings rows from boot, so the first
                // frame already shows the saved retention choice.
                obj.insert("prefs".into(), serde_json::json!(crate::prefs::load()));
                obj.insert("pins".into(), serde_json::json!(crate::pins::list()));
                if let Some(text) = draft {
                    obj.insert("draft".into(), serde_json::json!(text));
                }
            }
            (200, "application/json", payload.to_string())
        }
        ("GET", "/api/update") | ("POST", "/api/update") => (
            200,
            "application/json",
            crate::update::check(),
        ),
        ("POST", "/api/edit") => with_json(body, |v| {
            let text = v.get("text").and_then(Value::as_str).unwrap_or("");
            let active = active_of(&v);
            let mut s = lock_session(&session);
            s.engine.apply(text);
            let (from, to, windowed) = window_of(&v, &s);
            if windowed {
                let view = s.view_window_json(active, from, to, WINDOW_MARGIN);
                let payload = json!({ "view": view, "state": s.state_json(), "source": s.source });
                return (200, "application/json", payload.to_string());
            }
            (200, "application/json", s.edit_response(active).to_string())
        }),

        ("POST", "/api/meta") => with_json(body, |v| {
            let active = active_of(&v);
            let s = lock_session(&session);
            (200, "application/json", s.meta_json(active).to_string())
        }),
        ("POST", "/api/mode/toggle") => with_json(body, |v| {
            let active = active_of(&v);
            let mut s = lock_session(&session);
            s.source = !s.source;
            (200, "application/json", s.snapshot(active).to_string())
        }),
        ("POST", "/api/mode") => with_json(body, |v| {
            let source = v.get("source").and_then(Value::as_bool).unwrap_or(false);
            let active = active_of(&v);
            let mut s = lock_session(&session);
            s.source = source;
            (200, "application/json", s.snapshot(active).to_string())
        }),
        ("POST", "/api/view") => with_json(body, |v| {
            let active = active_of(&v);
            let s = lock_session(&session);
            let (from, to, windowed) = window_of(&v, &s);
            let view = if windowed {
                s.view_window_json(active, from, to, WINDOW_MARGIN)
            } else {
                s.view_json(active)
            };
            let payload = json!({ "view": view, "state": s.state_json() });
            (200, "application/json", payload.to_string())
        }),
        ("POST", "/api/undo") => with_json(body, |v| {
            let active = active_of(&v);
            let mut s = lock_session(&session);
            match s.engine.undo() {
                Some(text) => snapshot_of(&s, &text, active),
                None => (200, "application/json", json!({ "text": Value::Null }).to_string()),
            }
        }),
        ("POST", "/api/redo") => with_json(body, |v| {
            let active = active_of(&v);
            let mut s = lock_session(&session);
            match s.engine.redo() {
                Some(text) => snapshot_of(&s, &text, active),
                None => (200, "application/json", json!({ "text": Value::Null }).to_string()),
            }
        }),
        ("POST", "/api/open") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let mut s = lock_session(&session);
            // already open somewhere? just focus it
            if let Some(index) = s.find_open_tab(path) {
                s.switch_to(index);
                return (200, "application/json", s.snapshot(Some(0)).to_string());
            }
            match Engine::open(PathBuf::from(path)) {
                Ok(e) => {
                    let blank = s.engine.path().is_none() && s.engine.text().trim().is_empty();
                    if blank {
                        s.engine = e;
                        s.snapshots.clear();
                    } else {
                        s.new_tab(e);
                    }
                    s.refresh_disk_stamp();
                    s.hydrate_history();
                    s.record_snapshot();
                    s.remember_recent(path);
                    (200, "application/json", s.snapshot(Some(0)).to_string())
                }
                Err(err) => (400, "application/json", json!({ "error": err.to_string() }).to_string()),
            }
        }),
        ("POST", "/api/save") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).map(PathBuf::from);
            let no_overwrite = v.get("noOverwrite").and_then(Value::as_bool) == Some(true);
            let mut s = lock_session(&session);
            let old_path_str = s.engine.path().map(|p| p.display().to_string());
            if no_overwrite {
                if let Some(ref dest) = path {
                    let same_doc = old_path_str
                        .as_deref()
                        .map(|op| Session::norm_cmp_path(std::path::Path::new(op)) == Session::norm_cmp_path(dest))
                        .unwrap_or(false);
                    if !same_doc && dest.exists() {
                        return (409, "application/json", json!({ "error": "目标文件已存在，请换一个文件名" }).to_string());
                    }
                }
            }
            let draft_before = old_path_str
                .as_deref()
                .map(|p| crate::draft::key(Some(p)))
                .unwrap_or_else(|| crate::draft::key(None));
            match s.engine.save(path.as_deref()) {
                Ok(p) => {
                    let new_path_str = p.display().to_string();
                    let changed_path = old_path_str
                        .as_deref()
                        .map(|op| Session::norm_cmp_path(std::path::Path::new(op)) != Session::norm_cmp_path(&p))
                        .unwrap_or(true);
                    if changed_path {
                        // Drop duplicate parked tab if Save-As targets an already-parked file.
                        let norm_new = Session::norm_cmp_path(&p);
                        let mut i = s.parked.len();
                        while i > 0 {
                            i -= 1;
                            if i == s.active {
                                continue;
                            }
                            let dup = s.parked[i]
                                .as_ref()
                                .and_then(|pk| pk.engine.path())
                                .map(|pp| Session::norm_cmp_path(pp) == norm_new)
                                .unwrap_or(false);
                            if dup {
                                s.parked.remove(i);
                                if s.active > i {
                                    s.active -= 1;
                                }
                            }
                        }
                        s.hydrate_history();
                    }
                    s.refresh_disk_stamp();
                    s.record_snapshot();
                    s.remember_recent(&new_path_str);
                    let key = crate::draft::key(Some(&new_path_str));
                    crate::draft::clear(&key);
                    if key != draft_before {
                        crate::draft::clear(&draft_before);
                    }
                    (
                        200,
                        "application/json",
                        json!({ "saved": new_path_str, "state": s.state_json(), "tabs": s.tabs_json() }).to_string(),
                    )
                }
                Err(err) => (400, "application/json", json!({ "error": err.to_string() }).to_string()),
            }
        }),
        // The embedded shell writes SAF documents itself and reports success
        // here; without it the engine never learns the text reached the disk.
        ("POST", "/api/mark-saved") => {
            let new_path = serde_json::from_str::<Value>(body)
                .ok()
                .and_then(|v| v.get("path").and_then(Value::as_str).map(|p| p.trim().to_string()))
                .filter(|p| !p.is_empty());
            let mut s = lock_session(&session);
            let old_key = crate::draft::key(s.engine.path().map(|p| p.display().to_string()).as_deref());
            if let Some(p) = new_path {
                if p != s.doc_identity() {
                    s.engine.set_path_preserving_state(Some(PathBuf::from(&p)));
                    s.hydrate_history();
                }
            }
            let new_key = crate::draft::key(s.engine.path().map(|p| p.display().to_string()).as_deref());
            crate::draft::clear(&new_key);
            if new_key != old_key {
                crate::draft::clear(&old_key);
            }
            s.engine.mark_saved();
            s.record_snapshot();
            (200, "application/json", json!({ "state": s.state_json(), "tabs": s.tabs_json() }).to_string())
        }
        ("POST", "/api/repath") => with_json(body, |v| {
            let old_path = v.get("oldPath").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let new_path = v.get("newPath").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let mut s = lock_session(&session);
            let active_id = s.doc_identity();
            if !old_path.is_empty() && !active_id.is_empty() {
                if !new_path.is_empty() {
                    s.repath_open_tabs(old_path, new_path);
                } else {
                    s.detach_deleted_tabs(old_path);
                }
            } else if !new_path.is_empty() {
                s.engine.set_path_preserving_state(Some(PathBuf::from(new_path)));
            } else {
                s.engine.set_path_preserving_state(None);
            }
            (200, "application/json", json!({ "state": s.state_json(), "tabs": s.tabs_json() }).to_string())
        }),
        ("POST", "/api/draft") => with_json(body, |v| {
            let text = v.get("text").and_then(Value::as_str).unwrap_or("");
            let s = lock_session(&session);
            let key = crate::draft::key(s.engine.path().map(|p| p.display().to_string()).as_deref());
            crate::draft::save(&key, text);
            (200, "application/json", json!({ "ok": true }).to_string())
        }),
        ("POST", "/api/draft/discard") => {
            let s = lock_session(&session);
            let key = crate::draft::key(s.engine.path().map(|p| p.display().to_string()).as_deref());
            crate::draft::clear(&key);
            (200, "application/json", json!({ "ok": true }).to_string())
        }
        ("POST", "/api/tabs") => {
            let s = lock_session(&session);
            (200, "application/json", s.tabs_json().to_string())
        }
        ("POST", "/api/tab/new") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let mut s = lock_session(&session);
            if !path.is_empty() {
                if let Some(index) = s.find_open_tab(path) {
                    s.switch_to(index);
                    return (200, "application/json", s.snapshot(Some(0)).to_string());
                }
            }
            let engine = if path.is_empty() {
                Engine::new("")
            } else {
                match Engine::open(PathBuf::from(path)) {
                    Ok(e) => e,
                    Err(err) => {
                        return (400, "application/json", json!({ "error": err.to_string() }).to_string())
                    }
                }
            };
            s.new_tab(engine);
            if !path.is_empty() {
                s.hydrate_history();
                s.record_snapshot();
                s.remember_recent(path);
            }
            (200, "application/json", s.snapshot(Some(0)).to_string())
        }),
        ("POST", "/api/tab/select") => with_json(body, |v| {
            let index = v.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            let mut s = lock_session(&session);
            s.switch_to(index);
            if let Some(p) = s.engine.path().map(|p| p.display().to_string()) {
                s.remember_recent(&p);
            }
            (200, "application/json", s.snapshot(Some(0)).to_string())
        }),
        ("POST", "/api/tab/close") => with_json(body, |v| {
            let index = v.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            let mut s = lock_session(&session);
            s.close_tab(index);
            if let Some(p) = s.engine.path().map(|p| p.display().to_string()) {
                s.remember_recent(&p);
            }
            (200, "application/json", s.snapshot(Some(0)).to_string())
        }),
        ("GET", "/api/recent") | ("POST", "/api/recent") => {
            let s = lock_session(&session);
            (200, "application/json", json!({ "recent": s.recent }).to_string())
        }
        ("POST", "/api/snapshots") => {
            let s = lock_session(&session);
            let list: Vec<Value> = s
                .snapshots
                .iter()
                .rev()
                .map(|e| {
                    let first = e
                        .text
                        .lines()
                        .map(|l| l.trim())
                        .find(|l| !l.is_empty())
                        .unwrap_or("");
                    let cleaned_raw = first.trim_start_matches(['#', '>', '-', '*', ' ']).trim();
                    let stripped = cleaned_raw
                        .replace("**", "")
                        .replace("__", "")
                        .replace("~~", "")
                        .replace('`', "");
                    let cleaned = stripped.trim_matches('*').trim();
                    let mut preview: String = cleaned.chars().take(48).collect();
                    if cleaned.chars().count() > 48 {
                        preview.push('…');
                    }
                    json!({
                        "id": e.id,
                        "time": e.time,
                        "lines": e.lines,
                        "chars": e.chars,
                        "preview": preview,
                    })
                })
                .collect();
            (
                200,
                "application/json",
                json!({
                    "docPath": s.doc_identity(),
                    "docTitle": Session::doc_title(&s.engine),
                    "snapshots": list,
                })
                .to_string(),
            )
        }
        ("POST", "/api/snapshots/restore") => with_json(body, |v| {
            let id = v.get("id").and_then(Value::as_u64).unwrap_or(0);
            let req_doc = v.get("docPath").and_then(Value::as_str);
            let mut s = lock_session(&session);
            if let Some(expected) = req_doc {
                if expected != s.doc_identity() {
                    return (
                        400,
                        "application/json",
                        json!({ "error": "当前文档已切换，请重新打开版本历史" }).to_string(),
                    );
                }
            }
            let found = s.snapshots.iter().find(|e| e.id == id).map(|e| e.text.clone());
            match found {
                Some(text) => {
                    if s.engine.text() != text {
                        s.record_snapshot();
                    }
                    s.engine.apply(&text);
                    (200, "application/json", s.snapshot(Some(0)).to_string())
                }
                None => (400, "application/json", json!({ "error": "找不到该历史版本" }).to_string()),
            }
        }),
        ("POST", "/api/fs/wikilink") => with_json(body, |v| {
            let target = v.get("target").and_then(Value::as_str).unwrap_or("");
            let folder = v.get("folder").and_then(Value::as_str).unwrap_or("");
            let mut s = lock_session(&session);
            if s.engine.dirty() {
                if let Some(cur) = s.engine.path().map(|p| p.to_path_buf()) {
                    if s.engine.save(Some(&cur)).is_ok() {
                        crate::draft::clear(&crate::draft::key(Some(&cur.display().to_string())));
                        s.record_snapshot();
                    }
                }
            }
            let base = doc_base_dir(&s);
            match crate::files::resolve_wikilink(folder, &base, target) {
                Ok(p) => {
                    let p_str = p.display().to_string();
                    if let Some(index) = s.find_open_tab(&p_str) {
                        s.switch_to(index);
                        return (200, "application/json", s.snapshot(Some(0)).to_string());
                    }
                    match Engine::open(&p) {
                        Ok(e) => {
                            let blank = s.engine.path().is_none() && s.engine.text().trim().is_empty();
                            if blank {
                                s.engine = e;
                                s.snapshots.clear();
                            } else {
                                s.new_tab(e);
                            }
                            s.refresh_disk_stamp();
                            s.hydrate_history();
                            s.record_snapshot();
                            s.remember_recent(&p_str);
                            (200, "application/json", s.snapshot(Some(0)).to_string())
                        }
                        Err(err) => (400, "application/json", json!({ "error": err.to_string() }).to_string()),
                    }
                }
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/assets/clean") => {
            let v: Value = if body.trim().is_empty() {
                Value::Null
            } else {
                match serde_json::from_str(body) {
                    Ok(v) => v,
                    Err(e) => {
                        return (400, "application/json", json!({ "error": format!("JSON 解析失败: {}", e) }).to_string());
                    }
                }
            };
            let custom_path = v
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty());
            let notes_root_arg = v
                .get("notesRoot")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty());
            let attachment_dirs: Option<Vec<String>> = v
                .get("attachmentDirs")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                });
            let trash_dir: Option<&str> = match v.get("trashDir") {
                Some(val) => val.as_str().map(str::trim).filter(|s| !s.is_empty()),
                None => Some(".trash"),
            };
            let permanent_delete = v
                .get("permanentDelete")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let (base, ws, in_memory_texts) = {
                let s = lock_session(&session);
                let mut texts = vec![s.engine.text().to_string()];
                for slot in &s.parked {
                    if let Some(p) = slot.as_ref() {
                        texts.push(p.engine.text().to_string());
                    }
                }
                (doc_base_dir(&s), s.workspace_root.clone(), texts)
            };
            let extra_refs: Vec<&str> = in_memory_texts.iter().map(|t| t.as_str()).collect();
            let target = custom_path
                .map(PathBuf::from)
                .or_else(|| ws.clone())
                .unwrap_or_else(|| base.clone());
            let notes_hint = notes_root_arg.map(PathBuf::from).or(ws).or(Some(base));
            match crate::files::clean_unused_assets_with_options(
                &target,
                crate::files::CleanOptions {
                    notes_root_hint: notes_hint.as_deref(),
                    attachment_dirs: attachment_dirs.as_deref(),
                    trash_dir,
                    permanent_delete,
                    extra_md_texts: &extra_refs,
                },
            ) {
                Ok(res) => (
                    200,
                    "application/json",
                    json!({
                        "removed": res.removed,
                        "scannedDirs": res.scanned_dirs,
                        "notesRoot": res.notes_root,
                        "trashDir": res.trash_dir,
                        "permanentlyDeleted": res.permanently_deleted,
                        "targetPath": crate::files::clean_display_path(&target)
                    })
                    .to_string(),
                ),
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }
        ("POST", "/api/assets/refs") => with_json(body, |v| {
            let img_path = v
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let root_arg = v
                .get("root")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty());
            if img_path.is_empty() {
                return (400, "application/json", json!({ "error": "缺少图片路径" }).to_string());
            }
            let (base, ws) = {
                let s = lock_session(&session);
                (doc_base_dir(&s), s.workspace_root.clone())
            };
            let p_img = std::path::Path::new(img_path);
            let parent_hint = p_img.parent().and_then(|parent| {
                let is_att = parent
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| {
                        let lower = n.to_ascii_lowercase();
                        crate::files::ATTACHMENT_DIR_NAMES.contains(&lower.as_str())
                    });
                let has_md = std::fs::read_dir(parent)
                    .ok()
                    .map(|rd| rd.flatten().any(|e| crate::files::is_markdown(&e.path())))
                    .unwrap_or(false);
                let candidate = if is_att || !has_md { parent.parent().unwrap_or(parent) } else { parent };
                if candidate.is_dir() && candidate.parent().is_some() {
                    Some(candidate.to_path_buf())
                } else {
                    None
                }
            });
            let search_root = root_arg
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .or_else(|| ws.filter(|p| p.is_dir()))
                .or(parent_hint)
                .unwrap_or(base);
            let refs = crate::files::find_image_references(img_path, &search_root);
            (
                200,
                "application/json",
                json!({
                    "refs": refs,
                    "searchRoot": crate::files::clean_display_path(&search_root)
                })
                .to_string(),
            )
        }),
        ("POST", "/api/assets/locate") => with_json(body, |v| {
            let src = v
                .get("src")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let root_arg = v
                .get("root")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty());
            if src.is_empty() {
                return (200, "application/json", json!({ "path": "" }).to_string());
            }
            let (base, ws, extras) = {
                let s = lock_session(&session);
                (doc_base_dir(&s), s.workspace_root.clone(), s.custom_image_dirs.clone())
            };
            let effective_ws = root_arg.map(PathBuf::from).filter(|p| p.is_dir()).or(ws);
            let located = resolve_local_image_path_with_extras(&base, effective_ws.as_deref(), &extras, src)
                .map(|(p, _)| crate::files::clean_display_path(&p))
                .unwrap_or_default();
            (200, "application/json", json!({ "path": located }).to_string())
        }),
        ("POST", "/api/fs/watch") => {
            let auto_reload = serde_json::from_str::<Value>(body)
                .ok()
                .and_then(|v| v.get("autoReload").and_then(Value::as_bool))
                .unwrap_or(true);
            let mut s = lock_session(&session);
            let Some(path) = s.engine.path().map(|p| p.to_path_buf()) else {
                return (200, "application/json", json!({ "changed": false }).to_string());
            };
            let path_str = path.display().to_string();
            if path_str.contains("://") {
                return (200, "application/json", json!({ "changed": false }).to_string());
            }
            let Some(cur_stamp) = read_disk_stamp(Some(&path)) else {
                return (
                    200,
                    "application/json",
                    json!({
                        "changed": true,
                        "deleted": true,
                        "dirty": s.engine.dirty(),
                        "path": path_str,
                    })
                    .to_string(),
                );
            };
            if s.disk_stamp == Some(cur_stamp) {
                return (200, "application/json", json!({ "changed": false }).to_string());
            }
            let disk_text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(_) => return (200, "application/json", json!({ "changed": false }).to_string()),
            };
            if disk_text == s.engine.text() {
                s.disk_stamp = Some(cur_stamp);
                return (200, "application/json", json!({ "changed": false }).to_string());
            }
            if !s.engine.dirty() && auto_reload {
                s.record_snapshot();
                s.engine.apply(&disk_text);
                s.engine.mark_saved();
                s.disk_stamp = Some(cur_stamp);
                crate::draft::clear(&crate::draft::key(Some(&path_str)));
                let mut payload = s.snapshot(None);
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("changed".into(), json!(true));
                    obj.insert("reloaded".into(), json!(true));
                    obj.insert("deleted".into(), json!(false));
                }
                return (200, "application/json", payload.to_string());
            }
            (
                200,
                "application/json",
                json!({
                    "changed": true,
                    "conflict": true,
                    "deleted": false,
                    "dirty": s.engine.dirty(),
                    "diskBytes": cur_stamp.len,
                    "path": path_str,
                })
                .to_string(),
            )
        }
        ("POST", "/api/fs/reload") => with_json(body, |v| {
            let action = v.get("action").and_then(Value::as_str).unwrap_or("reload");
            let mut s = lock_session(&session);
            let Some(path) = s.engine.path().map(|p| p.to_path_buf()) else {
                return (400, "application/json", json!({ "error": "当前文档未关联本地文件" }).to_string());
            };
            let path_str = path.display().to_string();
            if action == "keep" {
                s.refresh_disk_stamp();
                return (
                    200,
                    "application/json",
                    json!({ "kept": true, "state": s.state_json() }).to_string(),
                );
            }
            let disk_text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    return (
                        400,
                        "application/json",
                        json!({ "error": format!("读取磁盘文件失败: {}", e) }).to_string(),
                    );
                }
            };
            if s.engine.text() != disk_text {
                s.record_snapshot();
            }
            s.engine.apply(&disk_text);
            s.engine.mark_saved();
            s.refresh_disk_stamp();
            crate::draft::clear(&crate::draft::key(Some(&path_str)));
            let mut payload = s.snapshot(Some(0));
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("reloaded".into(), json!(true));
            }
            (200, "application/json", payload.to_string())
        }),
        ("POST", "/api/fs/backlinks") => {
            let root_arg = serde_json::from_str::<Value>(body)
                .ok()
                .and_then(|v| v.get("root").and_then(Value::as_str).map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty());
            let (doc_path, search_root) = {
                let s = lock_session(&session);
                let doc = s
                    .engine
                    .path()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let root = root_arg
                    .map(PathBuf::from)
                    .filter(|p| p.is_dir())
                    .or_else(|| s.workspace_root.clone().filter(|p| p.is_dir()))
                    .unwrap_or_else(|| doc_base_dir(&s));
                (doc, root)
            };
            let backlinks = crate::files::find_backlinks(&doc_path, &search_root);
            (
                200,
                "application/json",
                json!({
                    "target": doc_path,
                    "root": crate::files::clean_display_path(&search_root),
                    "backlinks": backlinks,
                })
                .to_string(),
            )
        }
        ("POST", "/api/fs/list") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let is_root = v.get("isRoot").and_then(Value::as_bool) == Some(true);
            let include_images = v.get("includeImages").and_then(Value::as_bool) == Some(true);
            match crate::files::list_dir_with_images(path, include_images) {
                Ok((dirs, files)) => {
                    if is_root {
                        lock_session(&session).workspace_root =
                            std::fs::canonicalize(path).ok().or_else(|| Some(PathBuf::from(path)));
                    }
                    (
                        200,
                        "application/json",
                        json!({ "path": path, "dirs": dirs, "files": files }).to_string(),
                    )
                }
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/fs/new") => with_json(body, |v| {
            let dir = v.get("dir").and_then(Value::as_str).unwrap_or("");
            let name = v.get("name").and_then(Value::as_str).unwrap_or("");
            let is_dir = v.get("kind").and_then(Value::as_str) == Some("dir");
            match crate::files::create(dir, name, is_dir) {
                Ok(path) => (200, "application/json", json!({ "path": path }).to_string()),
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/fs/rename") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let name = v.get("name").and_then(Value::as_str).unwrap_or("");
            let old_canon = crate::history::canonical_doc(path);
            match crate::files::rename(path, name) {
                Ok(next) => {
                    crate::pins::repath(path, &next);
                    let mut s = lock_session(&session);
                    if !old_canon.is_empty() {
                        crate::history::migrate(&old_canon, &next);
                    }
                    s.repath_open_tabs(path, &next);
                    (200, "application/json", json!({ "path": next, "state": s.state_json(), "tabs": s.tabs_json() }).to_string())
                }
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/fs/delete") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            match crate::files::delete(path) {
                Ok(trash) => {
                    crate::pins::forget(path);
                    crate::draft::clear(&crate::draft::key(Some(path)));
                    let mut s = lock_session(&session);
                    s.detach_deleted_tabs(path);
                    let norm_del = path.replace('\\', "/").trim_end_matches('/').to_lowercase();
                    s.recent.retain(|r| {
                        let nr = r.replace('\\', "/").trim_end_matches('/').to_lowercase();
                        nr != norm_del && !nr.starts_with(&(norm_del.clone() + "/"))
                    });
                    crate::recent::save(&s.recent);
                    (200, "application/json", json!({ "trash": trash, "state": s.state_json(), "tabs": s.tabs_json() }).to_string())
                }
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/fs/move") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let dir = v.get("dir").and_then(Value::as_str).unwrap_or("");
            let old_canon = crate::history::canonical_doc(path);
            match crate::files::move_to(path, dir) {
                Ok(next) => {
                    crate::pins::repath(path, &next);
                    let mut s = lock_session(&session);
                    if !old_canon.is_empty() {
                        crate::history::migrate(&old_canon, &next);
                    }
                    s.repath_open_tabs(path, &next);
                    (200, "application/json", json!({ "path": next, "state": s.state_json(), "tabs": s.tabs_json() }).to_string())
                }
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("GET", "/api/trash") | ("POST", "/api/trash") => (
            200,
            "application/json",
            json!({ "items": crate::files::list_trash() }).to_string(),
        ),
        ("POST", "/api/trash/restore") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let dir = v.get("dir").and_then(Value::as_str).unwrap_or("");
            match crate::files::restore(path, dir) {
                Ok(next) => (200, "application/json", json!({ "path": next }).to_string()),
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/trash/empty") => (
            200,
            "application/json",
            json!({ "removed": crate::files::empty_trash() }).to_string(),
        ),
        ("POST", "/api/pin") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let pinned = v.get("pinned").and_then(Value::as_bool).unwrap_or(false);
            crate::pins::set_pinned(path, pinned);
            // report what is actually stored: an empty path is refused above
            // rather than silently "pinned"
            (
                200,
                "application/json",
                json!({ "pinned": crate::pins::is_pinned(path), "pins": crate::pins::list() }).to_string(),
            )
        }),
        ("GET", "/api/pins") | ("POST", "/api/pins") => (
            200,
            "application/json",
            json!({ "pins": crate::pins::list() }).to_string(),
        ),
        ("GET", "/api/prefs") => (
            200,
            "application/json",
            json!({ "prefs": crate::prefs::load() }).to_string(),
        ),
        ("POST", "/api/prefs") => with_json(body, |v| {
            let mut prefs = crate::prefs::load();
            if let Some(raw) = v.get("trashKeepDays").and_then(Value::as_u64) {
                prefs.trash_keep_days = raw as u32;
            }
            prefs = prefs.normalized();
            match crate::prefs::save(&prefs) {
                Ok(()) => (
                    200,
                    "application/json",
                    json!({ "prefs": prefs, "path": crate::prefs::path().display().to_string() }).to_string(),
                ),
                Err(e) => (
                    500,
                    "application/json",
                    json!({ "error": format!("写入失败: {}", e), "prefs": prefs }).to_string(),
                ),
            }
        }),
        ("POST", "/api/fs/find") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let q = v.get("q").and_then(Value::as_str).unwrap_or("");
            let limit = v.get("limit").and_then(Value::as_u64).unwrap_or(200) as usize;
            let files = crate::files::find(path, q, limit);
            (200, "application/json", json!({ "files": files }).to_string())
        }),
        ("POST", "/api/fs/create") => with_json(body, |v| {
            let dir = v.get("dir").and_then(Value::as_str).unwrap_or("");
            let name = v.get("name").and_then(Value::as_str).unwrap_or("");
            match crate::files::create_file(dir, name) {
                Ok(p) => (200, "application/json", json!({ "path": p.display().to_string() }).to_string()),
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/image/save-dir") => with_json(body, |v| {
            let save_mode = v
                .get("saveMode")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("auto");
            let save_dir = v
                .get("saveDir")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let ws_arg = v
                .get("workspaceRoot")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let (base, ws) = {
                let s = lock_session(&session);
                (doc_base_dir(&s), s.workspace_root.clone())
            };
            let effective_ws = ws_arg.map(PathBuf::from).filter(|p| p.is_dir()).or(ws);
            match resolve_image_save_dir(&base, effective_ws.as_deref(), save_mode, save_dir) {
                Ok(dir) => (
                    200,
                    "application/json",
                    json!({
                        "dir": crate::files::clean_display_path(&dir),
                        "relDir": relative_posix_path(&base, &dir).unwrap_or_default()
                    })
                    .to_string(),
                ),
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/image/save") => with_json(body, |v| {
            let data = v.get("data").and_then(Value::as_str).unwrap_or("");
            let raw_name = v.get("name").and_then(Value::as_str).unwrap_or("image.png");
            let custom_file_name = v
                .get("fileName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let save_mode = v
                .get("saveMode")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let save_dir = v
                .get("saveDir")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let ws_arg = v
                .get("workspaceRoot")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let link_style = v
                .get("linkStyle")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("markdown");
            let b64 = match data.split_once(";base64,") {
                Some((_, b)) => b,
                None => data,
            };
            let bytes = match decode_base64(b64) {
                Some(b) if !b.is_empty() => b,
                _ => return (400, "application/json", json!({ "error": "无效的图片数据" }).to_string()),
            };
            let ext = sniff_image_ext(&bytes).unwrap_or_else(|| {
                std::path::Path::new(raw_name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .filter(|e| image_mime(e).is_some())
                    .unwrap_or("png")
            });
            let (base, ws) = {
                let s = lock_session(&session);
                (doc_base_dir(&s), s.workspace_root.clone())
            };
            let effective_ws = ws_arg.map(PathBuf::from).filter(|p| p.is_dir()).or(ws);
            let use_legacy = custom_file_name.is_none() && save_mode.is_none() && save_dir.is_empty();
            let target_dir = if use_legacy {
                base.join("assets")
            } else {
                match resolve_image_save_dir(
                    &base,
                    effective_ws.as_deref(),
                    save_mode.unwrap_or("auto"),
                    save_dir,
                ) {
                    Ok(d) => d,
                    Err(e) => return (400, "application/json", json!({ "error": e }).to_string()),
                }
            };
            if save_mode == Some("custom") {
                let mut s = lock_session(&session);
                if !s.custom_image_dirs.contains(&target_dir) {
                    s.custom_image_dirs.push(target_dir.clone());
                    if s.custom_image_dirs.len() > 16 {
                        s.custom_image_dirs.remove(0);
                    }
                }
            }
            if let Err(e) = std::fs::create_dir_all(&target_dir) {
                return (
                    500,
                    "application/json",
                    json!({ "error": format!("无法创建图片目录: {}", e) }).to_string(),
                );
            }
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let base_stem = if let Some(raw_fn) = custom_file_name {
                let raw_stem = std::path::Path::new(raw_fn)
                    .extension()
                    .and_then(|e| e.to_str())
                    .filter(|e| image_mime(e).is_some())
                    .and_then(|e| raw_fn.strip_suffix(&format!(".{}", e)).or_else(|| {
                        std::path::Path::new(raw_fn).file_stem().and_then(|s| s.to_str())
                    }))
                    .unwrap_or(raw_fn);
                let mut stem = sanitize_image_stem(raw_stem).replace(']', "-");
                if stem.is_empty() {
                    stem = format!("img-{}", ts);
                }
                stem
            } else {
                format!("img-{}", ts)
            };
            let mut created_opt: Option<(String, PathBuf, std::fs::File)> = None;
            let mut last_err: Option<std::io::Error> = None;
            for seq in 0usize..1000 {
                let cand = if seq == 0 {
                    format!("{}.{}", base_stem, ext)
                } else {
                    format!("{}-{}.{}", base_stem, seq, ext)
                };
                let p = target_dir.join(&cand);
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&p)
                {
                    Ok(f) => {
                        created_opt = Some((cand, p, f));
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        last_err = Some(e);
                        break;
                    }
                }
            }
            let Some((final_name, full_path, mut file)) = created_opt else {
                let msg = last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "文件名冲突次数过多".to_string());
                return (500, "application/json", json!({ "error": format!("保存图片失败: {}", msg) }).to_string());
            };
            if let Err(e) = file.write_all(&bytes) {
                let _ = std::fs::remove_file(&full_path);
                return (500, "application/json", json!({ "error": format!("保存图片失败: {}", e) }).to_string());
            }
            let rel = if use_legacy {
                format!("assets/{}", final_name)
            } else {
                relative_posix_path(&base, &full_path)
                    .unwrap_or_else(|| final_name.clone())
            };
            let md_url = encode_markdown_url_path(&rel);
            let (url, markdown) = if !use_legacy && link_style.eq_ignore_ascii_case("wiki") {
                (final_name.clone(), format!("![[{}]]", final_name))
            } else {
                (md_url.clone(), format!("![]({})", md_url))
            };
            (
                200,
                "application/json",
                json!({
                    "url": url,
                    "markdown": markdown,
                    "path": crate::files::clean_display_path(&full_path),
                    "dir": crate::files::clean_display_path(&target_dir),
                    "fileName": final_name
                })
                .to_string(),
            )
        }),
        ("POST", "/api/image/import-path") => with_json(body, |v| {
            let src_raw = v.get("path").and_then(Value::as_str).map(str::trim).unwrap_or("");
            if src_raw.is_empty() {
                return (400, "application/json", json!({ "error": "缺少图片路径" }).to_string());
            }
            let src_path = PathBuf::from(src_raw);
            if !src_path.is_file() || !crate::files::is_image(&src_path) {
                return (400, "application/json", json!({ "error": "不是有效的图片文件" }).to_string());
            }
            let bytes = match std::fs::read(&src_path) {
                Ok(b) if !b.is_empty() => b,
                Ok(_) => return (400, "application/json", json!({ "error": "图片文件为空" }).to_string()),
                Err(e) => return (500, "application/json", json!({ "error": format!("读取图片失败: {}", e) }).to_string()),
            };
            let raw_name = src_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("image.png");
            let ext = sniff_image_ext(&bytes).unwrap_or_else(|| {
                src_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .filter(|e| image_mime(e).is_some())
                    .unwrap_or("png")
            });
            let save_mode = v
                .get("saveMode")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("auto");
            let save_dir = v.get("saveDir").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let ws_arg = v
                .get("workspaceRoot")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let link_style = v
                .get("linkStyle")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("markdown");
            let (base, ws) = {
                let s = lock_session(&session);
                (doc_base_dir(&s), s.workspace_root.clone())
            };
            let effective_ws = ws_arg.map(PathBuf::from).filter(|p| p.is_dir()).or(ws);
            let target_dir = match resolve_image_save_dir(&base, effective_ws.as_deref(), save_mode, save_dir) {
                Ok(d) => d,
                Err(e) => return (400, "application/json", json!({ "error": e }).to_string()),
            };
            if let Err(e) = std::fs::create_dir_all(&target_dir) {
                return (500, "application/json", json!({ "error": format!("无法创建图片目录: {}", e) }).to_string());
            }
            let raw_stem = src_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(raw_name);
            let base_stem = sanitize_image_stem(raw_stem);
            let base_stem = if base_stem.is_empty() {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                format!("img-{}", ts)
            } else {
                base_stem
            };
            let mut final_name = String::new();
            let mut full_path = PathBuf::new();
            let mut created_file = None;
            let mut last_err = None;
            for seq in 0u32..10_000 {
                let cand_name = if seq == 0 {
                    format!("{}.{}", base_stem, ext)
                } else {
                    format!("{}-{}.{}", base_stem, seq, ext)
                };
                let cand_path = target_dir.join(&cand_name);
                match std::fs::OpenOptions::new().write(true).create_new(true).open(&cand_path) {
                    Ok(f) => {
                        final_name = cand_name;
                        full_path = cand_path;
                        created_file = Some(f);
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        last_err = Some(e);
                        break;
                    }
                }
            }
            let Some(mut file) = created_file else {
                let msg = last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "无法生成唯一图片文件名".to_string());
                return (500, "application/json", json!({ "error": format!("保存图片失败: {}", msg) }).to_string());
            };
            if let Err(e) = file.write_all(&bytes) {
                let _ = std::fs::remove_file(&full_path);
                return (500, "application/json", json!({ "error": format!("保存图片失败: {}", e) }).to_string());
            }
            let rel = relative_posix_path(&base, &full_path).unwrap_or_else(|| final_name.clone());
            let md_url = encode_markdown_url_path(&rel);
            let (url, markdown) = if link_style.eq_ignore_ascii_case("wiki") {
                (final_name.clone(), format!("![[{}]]", final_name))
            } else {
                (md_url.clone(), format!("![]({})", md_url))
            };
            (
                200,
                "application/json",
                json!({
                    "url": url,
                    "markdown": markdown,
                    "path": crate::files::clean_display_path(&full_path),
                    "dir": crate::files::clean_display_path(&target_dir),
                    "fileName": final_name
                })
                .to_string(),
            )
        }),
        ("POST", "/api/keymap") => {
            let s = lock_session(&session);
            let payload = crate::keymap::Payload {
                defaults: crate::keymap::defaults(),
                bindings: s.keymap.clone(),
            };
            (200, "application/json", serde_json::to_string(&payload).unwrap_or_default())
        }
        ("POST", "/api/keymap/save") => with_json(body, |v| {
            let incoming = v.get("bindings").cloned().unwrap_or(Value::Null);
            let stored: std::collections::BTreeMap<String, String> = match serde_json::from_value(incoming) {
                Ok(m) => m,
                Err(e) => {
                    return (
                        400,
                        "application/json",
                        json!({ "ok": false, "errors": [format!("格式错误: {}", e)] }).to_string(),
                    )
                }
            };
            let merged = crate::keymap::merge(stored);
            let errors = crate::keymap::validate(&merged);
            if !errors.is_empty() {
                return (400, "application/json", json!({ "ok": false, "errors": errors }).to_string());
            }
            if let Err(e) = crate::keymap::save(&merged) {
                return (
                    500,
                    "application/json",
                    json!({ "ok": false, "errors": [format!("写入失败: {}", e)] }).to_string(),
                );
            }
            let mut s = lock_session(&session);
            s.keymap = merged.clone();
            (
                200,
                "application/json",
                json!({ "ok": true, "bindings": merged, "path": crate::keymap::path().display().to_string() }).to_string(),
            )
        }),
        ("POST", "/api/runs") => with_json(body, |v| {
            let text = v.get("text").and_then(Value::as_str).unwrap_or("");
            let runs = mdcore::render::runs_for(text);
            (200, "application/json", json!({ "runs": runs }).to_string())
        }),
        ("POST", "/api/table/get") => with_json(body, |v| {
            let line = v.get("line").and_then(Value::as_u64).unwrap_or(0) as usize;
            let s = lock_session(&session);
            match s.engine.table_at(line) {
                Some((t, start, end)) => (
                    200,
                    "application/json",
                    json!({ "table": t, "start": start, "end": end }).to_string(),
                ),
                None => (400, "application/json", json!({ "error": "not a table block" }).to_string()),
            }
        }),
        ("POST", "/api/table/set") => with_json(body, |v| {
            let start = v.get("start").and_then(Value::as_u64).unwrap_or(0) as usize;
            let end = v.get("end").and_then(Value::as_u64).unwrap_or(0) as usize;
            let parsed = match v.get("table").cloned() {
                Some(t) => t,
                None => return (400, "application/json", json!({ "error": "missing table" }).to_string()),
            };
            let t: mdcore::table::Table = match serde_json::from_value(parsed) {
                Ok(t) => t,
                Err(e) => {
                    return (
                        400,
                        "application/json",
                        json!({ "error": format!("bad table: {}", e) }).to_string(),
                    )
                }
            };
            let mut s = lock_session(&session);
            // The client sends the range it rendered. If the document moved
            // under it (undo, another tab, a concurrent edit) splicing blind
            // would overwrite unrelated lines, so the range must still be a
            // table before it is replaced.
            let still_a_table = {
                let lines = s.engine.doc().lines();
                start <= end
                    && end < lines.len()
                    && mdcore::table::parse(&lines[start..=end]).is_some()
            };
            if !still_a_table {
                return (
                    409,
                    "application/json",
                    json!({ "error": "表格位置已过期（文档已改变），请退出表格编辑后重新打开" }).to_string(),
                );
            }
            s.engine.replace_block(start, end, &t.to_lines());
            (200, "application/json", s.snapshot(Some(start)).to_string())
        }),
        ("POST", "/api/search") => with_json(body, |v| {
            let q = v.get("q").and_then(Value::as_str).unwrap_or("");
            let opts = search::Options {
                case_sensitive: v.get("case").and_then(Value::as_bool).unwrap_or(false),
                whole_word: v.get("word").and_then(Value::as_bool).unwrap_or(false),
                regex: v.get("regex").and_then(Value::as_bool).unwrap_or(false),
            };
            let s = lock_session(&session);
            match s.engine.search(q, opts) {
                Ok(hits) => (200, "application/json", json!({ "hits": hits }).to_string()),
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        // Whole-library search: same matching rules as /api/search, applied to
        // every markdown file under a folder (the open one by default).
        ("POST", "/api/search/all") => with_json(body, |v| {
            let q = v.get("q").and_then(Value::as_str).unwrap_or("");
            let opts = search::Options {
                case_sensitive: v.get("case").and_then(Value::as_bool).unwrap_or(false),
                whole_word: v.get("word").and_then(Value::as_bool).unwrap_or(false),
                regex: v.get("regex").and_then(Value::as_bool).unwrap_or(false),
            };
            let limit = v.get("limit").and_then(Value::as_u64).unwrap_or(200) as usize;
            let per_file = v
                .get("perFile")
                .or_else(|| v.get("hitsPerFile"))
                .and_then(Value::as_u64)
                .unwrap_or(5) as usize;
            let requested = v.get("root").and_then(Value::as_str).unwrap_or("").trim().to_string();
            // The lock is released before the sweep: walking a library takes
            // long enough that holding the session would freeze the editor.
            let root = if requested.is_empty() {
                let s = lock_session(&session);
                doc_base_dir(&s).display().to_string()
            } else {
                requested
            };
            match crate::files::search_tree(&root, q, opts, limit, per_file) {
                Ok(files) => (
                    200,
                    "application/json",
                    json!({ "root": root, "files": files }).to_string(),
                ),
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/replace") => with_json(body, |v| {
            let q = v.get("q").and_then(Value::as_str).unwrap_or("").to_string();
            let with = v.get("with").and_then(Value::as_str).unwrap_or("").to_string();
            let active = active_of(&v);
            let opts = search::Options {
                case_sensitive: v.get("case").and_then(Value::as_bool).unwrap_or(false),
                whole_word: v.get("word").and_then(Value::as_bool).unwrap_or(false),
                regex: v.get("regex").and_then(Value::as_bool).unwrap_or(false),
            };
            let mut s = lock_session(&session);
            match s.engine.replace(&q, &with, opts) {
                Ok(n) => {
                    let text = s.engine.text().to_string();
                    let (code, ct, payload) = snapshot_of(&s, &text, active);
                    let payload = match serde_json::from_str::<Value>(&payload) {
                        Ok(mut val) => {
                            val["count"] = json!(n);
                            val.to_string()
                        }
                        Err(_) => payload,
                    };
                    (code, ct, payload)
                }
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/export") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("export.html").to_string();
            let raw = v.get("allowRawHtml").and_then(Value::as_bool).unwrap_or(false);
            let inline = v.get("inline").and_then(Value::as_bool).unwrap_or(false);
            let s = lock_session(&session);
            let html = export_html_with_katex(s.engine.text(), raw);
            if inline || s.port == 0 {
                return (200, "application/json", json!({ "html": html }).to_string());
            }
            let mut out = PathBuf::from(&path);
            if out.is_relative() {
                out = doc_base_dir(&s).join(out);
            }
            match std::fs::write(&out, html) {
                Ok(_) => (200, "application/json", json!({ "exported": out.display().to_string() }).to_string()),
                Err(e) => (400, "application/json", json!({ "error": e.to_string() }).to_string()),
            }
        }),
        ("GET", p) if p.starts_with("/api/pdf-stage/") => {
            let token = p.trim_start_matches("/api/pdf-stage/");
            let html = lock_session(&session)
                .pdf_stage
                .get(token)
                .map(|e| e.html.clone());
            match html {
                Some(doc) => (200, "text/html; charset=utf-8", doc),
                None => (404, "text/plain; charset=utf-8", "stage not found".to_string()),
            }
        }
        ("POST", "/api/export/pdf-preview") => with_json(body, |v| {
            let s = lock_session(&session);
            let opts = pdf_opts_from_json(&v, &s);
            let html = s.engine.pdf_html(&opts);
            let suggested = default_pdf_path(&s);
            (200, "application/json", json!({ "html": html, "suggestedPath": suggested }).to_string())
        }),
        ("POST", "/api/export/png-html") => with_json(body, |v| {
            let s = lock_session(&session);
            let opts = png_opts_from_json(&v, &s);
            let html = s.engine.png_html(&opts);
            let suggested = default_export_path(&s, "png");
            (
                200,
                "application/json",
                json!({
                    "html": html,
                    "suggestedPath": suggested,
                    "widthPx": opts.width_px,
                    "dark": opts.dark,
                })
                .to_string(),
            )
        }),
        ("POST", "/api/export/png") => with_json(body, |v| {
            let (port, out_path, stage_id, width_px) = {
                let mut s = lock_session(&session);
                if s.port == 0 {
                    return (
                        400,
                        "application/json",
                        json!({ "error": "当前环境不支持服务端长图导出" }).to_string(),
                    );
                }
                let opts = png_opts_from_json(&v, &s);
                let width_px = opts.width_px;
                let html = s.engine.png_html(&opts);
                let raw_path = v
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| default_export_path(&s, "png"));
                let mut out = PathBuf::from(&raw_path);
                if out.is_relative() {
                    out = doc_base_dir(&s).join(out);
                }
                if out.extension().is_none() {
                    out.set_extension("png");
                }
                let stage_id = generate_token();
                let entry = PdfStageEntry {
                    html,
                    base_dir: doc_base_dir(&s),
                    workspace_root: s.workspace_root.clone(),
                };
                s.pdf_stage.insert(stage_id.clone(), entry);
                (s.port, out, stage_id, width_px)
            };
            let res = render_png_via_browser(port, &stage_id, width_px, &out_path);
            lock_session(&session).pdf_stage.remove(&stage_id);
            match res {
                Ok((bytes_len, height_px)) => (
                    200,
                    "application/json",
                    json!({
                        "exported": out_path.display().to_string(),
                        "size": bytes_len,
                        "width": width_px,
                        "height": height_px,
                    })
                    .to_string(),
                ),
                Err(err) => (400, "application/json", json!({ "error": err }).to_string()),
            }
        }),
        ("POST", "/api/export/docx") => with_json(body, |v| {
            let inline = v.get("inline").and_then(Value::as_bool).unwrap_or(false);
            let show_title = v.get("showTitle").and_then(Value::as_bool).unwrap_or(false);
            let s = lock_session(&session);
            let raw_title = Session::doc_title(&s.engine);
            let stem = raw_title
                .strip_suffix(".md")
                .or_else(|| raw_title.strip_suffix(".markdown"))
                .or_else(|| raw_title.strip_suffix(".mdown"))
                .or_else(|| raw_title.strip_suffix(".txt"))
                .unwrap_or(&raw_title)
                .to_string();
            let title = v
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(|t| t.to_string())
                .or(Some(stem));
            let base = doc_base_dir(&s);
            let ws = s.workspace_root.clone();
            let extras = s.custom_image_dirs.clone();
            let resolver = |src: &str| {
                resolve_local_image_in_workspace_with_extras(&base, ws.as_deref(), &extras, src)
            };
            let opts = mdcore::docx::DocxOptions { title, show_title };
            let bytes = s.engine.to_docx(&opts, Some(&resolver));
            if inline || s.port == 0 {
                return (
                    200,
                    "application/json",
                    json!({
                        "docxBase64": encode_base64(&bytes),
                        "size": bytes.len(),
                        "suggestedPath": default_export_path(&s, "docx"),
                    })
                    .to_string(),
                );
            }
            let raw_path = v
                .get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| p.to_string())
                .unwrap_or_else(|| default_export_path(&s, "docx"));
            let mut out = PathBuf::from(&raw_path);
            if out.is_relative() {
                out = doc_base_dir(&s).join(out);
            }
            if out.extension().is_none() {
                out.set_extension("docx");
            }
            if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(&out, &bytes) {
                Ok(_) => (
                    200,
                    "application/json",
                    json!({ "exported": out.display().to_string(), "size": bytes.len() }).to_string(),
                ),
                Err(e) => (400, "application/json", json!({ "error": e.to_string() }).to_string()),
            }
        }),
        ("POST", "/api/export/pdf") => with_json(body, |v| {
            let (port, out_path, stage_id) = {
                let mut s = lock_session(&session);
                if s.port == 0 {
                    return (
                        400,
                        "application/json",
                        json!({ "error": "当前环境不支持服务端 PDF 导出" }).to_string(),
                    );
                }
                let mut opts = pdf_opts_from_json(&v, &s);
                opts.preview = false;
                let html = s.engine.pdf_html(&opts);
                let raw_path = v
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| default_pdf_path(&s));
                let mut out = PathBuf::from(&raw_path);
                if out.is_relative() {
                    out = doc_base_dir(&s).join(out);
                }
                if out.extension().is_none() {
                    out.set_extension("pdf");
                }
                let stage_id = generate_token();
                let entry = PdfStageEntry {
                    html,
                    base_dir: doc_base_dir(&s),
                    workspace_root: s.workspace_root.clone(),
                };
                s.pdf_stage.insert(stage_id.clone(), entry);
                (s.port, out, stage_id)
            };
            // IMPORTANT: the session mutex is now dropped so headless Chromium can
            // fetch /api/pdf-stage/<id>, /vendor/* and /api/asset without deadlocking.
            let res = render_pdf_via_browser(port, &stage_id, &out_path);
            lock_session(&session).pdf_stage.remove(&stage_id);
            match res {
                Ok(bytes_len) => (
                    200,
                    "application/json",
                    json!({ "exported": out_path.display().to_string(), "size": bytes_len }).to_string(),
                ),
                Err(err) => (400, "application/json", json!({ "error": err }).to_string()),
            }
        }),
        ("POST", "/api/dialog/open-file") => with_json(body, |v| handle_dialog_open_file(&v, &session)),
        ("POST", "/api/dialog/open-folder") => with_json(body, |v| handle_dialog_open_folder(&v, &session)),
        ("POST", "/api/dialog/save-file") => with_json(body, |v| handle_dialog_save_file(&v, &session)),
        ("GET", _) => (404, "text/plain; charset=utf-8", "not found".to_string()),
        _ => (405, "text/plain; charset=utf-8", "method not allowed".to_string()),
    }
}

fn snapshot_of(s: &Session, text: &str, active: Option<usize>) -> (u16, &'static str, String) {
    let payload = json!({
        "text": text,
        "view": s.view_json(active),
        "state": s.state_json(),
        "source": s.source,
    });
    (200, "application/json", payload.to_string())
}

/// Above this many bytes the view is sent as a window instead of whole:
/// serialising a million characters took ~1 s per keystroke.
const BIG_DOC: usize = 200_000;
/// Extra lines either side of the requested window, so a keystroke near an
/// edge does not cost another round trip.
const WINDOW_MARGIN: usize = 400;

/// The line window the client asked for, and whether sending only that window
/// is worth it for the current document.
fn window_of(v: &Value, s: &Session) -> (usize, usize, bool) {
    let from = v.get("from").and_then(Value::as_u64).unwrap_or(0) as usize;
    let to = v.get("to").and_then(Value::as_u64).unwrap_or(0) as usize;
    let big = s.engine.text().len() > BIG_DOC;
    (from, to, big && to > from)
}

fn active_of(v: &Value) -> Option<usize> {
    v.get("active").and_then(Value::as_u64).map(|n| n as usize)
}

fn pdf_opts_from_json(v: &Value, s: &Session) -> mdcore::export::PdfHtmlOptions {
    let raw_title = Session::doc_title(&s.engine);
    let stem = raw_title
        .strip_suffix(".md")
        .or_else(|| raw_title.strip_suffix(".markdown"))
        .or_else(|| raw_title.strip_suffix(".mdown"))
        .or_else(|| raw_title.strip_suffix(".txt"))
        .unwrap_or(&raw_title)
        .to_string();
    let title = v
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .or(Some(stem));
    let base_margin = v.get("marginMm").and_then(Value::as_u64).unwrap_or(22).min(45) as u32;
    let margin_side = |key: &str| -> u32 {
        v.get(key)
            .and_then(Value::as_u64)
            .map(|n| n.min(45) as u32)
            .unwrap_or(base_margin)
    };
    mdcore::export::PdfHtmlOptions {
        title,
        page_size: v.get("pageSize").and_then(Value::as_str).unwrap_or("A4").to_string(),
        landscape: v.get("landscape").and_then(Value::as_bool).unwrap_or(false),
        margin_mm: base_margin,
        margin_top_mm: margin_side("marginTop"),
        margin_right_mm: margin_side("marginRight"),
        margin_bottom_mm: margin_side("marginBottom"),
        margin_left_mm: margin_side("marginLeft"),
        scale: v.get("scale").and_then(Value::as_f64).unwrap_or(1.0) as f32,
        show_title: v.get("showTitle").and_then(Value::as_bool).unwrap_or(true),
        include_toc: v.get("includeToc").and_then(Value::as_bool).unwrap_or(false),
        header_footer: v.get("headerFooter").and_then(Value::as_bool).unwrap_or(true),
        allow_raw_html: v.get("allowRawHtml").and_then(Value::as_bool).unwrap_or(false),
        preview: v.get("preview").and_then(Value::as_bool).unwrap_or(false),
        vendor_prefix: "/vendor".to_string(),
        date_text: v
            .get("date")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(|d| d.to_string()),
    }
}

fn default_export_path(s: &Session, ext: &str) -> String {
    if let Some(p) = s.engine.path() {
        let raw = p.to_string_lossy();
        if !raw.contains("://") {
            let mut out = p.to_path_buf();
            out.set_extension(ext);
            return out.display().to_string();
        }
    }
    let name = Session::doc_title(&s.engine);
    let stem = name
        .strip_suffix(".md")
        .or_else(|| name.strip_suffix(".markdown"))
        .or_else(|| name.strip_suffix(".mdown"))
        .or_else(|| name.strip_suffix(".txt"))
        .unwrap_or(&name);
    let safe: String = stem
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect();
    let file = if safe.trim().is_empty() {
        format!("export.{}", ext)
    } else {
        format!("{}.{}", safe.trim(), ext)
    };
    doc_base_dir(s).join(file).display().to_string()
}

fn default_pdf_path(s: &Session) -> String {
    default_export_path(s, "pdf")
}

fn png_opts_from_json(v: &Value, s: &Session) -> mdcore::export::PngHtmlOptions {
    let raw_title = Session::doc_title(&s.engine);
    let stem = raw_title
        .strip_suffix(".md")
        .or_else(|| raw_title.strip_suffix(".markdown"))
        .or_else(|| raw_title.strip_suffix(".mdown"))
        .or_else(|| raw_title.strip_suffix(".txt"))
        .unwrap_or(&raw_title)
        .to_string();
    let title = v
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .or(Some(stem));
    mdcore::export::PngHtmlOptions {
        title,
        width_px: v.get("widthPx").and_then(Value::as_u64).unwrap_or(860).clamp(360, 1400) as u32,
        dark: v.get("dark").and_then(Value::as_bool).unwrap_or(false),
        show_title: v.get("showTitle").and_then(Value::as_bool).unwrap_or(true),
        scale: v.get("scale").and_then(Value::as_f64).unwrap_or(1.0) as f32,
        allow_raw_html: v.get("allowRawHtml").and_then(Value::as_bool).unwrap_or(false),
        vendor_prefix: "/vendor".to_string(),
        date_text: v
            .get("date")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(|d| d.to_string()),
    }
}

fn find_headless_browser() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let mut candidates = vec![
            PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
        ];
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            candidates.push(PathBuf::from(&local).join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(PathBuf::from(&local).join(r"Microsoft\Edge\Application\msedge.exe"));
        }
        return candidates.into_iter().find(|p| p.is_file());
    }
    #[cfg(target_os = "macos")]
    {
        let candidates = [
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ];
        return candidates.iter().map(PathBuf::from).find(|p| p.is_file());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for bin in ["microsoft-edge", "google-chrome", "chromium", "chromium-browser"] {
            if let Ok(out) = std::process::Command::new("which").arg(bin).output() {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return Some(PathBuf::from(s));
                    }
                }
            }
        }
        None
    }
}

/// Chromium's sandbox needs a setuid helper or unprivileged user namespaces.
/// Containers and hardened distros (AppArmor-restricted userns, GitHub's
/// ubuntu runners) deny both, and headless Chromium aborts with "The SUID
/// sandbox helper binary was found, but is not configured correctly". We only
/// render our own staged pages on loopback, so when that specific failure is
/// reported the caller retries once with `--no-sandbox`. Set
/// `MDRS_CHROME_NO_SANDBOX=1` to use it from the first attempt.
fn browser_no_sandbox_default() -> bool {
    matches!(std::env::var("MDRS_CHROME_NO_SANDBOX"), Ok(v) if v == "1" || v.eq_ignore_ascii_case("true"))
}

fn is_sandbox_failure(msg: &str) -> bool {
    msg.contains("SUID sandbox")
        || msg.contains("sandbox helper")
        || msg.contains("No usable sandbox")
        || msg.contains("namespace sandbox")
}

fn run_browser_with_timeout(
    browser: &std::path::Path,
    headless_flag: &str,
    profile_dir: &std::path::Path,
    pdf_out: &std::path::Path,
    url: &str,
    no_sandbox: bool,
) -> Result<(), String> {
    let mut cmd = std::process::Command::new(browser);
    cmd.arg(headless_flag);
    if no_sandbox {
        cmd.arg("--no-sandbox");
    }
    let mut child = cmd
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--no-pdf-header-footer")
        .arg("--virtual-time-budget=4000")
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg(format!("--print-to-pdf={}", pdf_out.display()))
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() && pdf_out.is_file() {
                    return Ok(());
                }
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut pipe, &mut stderr);
                }
                return Err(stderr.trim().to_string());
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("浏览器生成 PDF 超时".to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.to_string());
            }
        }
    }
}

fn render_pdf_via_browser(
    port: u16,
    stage_id: &str,
    out_path: &std::path::Path,
) -> Result<u64, String> {
    let browser = find_headless_browser()
        .ok_or_else(|| "未检测到 Edge 或 Chrome，无法直接生成 PDF".to_string())?;
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("无法创建输出目录: {}", e))?;
        }
    }
    let abs_out = if out_path.is_absolute() {
        out_path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(out_path)
    };
    let mut tmp_os = abs_out.clone().into_os_string();
    tmp_os.push(format!(".{}.tmp", generate_token()));
    let tmp_out = PathBuf::from(tmp_os);
    let url = format!("http://127.0.0.1:{}/api/pdf-stage/{}", port, stage_id);

    // Attempts, in order: new headless, legacy headless, then (only if the
    // sandbox itself is what failed) new headless without the sandbox.
    let forced = browser_no_sandbox_default();
    let mut attempts: Vec<(&str, bool)> = vec![("--headless=new", forced), ("--headless", forced)];
    let mut last_err = String::new();
    let mut ok = false;
    let mut sandbox_hit = false;
    let mut i = 0;
    while i < attempts.len() {
        let (flag, no_sandbox) = attempts[i];
        let profile = std::env::temp_dir().join(format!("mdrs-pdf-{}", generate_token()));
        let _ = std::fs::create_dir_all(&profile);
        let res = run_browser_with_timeout(&browser, flag, &profile, &tmp_out, &url, no_sandbox);
        let _ = std::fs::remove_dir_all(&profile);
        let valid = res.is_ok()
            && std::fs::File::open(&tmp_out)
                .and_then(|mut f| {
                    let mut hdr = [0u8; 5];
                    std::io::Read::read_exact(&mut f, &mut hdr).map(|_| hdr == *b"%PDF-")
                })
                .unwrap_or(false);
        if valid {
            ok = true;
            break;
        }
        if let Err(msg) = res {
            if is_sandbox_failure(&msg) {
                sandbox_hit = true;
            }
            if !msg.is_empty() {
                last_err = msg;
            }
        }
        let _ = std::fs::remove_file(&tmp_out);
        // Sandbox unusable here: one more try with it disabled.
        if i + 1 == attempts.len() && sandbox_hit && !forced {
            attempts.push(("--headless=new", true));
        }
        i += 1;
    }
    if !ok {
        let _ = std::fs::remove_file(&tmp_out);
        return Err(if last_err.is_empty() {
            "浏览器生成 PDF 失败".to_string()
        } else {
            format!("生成 PDF 失败: {}", last_err)
        });
    }

    let bytes = std::fs::read(&tmp_out).map_err(|e| format!("读取生成文件失败: {}", e))?;
    if !bytes.starts_with(b"%PDF-") {
        let _ = std::fs::remove_file(&tmp_out);
        return Err("生成的输出不是有效的 PDF 文件".to_string());
    }
    if abs_out.exists() {
        let _ = std::fs::remove_file(&abs_out);
    }
    std::fs::rename(&tmp_out, &abs_out).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_out);
        format!("写入目标 PDF 失败: {}", e)
    })?;
    Ok(bytes.len() as u64)
}

fn measure_png_height_via_browser(
    browser: &std::path::Path,
    profile_dir: &std::path::Path,
    width_px: u32,
    url: &str,
    no_sandbox: bool,
) -> Option<u32> {
    let mut cmd = std::process::Command::new(browser);
    cmd.arg("--headless=new");
    if no_sandbox {
        cmd.arg("--no-sandbox");
    }
    let mut child = cmd
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--hide-scrollbars")
        .arg("--virtual-time-budget=5000")
        .arg(format!("--window-size={},1200", width_px))
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--dump-dom")
        .arg(url)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut stdout_pipe = child.stdout.take();
    let reader_handle = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut p) = stdout_pipe.take() {
            let _ = std::io::Read::read_to_string(&mut p, &mut s);
        }
        s
    });
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let dom = reader_handle.join().ok()?;
    let marker = "MDRS_PNG_H:";
    let pos = dom.find(marker)?;
    let tail = &dom[pos + marker.len()..];
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok().map(|h| h.clamp(320, 16000))
}

fn run_browser_png_with_timeout(
    browser: &std::path::Path,
    profile_dir: &std::path::Path,
    width_px: u32,
    height_px: u32,
    png_out: &std::path::Path,
    url: &str,
    no_sandbox: bool,
) -> Result<(), String> {
    let mut cmd = std::process::Command::new(browser);
    cmd.arg("--headless=new");
    if no_sandbox {
        cmd.arg("--no-sandbox");
    }
    let mut child = cmd
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--hide-scrollbars")
        .arg("--force-device-scale-factor=2")
        .arg("--virtual-time-budget=5000")
        .arg(format!("--window-size={},{}", width_px, height_px))
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg(format!("--screenshot={}", png_out.display()))
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() && png_out.is_file() {
                    return Ok(());
                }
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut pipe, &mut stderr);
                }
                return Err(stderr.trim().to_string());
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("浏览器生成长图超时".to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.to_string());
            }
        }
    }
}

fn render_png_via_browser(
    port: u16,
    stage_id: &str,
    width_px: u32,
    out_path: &std::path::Path,
) -> Result<(u64, u32), String> {
    let browser = find_headless_browser()
        .ok_or_else(|| "未检测到 Edge 或 Chrome，无法直接生成 PNG 长图".to_string())?;
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("无法创建输出目录: {}", e))?;
        }
    }
    let abs_out = if out_path.is_absolute() {
        out_path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(out_path)
    };
    let mut tmp_os = abs_out.clone().into_os_string();
    tmp_os.push(format!(".{}.tmp", generate_token()));
    let tmp_out = PathBuf::from(tmp_os);
    let url = format!("http://127.0.0.1:{}/api/pdf-stage/{}", port, stage_id);

    let forced = browser_no_sandbox_default();
    let mut no_sandbox = forced;
    let mut height_px: u32;
    let mut shot: Result<(), String>;
    loop {
        let profile_m = std::env::temp_dir().join(format!("mdrs-png-m-{}", generate_token()));
        let _ = std::fs::create_dir_all(&profile_m);
        height_px = measure_png_height_via_browser(&browser, &profile_m, width_px, &url, no_sandbox).unwrap_or(1600);
        let _ = std::fs::remove_dir_all(&profile_m);

        let profile_s = std::env::temp_dir().join(format!("mdrs-png-s-{}", generate_token()));
        let _ = std::fs::create_dir_all(&profile_s);
        shot = run_browser_png_with_timeout(&browser, &profile_s, width_px, height_px, &tmp_out, &url, no_sandbox);
        let _ = std::fs::remove_dir_all(&profile_s);
        if shot.is_ok() {
            break;
        }
        let msg = shot.as_ref().err().cloned().unwrap_or_default();
        // Same sandbox fallback as for PDF: one more pass without the sandbox.
        if !no_sandbox && is_sandbox_failure(&msg) {
            no_sandbox = true;
            let _ = std::fs::remove_file(&tmp_out);
            continue;
        }
        break;
    }
    if let Err(msg) = shot {
        let _ = std::fs::remove_file(&tmp_out);
        return Err(if msg.is_empty() {
            "浏览器生成长图失败".to_string()
        } else {
            format!("生成长图失败: {}", msg)
        });
    }

    let bytes = std::fs::read(&tmp_out).map_err(|e| format!("读取长图失败: {}", e))?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let _ = std::fs::remove_file(&tmp_out);
        return Err("生成的输出不是有效的 PNG 图片".to_string());
    }
    if abs_out.exists() {
        let _ = std::fs::remove_file(&abs_out);
    }
    std::fs::rename(&tmp_out, &abs_out).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_out);
        format!("写入目标 PNG 失败: {}", e)
    })?;
    Ok((bytes.len() as u64, height_px))
}

#[cfg(not(target_os = "android"))]
fn dialog_start_dir(v: &Value, session: &Arc<Mutex<Session>>) -> PathBuf {
    if let Some(raw) = v.get("dir").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(raw);
        if p.is_dir() {
            return p;
        }
        if let Some(parent) = p.parent().filter(|pp| pp.is_dir()) {
            return parent.to_path_buf();
        }
    }
    let s = lock_session(session);
    doc_base_dir(&s)
}

#[cfg(not(target_os = "android"))]
pub enum DesktopDialogKind {
    OpenFile { dir: PathBuf },
    OpenFolder { dir: PathBuf },
    SaveFile {
        dir: PathBuf,
        default_name: String,
        kind: String,
    },
}

#[cfg(not(target_os = "android"))]
type DesktopDialogHook = Box<dyn Fn(DesktopDialogKind) -> Option<PathBuf> + Send + Sync>;

#[cfg(not(target_os = "android"))]
static DESKTOP_DIALOG_HOOK: std::sync::OnceLock<DesktopDialogHook> = std::sync::OnceLock::new();

#[cfg(not(target_os = "android"))]
pub fn register_desktop_dialog_hook<F>(hook: F)
where
    F: Fn(DesktopDialogKind) -> Option<PathBuf> + Send + Sync + 'static,
{
    let _ = DESKTOP_DIALOG_HOOK.set(Box::new(hook));
}

#[cfg(not(target_os = "android"))]
fn handle_dialog_open_file(v: &Value, session: &Arc<Mutex<Session>>) -> (u16, &'static str, String) {
    let dir = dialog_start_dir(v, session);
    let picked = if let Some(hook) = DESKTOP_DIALOG_HOOK.get() {
        hook(DesktopDialogKind::OpenFile { dir })
    } else {
        rfd::FileDialog::new()
            .set_directory(&dir)
            .add_filter("Markdown 笔记", &["md", "markdown", "mdown", "txt"])
            .add_filter("所有文件", &["*"])
            .pick_file()
    };
    match picked {
        Some(p) => (200, "application/json", json!({ "path": p.display().to_string() }).to_string()),
        None => (200, "application/json", json!({ "cancelled": true }).to_string()),
    }
}

#[cfg(not(target_os = "android"))]
fn handle_dialog_open_folder(v: &Value, session: &Arc<Mutex<Session>>) -> (u16, &'static str, String) {
    let dir = dialog_start_dir(v, session);
    let picked = if let Some(hook) = DESKTOP_DIALOG_HOOK.get() {
        hook(DesktopDialogKind::OpenFolder { dir })
    } else {
        rfd::FileDialog::new().set_directory(&dir).pick_folder()
    };
    match picked {
        Some(p) => {
            lock_session(session).workspace_root =
                std::fs::canonicalize(&p).ok().or_else(|| Some(p.clone()));
            (200, "application/json", json!({ "path": p.display().to_string() }).to_string())
        }
        None => (200, "application/json", json!({ "cancelled": true }).to_string()),
    }
}

#[cfg(not(target_os = "android"))]
fn handle_dialog_save_file(v: &Value, session: &Arc<Mutex<Session>>) -> (u16, &'static str, String) {
    let dir = dialog_start_dir(v, session);
    let default_name = v
        .get("defaultName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("note.md");
    let kind = v.get("kind").and_then(Value::as_str).unwrap_or("md");
    let picked = if let Some(hook) = DESKTOP_DIALOG_HOOK.get() {
        hook(DesktopDialogKind::SaveFile {
            dir,
            default_name: default_name.to_string(),
            kind: kind.to_string(),
        })
    } else {
        let mut dlg = rfd::FileDialog::new()
            .set_directory(&dir)
            .set_file_name(default_name);
        dlg = match kind {
            "html" => dlg.add_filter("HTML 网页文档", &["html", "htm"]),
            "pdf" => dlg.add_filter("PDF 文档", &["pdf"]),
            "png" => dlg.add_filter("PNG 长图", &["png"]),
            "docx" => dlg.add_filter("Word 文档", &["docx"]),
            _ => dlg.add_filter("Markdown 笔记", &["md", "markdown", "txt"]),
        };
        dlg.save_file()
    };
    match picked {
        Some(p) => (200, "application/json", json!({ "path": p.display().to_string() }).to_string()),
        None => (200, "application/json", json!({ "cancelled": true }).to_string()),
    }
}

#[cfg(target_os = "android")]
fn handle_dialog_open_file(_v: &Value, _session: &Arc<Mutex<Session>>) -> (u16, &'static str, String) {
    (404, "application/json", json!({ "error": "not supported on android" }).to_string())
}

#[cfg(target_os = "android")]
fn handle_dialog_open_folder(_v: &Value, _session: &Arc<Mutex<Session>>) -> (u16, &'static str, String) {
    (404, "application/json", json!({ "error": "not supported on android" }).to_string())
}

#[cfg(target_os = "android")]
fn handle_dialog_save_file(_v: &Value, _session: &Arc<Mutex<Session>>) -> (u16, &'static str, String) {
    (404, "application/json", json!({ "error": "not supported on android" }).to_string())
}

fn with_json(body: &str, f: impl FnOnce(Value) -> (u16, &'static str, String)) -> (u16, &'static str, String) {
    match serde_json::from_str::<Value>(body) {
        Ok(v) => f(v),
        Err(e) => (400, "application/json", json!({ "error": format!("bad json: {}", e) }).to_string()),
    }
}

#[cfg(test)]
mod asset_tests {
    use super::*;

    #[test]
    fn recognises_only_the_sandbox_failure_as_a_retry_reason() {
        // what Chromium prints on GitHub ubuntu runners and inside containers
        assert!(is_sandbox_failure(
            "[1:1:1230/133702.567308:FATAL:sandbox/linux/suid/client/setuid_sandbox_host.cc:172] The SUID sandbox helper binary was found, but is not configured correctly."
        ));
        assert!(is_sandbox_failure("No usable sandbox! Update your kernel"));
        // ordinary failures must not silently disable the sandbox
        assert!(!is_sandbox_failure("浏览器生成 PDF 超时"));
        assert!(!is_sandbox_failure(""));
    }

    #[test]
    fn assets_are_confined_to_the_document_directory() {
        let base = std::env::temp_dir().join(format!("mdrs-asset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("assets")).unwrap();
        std::fs::write(base.join("assets").join("ok.png"), b"png").unwrap();
        std::fs::write(base.join("note.md"), "x").unwrap();

        // inside: relative, the browser's leading slash, and bare Obsidian asset lookup
        assert!(resolve_local_image(&base, "assets/ok.png").is_some());
        assert!(resolve_local_image(&base, "/assets/ok.png").is_some());
        assert!(resolve_local_image(&base, "ok.png").is_some());
        // escaping the document directory: refused before touching the disk
        assert!(resolve_local_image(&base, "../note.png").is_none());
        assert!(resolve_local_image(&base, "..%2F..%2Fnote.png").is_none());
        let absolute = base.join("assets").join("ok.png").display().to_string();
        assert!(resolve_local_image(&base, &absolute).is_none());
        // non-images stay out of the file-serving path
        assert!(resolve_local_image(&base, "note.md").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolves_vault_and_parent_attachment_images() {
        let vault = std::env::temp_dir().join(format!("mdrs-vault-img-{}", std::process::id()));
        let outside = std::env::temp_dir().join(format!("mdrs-vault-outside-{}.png", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        let _ = std::fs::remove_file(&outside);
        let note_dir = vault.join("机器学习").join("机器学习基础");
        let att_dir = vault.join("机器学习").join("attachment");
        let sibling_dir = vault.join("CS").join("attchment");
        std::fs::create_dir_all(&note_dir).unwrap();
        std::fs::create_dir_all(&att_dir).unwrap();
        std::fs::create_dir_all(&sibling_dir).unwrap();
        std::fs::write(att_dir.join("有监督学习的任务.jpg"), b"jpg1").unwrap();
        std::fs::write(att_dir.join("无监督学习的任务.jpg"), b"jpg2").unwrap();
        std::fs::write(vault.join("机器学习").join("顶层图片.jpg"), b"jpg3").unwrap();
        std::fs::write(sibling_dir.join("跨目录图.png"), b"png4").unwrap();
        std::fs::write(&outside, b"outside").unwrap();

        // Bare filename resolves into parent attachment/ & parent directory even without workspace_root.
        assert!(resolve_local_image(&note_dir, "有监督学习的任务.jpg").is_some());
        assert!(resolve_local_image(&note_dir, "顶层图片.jpg").is_some());
        // Parent escape still refused when workspace_root is absent.
        assert!(resolve_local_image(&note_dir, "../attachment/无监督学习的任务.jpg").is_none());

        // With workspace_root, vault-relative & parent-relative & sibling lookups succeed,
        // while escaping above workspace_root is still rejected.
        assert!(resolve_local_image_in_workspace(&note_dir, Some(&vault), "../attachment/无监督学习的任务.jpg").is_some());
        assert!(resolve_local_image_in_workspace(&note_dir, Some(&vault), "跨目录图.png").is_some());
        let escape_rel = format!("../../../{}", outside.file_name().unwrap().to_string_lossy());
        assert!(resolve_local_image_in_workspace(&note_dir, Some(&vault), &escape_rel).is_none());

        // Even when the active document is outside workspace_root (e.g. welcome note),
        // workspace-relative preview for clicked sidebar images succeeds without allowing escapes.
        let other_doc_dir = std::env::temp_dir().join(format!("mdrs-other-doc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&other_doc_dir);
        std::fs::create_dir_all(&other_doc_dir).unwrap();
        assert!(resolve_local_image_in_workspace(&other_doc_dir, Some(&vault), "机器学习/attachment/有监督学习的任务.jpg").is_some());
        assert!(resolve_local_image_in_workspace(&other_doc_dir, Some(&vault), format!("../{}", outside.file_name().unwrap().to_string_lossy()).as_str()).is_none());

        let _ = std::fs::remove_dir_all(&other_doc_dir);
        let _ = std::fs::remove_dir_all(&vault);
        let _ = std::fs::remove_file(&outside);
    }
}
    #[test]
    fn tabs_keep_their_own_text() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use std::sync::{Arc, Mutex};
        let s = Arc::new(Mutex::new(Session::new(Engine::new("one"))));
        let payload = |p: &str| serde_json::from_str::<Value>(p).expect("json");

        let (_, _, p) = route("POST", "/api/tab/new", "{}", &s);
        assert_eq!(payload(&p)["text"], "");
        route("POST", "/api/edit", r#"{"text":"two"}"#, &s);

        let (_, _, p) = route("POST", "/api/tab/select", r#"{"index":0}"#, &s);
        assert_eq!(payload(&p)["text"], "one", "the first tab keeps its text");
        let (_, _, p) = route("POST", "/api/tab/select", r#"{"index":1}"#, &s);
        assert_eq!(payload(&p)["text"], "two");

        let (_, _, p) = route("POST", "/api/tab/close", r#"{"index":1}"#, &s);
        assert_eq!(payload(&p)["text"], "one", "closing a tab falls back to a neighbour");
        let (_, _, p) = route("POST", "/api/tab/close", r#"{"index":0}"#, &s);
        assert_eq!(payload(&p)["text"], "one", "the last tab cannot be closed");
        let (_, _, p) = route("POST", "/api/tabs", "{}", &s);
        assert_eq!(payload(&p)["tabs"].as_array().map(|a| a.len()), Some(1));
    }

    #[test]
    fn table_edit_with_a_stale_range_is_refused() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use std::sync::{Arc, Mutex};
        let s = Arc::new(Mutex::new(Session::new(Engine::new("| a | b |\n|---|---|\n| 1 | 2 |\ntail\n"))));
        let body = r#"{"start":0,"end":2,"table":{"align":["none","none"],"header":["a","b"],"rows":[["9","9"]]}}"#;
        let (code, _, _) = route("POST", "/api/table/set", body, &s);
        assert_eq!(code, 200);

        // the document moves on (undo / another tab / a plain edit)
        route("POST", "/api/edit", r#"{"text":"plain\nlines\nhere\ntail\n"}"#, &s);
        let (code, _, payload) = route("POST", "/api/table/set", body, &s);
        assert_eq!(code, 409, "{}", payload);
        let (_, _, boot) = route("GET", "/api/boot", "", &s);
        let boot: Value = serde_json::from_str(&boot).expect("json");
        let text = boot["text"].as_str().unwrap_or("");
        assert!(text.starts_with("plain"), "{}", text);
    }
    #[test]
    fn mark_saved_route_reports_a_clean_state() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use std::sync::{Arc, Mutex};
        let s = Arc::new(Mutex::new(Session::new(Engine::new("one"))));
        route("POST", "/api/edit", r#"{"text":"one two"}"#, &s);
        let (_, _, boot) = route("GET", "/api/boot", "", &s);
        let boot: Value = serde_json::from_str(&boot).expect("json");
        assert_eq!(boot["state"]["dirty"], true);

        let (code, _, marked) = route("POST", "/api/mark-saved", "{}", &s);
        assert_eq!(code, 200);
        let marked: Value = serde_json::from_str(&marked).expect("json");
        assert_eq!(marked["state"]["dirty"], false);
    }

    #[test]
    fn repath_and_detach_keep_foreground_and_parked_tabs_aligned() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use std::sync::{Arc, Mutex};
        let base = std::env::temp_dir().join(format!("mdrs-repath-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let sub = base.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let f1 = sub.join("a.md");
        let f2 = base.join("b.md");
        std::fs::write(&f1, "# A").unwrap();
        std::fs::write(&f2, "# B").unwrap();

        let s = Arc::new(Mutex::new(Session::new(Engine::open(&f1).unwrap())));
        {
            let mut g = lock_session(&s);
            g.new_tab(Engine::open(&f2).unwrap()); // f1 is parked at index 0, f2 is active at index 1
            let new_sub = base.join("renamed-sub");
            g.repath_open_tabs(&sub.display().to_string(), &new_sub.display().to_string());
            assert!(g.parked[0].as_ref().unwrap().engine.path().unwrap().ends_with("renamed-sub\\a.md")
                || g.parked[0].as_ref().unwrap().engine.path().unwrap().ends_with("renamed-sub/a.md"));
            g.detach_deleted_tabs(&f2.display().to_string());
            assert!(g.engine.path().is_none());
            assert!(g.engine.dirty());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn tab_new_deduplicates_already_open_path() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use std::sync::{Arc, Mutex};
        let base = std::env::temp_dir().join(format!("mdrs-tabdup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let f1 = base.join("one.md");
        let f2 = base.join("two.md");
        std::fs::write(&f1, "one").unwrap();
        std::fs::write(&f2, "two").unwrap();

        let s = Arc::new(Mutex::new(Session::new(Engine::open(&f1).unwrap())));
        route("POST", "/api/tab/new", &json!({ "path": f2.display().to_string() }).to_string(), &s);
        let (code, _, p) = route("POST", "/api/tab/new", &json!({ "path": f1.display().to_string() }).to_string(), &s);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&p).unwrap();
        assert_eq!(v["text"], "one");
        let (_, _, tabs_raw) = route("POST", "/api/tabs", "{}", &s);
        let tabs: Value = serde_json::from_str(&tabs_raw).unwrap();
        assert_eq!(tabs["tabs"].as_array().map(|a| a.len()), Some(2));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn pdf_preview_and_direct_pdf_generation() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut eng = Engine::new("# PDF Test\n\n## Section\n\nBody with `code`.\n");
        let base = std::env::temp_dir().join(format!("mdrs-pdf-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let note = base.join("sample.md");
        std::fs::write(&note, eng.text()).unwrap();
        eng.attach_path(&note);

        let url = serve(eng, 17910, false).expect("serve");
        let port: u16 = url.rsplit(':').next().unwrap().parse().unwrap();

        // Use a standalone Session to verify /api/export/pdf-preview route
        let s = Arc::new(Mutex::new(Session::new(Engine::open(&note).unwrap())));
        let (code, _, body) = route("POST", "/api/export/pdf-preview", r#"{"includeToc":true}"#, &s);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert!(v["html"].as_str().unwrap_or("").contains("pdf-toc"));

        // If Edge or Chrome is installed, test real headless PDF output over HTTP
        if find_headless_browser().is_some() {
            let out_pdf = base.join("sample.pdf");
            let token = {
                // Fetch token from GET /api/boot over TCP
                use std::io::{Read, Write};
                let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                stream.write_all(b"GET /api/boot HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
                let mut resp = String::new();
                stream.read_to_string(&mut resp).unwrap();
                let json_part = resp.split("\r\n\r\n").nth(1).unwrap();
                let boot: Value = serde_json::from_str(json_part).unwrap();
                boot["token"].as_str().unwrap().to_string()
            };
            let req_body = json!({
                "path": out_pdf.display().to_string(),
                "includeToc": true,
                "headerFooter": true,
                "date": "2026-12-02"
            }).to_string();
            use std::io::{Read, Write};
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            let req = format!(
                "POST /api/export/pdf HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Mdrs-Token: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                token, req_body.len(), req_body
            );
            stream.write_all(req.as_bytes()).unwrap();
            let mut resp = String::new();
            stream.read_to_string(&mut resp).unwrap();
            let json_part = resp.split("\r\n\r\n").nth(1).unwrap_or("");
            let res_v: Value = serde_json::from_str(json_part).expect(json_part);
            assert!(res_v.get("exported").is_some(), "{}", json_part);
            let bytes = std::fs::read(&out_pdf).unwrap();
            assert!(bytes.starts_with(b"%PDF-"), "generated file is not PDF");
            assert!(bytes.len() > 1000, "PDF unexpectedly small: {}", bytes.len());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn prefs_route_round_trips_the_trash_retention() {
        use std::sync::{Arc, Mutex};
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-prefs-route-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("DIANMO_HOME", &home);

        let s = Arc::new(Mutex::new(Session::new(Engine::new("x"))));
        let (code, _, p) = route("POST", "/api/prefs", r#"{"trashKeepDays":7}"#, &s);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&p).expect("json");
        assert_eq!(v["prefs"]["trashKeepDays"], 7);
        assert!(home.join("prefs.json").is_file(), "{}", p);

        // a value the dropdown cannot produce is normalised, not stored
        let (_, _, p) = route("POST", "/api/prefs", r#"{"trashKeepDays":2}"#, &s);
        let v: Value = serde_json::from_str(&p).expect("json");
        assert_eq!(v["prefs"]["trashKeepDays"], crate::prefs::DEFAULT_TRASH_KEEP_DAYS);

        // GET and the boot payload both report the stored choice
        let (_, _, p) = route("GET", "/api/prefs", "", &s);
        let v: Value = serde_json::from_str(&p).expect("json");
        assert_eq!(v["prefs"]["trashKeepDays"], crate::prefs::DEFAULT_TRASH_KEEP_DAYS);
        let (_, _, boot) = route("GET", "/api/boot", "", &s);
        let boot: Value = serde_json::from_str(&boot).expect("json");
        assert_eq!(boot["prefs"]["trashKeepDays"], crate::prefs::DEFAULT_TRASH_KEEP_DAYS);

        // 0 = keep forever is a legal choice, not "missing"
        let (_, _, p) = route("POST", "/api/prefs", r#"{"trashKeepDays":0}"#, &s);
        let v: Value = serde_json::from_str(&p).expect("json");
        assert_eq!(v["prefs"]["trashKeepDays"], 0);

        std::env::remove_var("DIANMO_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn pin_routes_keep_one_list_per_path() {
        use std::sync::{Arc, Mutex};
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-pin-route-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("DIANMO_HOME", &home);
        let note = home.join("a.md");
        std::fs::write(&note, "# a").unwrap();
        let note = note.display().to_string();

        let s = Arc::new(Mutex::new(Session::new(Engine::new("x"))));
        let (code, _, p) = route("POST", "/api/pin", &json!({ "path": note, "pinned": true }).to_string(), &s);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&p).expect("json");
        assert_eq!(v["pinned"], true);
        assert_eq!(v["pins"][0]["name"], "a.md");
        assert_eq!(v["pins"][0]["isDir"], false);
        assert_eq!(v["pins"][0]["exists"], true);

        // both verbs list, and a repeat pin does not duplicate
        route("POST", "/api/pin", &json!({ "path": note, "pinned": true }).to_string(), &s);
        for (method, body) in [("GET", ""), ("POST", "{}")] {
            let (_, _, p) = route(method, "/api/pins", body, &s);
            let v: Value = serde_json::from_str(&p).expect("json");
            assert_eq!(v["pins"].as_array().map(|a| a.len()), Some(1), "{}", p);
        }
        let (_, _, boot) = route("GET", "/api/boot", "", &s);
        let boot: Value = serde_json::from_str(&boot).expect("json");
        assert_eq!(boot["pins"].as_array().map(|a| a.len()), Some(1));

        // deleting the note drops its pin instead of leaving a dead row
        let (code, _, _) = route("POST", "/api/fs/delete", &json!({ "path": note }).to_string(), &s);
        assert_eq!(code, 200);
        let (_, _, p) = route("GET", "/api/pins", "", &s);
        let v: Value = serde_json::from_str(&p).expect("json");
        assert_eq!(v["pins"].as_array().map(|a| a.len()), Some(0), "{}", p);

        std::env::remove_var("DIANMO_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn search_all_route_walks_the_folder_and_reports_the_root() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use std::sync::{Arc, Mutex};
        let base = std::env::temp_dir().join(format!("mdrs-searchall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("a.md"), "alpha needle\n").unwrap();
        std::fs::write(base.join("sub").join("b.md"), "needle needle\n").unwrap();
        let note = base.join("a.md");
        let s = Arc::new(Mutex::new(Session::new(Engine::open(&note).unwrap())));

        // no root: the folder of the open document is the default
        let (code, _, p) = route("POST", "/api/search/all", r#"{"q":"needle"}"#, &s);
        assert_eq!(code, 200, "{}", p);
        let v: Value = serde_json::from_str(&p).expect("json");
        assert_eq!(v["files"].as_array().map(|a| a.len()), Some(2), "{}", p);
        assert_eq!(v["files"][0]["name"], "b.md", "most hits first: {}", p);
        assert_eq!(v["files"][0]["hits"][0]["line"], 0);
        assert_eq!(v["files"][0]["hits"][0]["matched"], "needle");
        assert!(!v["root"].as_str().unwrap_or("").is_empty());

        // explicit root, regex and a file cap
        let body = json!({
            "q": "^a",
            "regex": true,
            "root": base.display().to_string(),
            "limit": 1
        })
        .to_string();
        let (code, _, p) = route("POST", "/api/search/all", &body, &s);
        assert_eq!(code, 200, "{}", p);
        let v: Value = serde_json::from_str(&p).expect("json");
        assert_eq!(v["files"].as_array().map(|a| a.len()), Some(1), "{}", p);

        // a folder that is not there is an error, not an empty result
        let body = json!({ "q": "x", "root": "Z:\\definitely-not-here" }).to_string();
        let (code, _, _) = route("POST", "/api/search/all", &body, &s);
        assert_eq!(code, 400);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn saf_content_uri_decodes_to_readable_doc_title() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut eng = Engine::new("body");
        eng.attach_path("content://com.android.externalstorage.documents/tree/primary%3A%E7%AC%94%E8%AE%B0/document/primary%3A%E7%AC%94%E8%AE%B0%2F%E5%BC%82%E5%B8%B8%E5%80%BC%E5%A4%84%E7%90%86.md");
        assert_eq!(Session::doc_title(&eng), "异常值处理.md");
        let s = Session::new(eng);
        let opts = pdf_opts_from_json(&json!({ "marginTop": 25, "marginLeft": 15, "preview": true }), &s);
        assert_eq!(opts.title.as_deref(), Some("异常值处理"));
        assert_eq!(opts.margin_top_mm, 25);
        assert_eq!(opts.margin_left_mm, 15);
        assert_eq!(opts.margin_right_mm, 22);
        assert!(opts.preview);
    }

    #[test]
    fn load_document_and_restore_isolate_history_across_documents() {
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-hist-iso-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("DIANMO_HOME", &home);

        let uri_a = "content://com.android.externalstorage.documents/tree/primary%3Anotes/document/primary%3Anotes%2Fa.md";
        let uri_b = "content://com.android.externalstorage.documents/tree/primary%3Anotes/document/primary%3Anotes%2Fb.md";

        let mut eng_a = Engine::new("doc A v1");
        eng_a.attach_path(uri_a);
        let session = Arc::new(Mutex::new(Session::new(eng_a)));

        {
            let mut s = session.lock().unwrap();
            s.engine.apply("doc A v2");
        }
        let (code, _, _) = route("POST", "/api/mark-saved", &json!({ "path": uri_a }).to_string(), &session);
        assert_eq!(code, 200);
        let (code, _, body_a) = route("POST", "/api/snapshots", "{}", &session);
        assert_eq!(code, 200);
        let snaps_a: Value = serde_json::from_str(&body_a).unwrap();
        assert_eq!(snaps_a["snapshots"].as_array().unwrap().len(), 2);

        let mut eng_b = Engine::new("doc B v1");
        eng_b.attach_path(uri_b);
        {
            let mut s = session.lock().unwrap();
            s.load_document(eng_b);
        }

        let (code, _, body_b) = route("POST", "/api/snapshots", "{}", &session);
        assert_eq!(code, 200);
        let snaps_b: Value = serde_json::from_str(&body_b).unwrap();
        assert_eq!(snaps_b["docPath"].as_str(), Some(uri_b));
        let arr_b = snaps_b["snapshots"].as_array().unwrap();
        assert_eq!(arr_b.len(), 1);
        let b_v1_id = arr_b[0]["id"].as_u64().unwrap();

        // Restoring with stale doc A identity must be rejected
        let (code, _, _) = route(
            "POST",
            "/api/snapshots/restore",
            &json!({ "id": b_v1_id, "docPath": uri_a }).to_string(),
            &session,
        );
        assert_eq!(code, 400);
        assert_eq!(session.lock().unwrap().engine.text(), "doc B v1");

        // Edit doc B, then restore v1 -> pre-restore text is auto-saved as a snapshot
        {
            let mut s = session.lock().unwrap();
            s.engine.apply("doc B v2");
        }
        let (code, _, _) = route(
            "POST",
            "/api/snapshots/restore",
            &json!({ "id": b_v1_id, "docPath": uri_b }).to_string(),
            &session,
        );
        assert_eq!(code, 200);
        let s = session.lock().unwrap();
        assert_eq!(s.engine.text(), "doc B v1");
        assert!(s.snapshots.iter().any(|snap| snap.text == "doc B v2"));

        drop(s);
        let _ = std::fs::remove_dir_all(&home);
        std::env::remove_var("DIANMO_HOME");
    }

    #[test]
    fn export_inline_returns_html_without_writing_disk() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let session = Arc::new(Mutex::new(Session::new(Engine::new("# Hello HTML"))));
        let (code, _, payload) = route(
            "POST",
            "/api/export",
            &json!({ "inline": true, "allowRawHtml": false }).to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", payload);
        let v: Value = serde_json::from_str(&payload).unwrap();
        let html = v["html"].as_str().unwrap_or("");
        assert!(html.contains("<h1") && html.contains("Hello HTML"), "{}", html);
    }

    #[test]
    fn close_tab_out_of_bounds_does_not_panic() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Session::new(Engine::new("one"));
        s.new_tab(Engine::new("two"));
        assert!(!s.close_tab(99));
        assert!(s.close_tab(1));
        assert!(!s.close_tab(0));
    }

    #[test]
    fn repath_handles_unicode_folders_without_panicking() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Session::new(Engine::new("hi"));
        s.engine.set_path_preserving_state(Some(PathBuf::from("C:/笔记İ/folder/doc.md")));
        s.repath_open_tabs("C:/笔记İ/folder", "C:/笔记/newfolder");
        let p = s.engine.path().unwrap().to_string_lossy().replace('\\', "/");
        assert!(p.ends_with("newfolder/doc.md"), "{}", p);
    }

    #[test]
    fn serve_ephemeral_binds_and_serves_boot() {
        use std::io::{Read, Write};
        let url = serve_ephemeral(Engine::new("# Ephemeral")).unwrap();
        assert!(url.starts_with("http://127.0.0.1:"), "{}", url);
        let addr = url.trim_start_matches("http://");
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .write_all(b"GET /api/boot HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "{}", resp);
        assert!(resp.contains("Ephemeral"));
    }

    #[test]
    fn asset_locate_refs_and_custom_clean_routes_work() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let vault = std::env::temp_dir().join(format!("mdrs-api-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        let att = vault.join("机器学习").join("attachment");
        let note_dir = vault.join("机器学习").join("基础");
        std::fs::create_dir_all(&att).unwrap();
        std::fs::create_dir_all(&note_dir).unwrap();
        let img = att.join("有监督学习的任务.jpg");
        let orphan = att.join("孤立图.png");
        let note = note_dir.join("介绍.md");
        std::fs::write(&img, b"jpg").unwrap();
        std::fs::write(&orphan, b"orphan").unwrap();
        std::fs::write(&note, "# 标题\n\n![](../attachment/有监督学习的任务.jpg)\n").unwrap();

        let mut engine = Engine::new("# 标题\n\n![](../attachment/有监督学习的任务.jpg)\n");
        engine.set_path_preserving_state(Some(note.clone()));
        let mut s = Session::new(engine);
        s.workspace_root = Some(vault.clone());
        let session = Arc::new(Mutex::new(s));

        // 1. Locate resolves relative note image src to clean on-disk path without verbatim prefix.
        let (code, _, loc_body) = route(
            "POST",
            "/api/assets/locate",
            &json!({ "src": "../attachment/有监督学习的任务.jpg", "root": vault.display().to_string() }).to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", loc_body);
        let loc_v: Value = serde_json::from_str(&loc_body).unwrap();
        let loc_path = loc_v["path"].as_str().unwrap_or("");
        assert!(!loc_path.starts_with(r"\\?\"), "{}", loc_path);
        assert!(loc_path.ends_with("有监督学习的任务.jpg"), "{}", loc_path);

        // 2. Refs returns the exact referencing note and 0-based line 2.
        let (code, _, refs_body) = route(
            "POST",
            "/api/assets/refs",
            &json!({ "path": img.display().to_string(), "root": vault.display().to_string() }).to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", refs_body);
        let refs_v: Value = serde_json::from_str(&refs_body).unwrap();
        let refs = refs_v["refs"].as_array().unwrap();
        assert_eq!(refs.len(), 1, "{}", refs_body);
        assert_eq!(refs[0]["name"], "介绍.md");
        assert_eq!(refs[0]["line"], 2);

        // 3. Clean with explicit custom attachment folder keeps referenced image and moves orphan to .trash.
        let (code, _, clean_body) = route(
            "POST",
            "/api/assets/clean",
            &json!({ "path": att.display().to_string(), "notesRoot": vault.display().to_string() }).to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", clean_body);
        let clean_v: Value = serde_json::from_str(&clean_body).unwrap();
        assert_eq!(clean_v["removed"], json!(["孤立图.png"]));
        assert!(img.is_file());
        assert!(!orphan.exists());

        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn image_save_supports_auto_attachment_rename_collision_and_wiki_link() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let vault = std::env::temp_dir().join(format!("mdrs-img-paste-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        let att = vault.join("机器学习").join("attachment");
        let note_dir = vault.join("机器学习").join("基础");
        std::fs::create_dir_all(&att).unwrap();
        std::fs::create_dir_all(&note_dir).unwrap();
        let note = note_dir.join("机器学习介绍.md");
        std::fs::write(&note, "# Title\n").unwrap();

        let mut engine = Engine::new("# Title\n");
        engine.set_path_preserving_state(Some(note));
        let mut s = Session::new(engine);
        s.workspace_root = Some(vault.clone());
        let session = Arc::new(Mutex::new(s));

        // 1. Auto save-dir resolves parent 机器学习/attachment/ without creating assets/ under 基础/.
        let (code, _, dir_body) = route(
            "POST",
            "/api/image/save-dir",
            &json!({ "saveMode": "auto", "workspaceRoot": vault.display().to_string() }).to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", dir_body);
        let dv: Value = serde_json::from_str(&dir_body).unwrap();
        assert_eq!(dv["relDir"], "../attachment");

        // Tiny valid base64 payload ("hello").
        let data = "data:image/png;base64,aGVsbG8=";

        // 2. First paste with custom fileName + markdown link style.
        let (code, _, b1) = route(
            "POST",
            "/api/image/save",
            &json!({
                "name": "clipboard.png",
                "fileName": "机器学习介绍",
                "data": data,
                "saveMode": "auto",
                "workspaceRoot": vault.display().to_string(),
                "linkStyle": "markdown"
            })
            .to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", b1);
        let v1: Value = serde_json::from_str(&b1).unwrap();
        assert_eq!(v1["fileName"], "机器学习介绍.png");
        assert_eq!(v1["url"], "../attachment/机器学习介绍.png");
        assert_eq!(v1["markdown"], "![](../attachment/机器学习介绍.png)");
        assert!(att.join("机器学习介绍.png").is_file());

        // 3. Collision appends -1 and wiki style generates ![[...]].
        let (code, _, b2) = route(
            "POST",
            "/api/image/save",
            &json!({
                "name": "clipboard.png",
                "fileName": "机器学习介绍",
                "data": data,
                "saveMode": "auto",
                "workspaceRoot": vault.display().to_string(),
                "linkStyle": "wiki"
            })
            .to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", b2);
        let v2: Value = serde_json::from_str(&b2).unwrap();
        assert_eq!(v2["fileName"], "机器学习介绍-1.png");
        assert_eq!(v2["markdown"], "![[机器学习介绍-1.png]]");
        assert!(att.join("机器学习介绍-1.png").is_file());

        // 4. Rejects traversal in sub mode.
        let (code, _, bad) = route(
            "POST",
            "/api/image/save",
            &json!({
                "name": "clipboard.png",
                "fileName": "x",
                "data": data,
                "saveMode": "sub",
                "saveDir": "../outside"
            })
            .to_string(),
            &session,
        );
        assert_eq!(code, 400, "{}", bad);

        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn clean_route_supports_custom_dirs_trash_and_permanent_delete() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let vault = std::env::temp_dir().join(format!("mdrs-api-clean-opts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        let figs = vault.join("figures");
        std::fs::create_dir_all(&figs).unwrap();
        std::fs::write(figs.join("keep.png"), b"k").unwrap();
        std::fs::write(figs.join("drop1.png"), b"d1").unwrap();
        std::fs::write(figs.join("drop2.png"), b"d2").unwrap();
        std::fs::write(vault.join("note.md"), "![](figures/keep.png)\n").unwrap();

        let mut engine = Engine::new("![](figures/keep.png)\n");
        engine.set_path_preserving_state(Some(vault.join("note.md")));
        let mut s = Session::new(engine);
        s.workspace_root = Some(vault.clone());
        let session = Arc::new(Mutex::new(s));

        // 1. Custom attachment dir + custom trash name moves drop1.png & drop2.png into recycle_bin.
        let (code, _, body1) = route(
            "POST",
            "/api/assets/clean",
            &json!({
                "path": vault.display().to_string(),
                "attachmentDirs": ["figures"],
                "trashDir": "recycle_bin"
            })
            .to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", body1);
        let v1: Value = serde_json::from_str(&body1).unwrap();
        assert_eq!(v1["trashDir"], "recycle_bin");
        assert_eq!(v1["permanentlyDeleted"], false);
        assert_eq!(std::fs::read_dir(figs.join("recycle_bin")).unwrap().count(), 2);

        // 2. Empty trashDir without permanentDelete=true must be refused.
        std::fs::write(figs.join("drop3.png"), b"d3").unwrap();
        let (code, _, body_err) = route(
            "POST",
            "/api/assets/clean",
            &json!({
                "path": vault.display().to_string(),
                "attachmentDirs": ["figures"],
                "trashDir": "",
                "permanentDelete": false
            })
            .to_string(),
            &session,
        );
        assert_eq!(code, 400, "{}", body_err);
        assert!(figs.join("drop3.png").is_file());

        // 3. Empty trashDir with permanentDelete=true permanently deletes drop3.png.
        let (code, _, body2) = route(
            "POST",
            "/api/assets/clean",
            &json!({
                "path": vault.display().to_string(),
                "attachmentDirs": ["figures"],
                "trashDir": "",
                "permanentDelete": true
            })
            .to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", body2);
        let v2: Value = serde_json::from_str(&body2).unwrap();
        assert_eq!(v2["removed"], json!(["drop3.png"]));
        assert_eq!(v2["permanentlyDeleted"], true);
        assert!(!figs.join("drop3.png").exists());
        assert!(figs.join("keep.png").is_file());

        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn export_route_embeds_offline_katex_and_protects_math() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Session::new(Engine::new(
            "# 公式测试\n\n设 $\\mathbf{x}_1, \\mathbf{y}_2 \\in \\mathbf{R}^n$。\n\n$$\na_1 &= b_1 \\\\\n$$\n",
        ));
        s.port = 0;
        let session = Arc::new(Mutex::new(s));
        let (code, _, body) = route("POST", "/api/export", r#"{"inline":true}"#, &session);
        assert_eq!(code, 200, "{}", body);
        let v: Value = serde_json::from_str(&body).unwrap();
        let html = v["html"].as_str().unwrap();
        assert!(html.contains("data:font/woff2;base64,"), "missing inlined KaTeX woff2 fonts");
        assert!(!html.contains("url(fonts/KaTeX_"), "stale relative KaTeX font URL remains");
        assert!(html.contains("window.katex.renderToString"), "missing KaTeX render bootstrap");
        assert!(html.contains("data-math-inline=\"1\">\\mathbf{x}_1, \\mathbf{y}_2 \\in \\mathbf{R}^n</span>"));
        assert!(!html.contains("<em>1"));
    }

#[cfg(test)]
mod audit_regression_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn save_no_overwrite_returns_409_and_dedups_parked_tabs() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("mdrs-save-noow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f1 = dir.join("one.md");
        let f2 = dir.join("two.md");
        std::fs::write(&f1, "# One").unwrap();
        std::fs::write(&f2, "# Two").unwrap();

        let mut s = Session::new(Engine::new("# Two"));
        s.engine.set_path_preserving_state(Some(f2.clone()));
        let session = Arc::new(Mutex::new(s));

        // Park f2 and switch to a new untitled tab with dirty edits.
        let (code, _, _) = route("POST", "/api/tab/new", "{}", &session);
        assert_eq!(code, 200);
        route("POST", "/api/edit", r#"{"text":"unsaved title"}"#, &session);

        // Save-As with noOverwrite=true to an existing file returns 409.
        let (code, _, err_body) = route(
            "POST",
            "/api/save",
            &json!({ "path": f1.display().to_string(), "noOverwrite": true }).to_string(),
            &session,
        );
        assert_eq!(code, 409, "{}", err_body);

        // Save-As without noOverwrite onto parked f2 deduplicates the parked tab and returns tabs.
        let (code, _, ok_body) = route(
            "POST",
            "/api/save",
            &json!({ "path": f2.display().to_string(), "noOverwrite": false }).to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", ok_body);
        let v: Value = serde_json::from_str(&ok_body).unwrap();
        let tabs = v["tabs"]["tabs"].as_array().unwrap();
        assert_eq!(tabs.len(), 1, "expected parked duplicate tab to be deduplicated");
        assert_eq!(std::fs::read_to_string(&f2).unwrap(), "unsaved title");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_preserves_unsaved_open_tab_refs_and_non_image_files() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("mdrs-clean-extra-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let att = dir.join("assets");
        std::fs::create_dir_all(&att).unwrap();
        std::fs::write(att.join("live-unsaved.png"), b"png").unwrap();
        std::fs::write(att.join("unused.png"), b"old").unwrap();
        std::fs::write(att.join("readme.md"), "keep non-image").unwrap();
        std::fs::write(att.join("paper.pdf"), "%PDF-keep").unwrap();
        std::fs::write(dir.join("saved.md"), "empty").unwrap();

        let mut engine = Engine::new("![live](assets/live-unsaved.png)\n");
        engine.set_path_preserving_state(Some(dir.join("draft.md")));
        let mut s = Session::new(engine);
        s.workspace_root = Some(dir.clone());
        let session = Arc::new(Mutex::new(s));

        let (code, _, body) = route(
            "POST",
            "/api/assets/clean",
            &json!({ "path": dir.display().to_string() }).to_string(),
            &session,
        );
        assert_eq!(code, 200, "{}", body);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["removed"], json!(["unused.png"]));
        assert!(att.join("live-unsaved.png").is_file());
        assert!(att.join("readme.md").is_file());
        assert!(att.join("paper.pdf").is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_allows_case_only_and_dotted_folder_names() {
        let dir = std::env::temp_dir().join(format!("mdrs-rename-case-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.md");
        std::fs::write(&file, "# hi").unwrap();
        let folder = dir.join("v1");
        std::fs::create_dir_all(&folder).unwrap();

        let renamed_file = crate::files::rename(&file.display().to_string(), "Note.md").unwrap();
        assert!(renamed_file.ends_with("Note.md"));
        let renamed_dir = crate::files::rename(&folder.display().to_string(), "v1.2").unwrap();
        assert!(renamed_dir.ends_with("v1.2"));
        assert!(std::path::Path::new(&renamed_dir).is_dir());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trash_collision_entry_restores_and_purge_respects_mtime() {
        let _guard = crate::history::ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("mdrs-trash-col-{}", std::process::id()));
        let home = dir.join("home");
        let trash = home.join("trash");
        let restore_dir = dir.join("notes");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&trash).unwrap();
        std::fs::create_dir_all(&restore_dir).unwrap();
        let prev_home = std::env::var_os("DIANMO_HOME");
        std::env::set_var("DIANMO_HOME", &home);

        let collided = trash.join("1700000000_2-dup.md");
        std::fs::write(&collided, "# collided").unwrap();
        let restored = crate::files::restore(
            &collided.display().to_string(),
            &restore_dir.display().to_string(),
        )
        .unwrap();
        assert!(restored.ends_with("dup.md"));
        assert!(restore_dir.join("dup.md").is_file());

        let fresh_with_old_stamp = trash.join("1000-recent.md");
        std::fs::write(&fresh_with_old_stamp, "# fresh").unwrap();
        let purged = crate::files::purge_trash(7);
        assert_eq!(purged, 0);
        assert!(fresh_with_old_stamp.is_file());

        if let Some(prev) = prev_home {
            std::env::set_var("DIANMO_HOME", prev);
        } else {
            std::env::remove_var("DIANMO_HOME");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_local_image_strips_fragment_and_query() {
        let dir = std::env::temp_dir().join(format!("mdrs-img-frag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let assets = dir.join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(assets.join("pic.png"), b"PNGDATA").unwrap();

        let hit = resolve_local_image_in_workspace(&dir, Some(&dir), "assets/pic.png?v=2#center");
        assert!(hit.is_some());
        assert_eq!(hit.unwrap().0, b"PNGDATA");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fs_watch_auto_reloads_clean_and_guards_dirty_buffer() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("mdrs-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("watch.md");
        std::fs::write(&file, "# v1\n").unwrap();

        let engine = Engine::open(&file).unwrap();
        let session = Arc::new(Mutex::new(Session::new(engine)));

        // Unchanged initially
        let (code, _, body) = route("POST", "/api/fs/watch", "{}", &session);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["changed"], false);

        // External edit while buffer is clean -> auto-reloads
        std::fs::write(&file, "# v2 external longer content\n").unwrap();
        let (code, _, body) = route("POST", "/api/fs/watch", "{}", &session);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["changed"], true);
        assert_eq!(v["reloaded"], true);
        assert_eq!(v["text"], "# v2 external longer content\n");

        // Local edit makes buffer dirty, then external write happens -> conflict, NOT overwritten
        route("POST", "/api/edit", r##"{"text":"# local unsaved\n"}"##, &session);
        std::fs::write(&file, "# v3 external conflict version with more bytes\n").unwrap();
        let (code, _, body) = route("POST", "/api/fs/watch", "{}", &session);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["changed"], true);
        assert_eq!(v["conflict"], true);
        assert_eq!(lock_session(&session).engine.text(), "# local unsaved\n");

        // Explicit reload replaces buffer and preserves a snapshot of the local unsaved work
        let (code, _, body) = route("POST", "/api/fs/reload", r#"{"action":"reload"}"#, &session);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["reloaded"], true);
        assert_eq!(v["text"], "# v3 external conflict version with more bytes\n");
        let has_local_snap = lock_session(&session)
            .snapshots
            .iter()
            .any(|s| s.text == "# local unsaved\n");
        assert!(has_local_snap);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_docx_and_png_html_and_backlinks_routes_work() {
        let _env_guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("mdrs-tier12-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("核心概念.md");
        std::fs::write(
            &target,
            "# 核心概念\n\n公式 $a^2 + b^2 = c^2$ 与流程图：\n\n```mermaid\ngraph LR\n  A --> B\n```\n",
        )
        .unwrap();
        std::fs::write(dir.join("索引.md"), "请先阅读 [[核心概念]]。\n").unwrap();

        let engine = Engine::open(&target).unwrap();
        let session = Arc::new(Mutex::new(Session::new(engine)));
        lock_session(&session).workspace_root = Some(dir.clone());

        // 1. Backlinks route
        let (code, _, body) = route("POST", "/api/fs/backlinks", "{}", &session);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["backlinks"].as_array().unwrap().len(), 1);
        assert_eq!(v["backlinks"][0]["name"], "索引.md");

        // 2. PNG HTML route includes Mermaid script and height probe
        let (code, _, body) = route("POST", "/api/export/png-html", r#"{"dark":true,"widthPx":800}"#, &session);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        let html = v["html"].as_str().unwrap();
        assert!(html.contains("/vendor/mermaid.min.js"));
        assert!(html.contains("MDRS_PNG_H:"));

        // 3. Inline DOCX route produces valid base64 ZIP with OMML
        let (code, _, body) = route("POST", "/api/export/docx", r#"{"inline":true}"#, &session);
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        let b64 = v["docxBase64"].as_str().unwrap();
        let raw = decode_base64(b64).expect("valid base64");
        assert!(raw.starts_with(b"PK\x03\x04"));
        assert!(String::from_utf8_lossy(&raw).contains("<m:oMath>"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}