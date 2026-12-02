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

/// A document that is not in the foreground. The active document lives in the
/// Session fields themselves, so every existing route keeps working unchanged.
struct ParkedDoc {
    engine: Engine,
    snapshots: Vec<SnapshotEntry>,
    next_snap_id: u64,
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
    pdf_stage: std::collections::HashMap<String, String>,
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
        };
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

    pub fn load_document(&mut self, engine: Engine) {
        self.engine = engine;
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
        self.parked[i] = Some(ParkedDoc {
            engine,
            snapshots,
            next_snap_id: self.next_snap_id,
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
        self.active = index;
        true
    }

    pub fn new_tab(&mut self, engine: Engine) -> usize {
        self.park_active();
        let index = self.parked.len();
        self.parked.push(Some(ParkedDoc {
            engine,
            snapshots: Vec::new(),
            next_snap_id: 1,
        }));
        let parked = self.parked[index].take().expect("just pushed");
        self.engine = parked.engine;
        self.snapshots = parked.snapshots;
        self.next_snap_id = parked.next_snap_id;
        self.active = index;
        index
    }

    pub fn close_tab(&mut self, index: usize) -> bool {
        if self.parked.len() <= 1 || index >= self.parked.len() {
            return false;
        }
        if index == self.active {
            let neighbour = if index + 1 < self.parked.len() { index + 1 } else { index - 1 };
            if !self.switch_to(neighbour) {
                return false;
            }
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
        let s = p.to_string_lossy().replace('\\', "/");
        let s = s.trim_end_matches('/');
        if cfg!(windows) { s.to_lowercase() } else { s.to_string() }
    }

    fn rewrite_engine_path(engine: &mut Engine, old_norm: &str, _old_raw: &str, new_raw: &str) {
        let Some(cur) = engine.path().map(|p| p.to_path_buf()) else { return };
        let cur_norm = Self::norm_cmp_path(&cur);
        if cur_norm == old_norm {
            engine.set_path_preserving_state(Some(PathBuf::from(new_raw)));
            return;
        }
        let prefix = format!("{}/", old_norm);
        if let Some(tail_norm) = cur_norm.strip_prefix(&prefix) {
            let cur_parts: Vec<String> = cur
                .to_string_lossy()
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
                engine.set_path_preserving_state(Some(rebuilt));
            }
        }
    }

    /// Keep open tabs (foreground + parked) aligned when a file or folder is renamed/moved.
    fn repath_open_tabs(&mut self, old_path: &str, new_path: &str) {
        crate::history::migrate(old_path, new_path);
        let old_norm = Self::norm_cmp_path(std::path::Path::new(old_path));
        Self::rewrite_engine_path(&mut self.engine, &old_norm, old_path, new_path);
        for slot in &mut self.parked {
            if let Some(p) = slot.as_mut() {
                Self::rewrite_engine_path(&mut p.engine, &old_norm, old_path, new_path);
            }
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
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && actual_port < port.saturating_add(50) => {
                actual_port += 1;
            }
            Err(e) => return Err(e),
        }
    };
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
    s.engine
        .path()
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

/// Resolve an image reference against the document directory.
///
/// Everything outside that directory is refused: an absolute path, any `..`
/// component, and — after canonicalising both sides — anything that still
/// escapes through a symlink. The editor never needs to read a picture that
/// does not sit next to the note, so this is a closed rule rather than a
/// best-effort filter.
fn resolve_local_image(base: &std::path::Path, raw_src: &str) -> Option<(Vec<u8>, &'static str)> {
    let decoded = decode_percent(raw_src);
    // Tolerate the leading slash the browser gives "/assets/x.png".
    let rel = decoded.trim_start_matches('/');
    let candidate = PathBuf::from(rel);
    if candidate.is_absolute() || candidate.as_os_str().is_empty() {
        return None;
    }
    // Only plain names: rejects "..", ".", drive prefixes and UNC roots.
    if !candidate
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    let ext = candidate.extension()?.to_str()?;
    let mime = image_mime(ext)?;
    let base = std::fs::canonicalize(base).ok()?;
    let read_confined = |p: &std::path::Path| -> Option<(Vec<u8>, &'static str)> {
        let full = std::fs::canonicalize(p).ok()?;
        if !full.starts_with(&base) || !full.is_file() {
            return None;
        }
        let bytes = std::fs::read(&full).ok()?;
        Some((bytes, mime))
    };
    if let Some(hit) = read_confined(&base.join(&candidate)) {
        return Some(hit);
    }
    // Obsidian `![[image.png]]` embeds often store files inside `assets/` or
    // neighboring vault folders without a path prefix.
    if candidate.components().count() == 1 {
        let file_name = candidate.file_name()?.to_string_lossy().to_string();
        for sub in ["assets", "attachments", "images"] {
            if let Some(hit) = read_confined(&base.join(sub).join(&file_name)) {
                return Some(hit);
            }
        }
        let mut stack = vec![base.clone()];
        let mut seen = 0usize;
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for entry in rd.flatten() {
                seen += 1;
                if seen > 500 {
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
                } else if name_str.eq_ignore_ascii_case(&file_name) {
                    if let Some(hit) = read_confined(&path) {
                        return Some(hit);
                    }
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
                .map(|v| v.to_string())
        } else if !clean.starts_with("/api/pdf-stage/")
            && !matches!(
                clean,
                "/" | "/index.html" | "/app.css" | "/app.js" | "/vendor/katex.min.js" | "/vendor/katex.min.css" | "/vendor/hljs.min.js" | "/api/boot"
            )
        {
            Some(clean.trim_start_matches('/').to_string())
        } else {
            None
        };
        if let Some(rel) = img_target {
            let base = {
                let s = lock_session(&session);
                doc_base_dir(&s)
            };
            if let Some((bytes, mime)) = resolve_local_image(&base, &rel) {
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
            let mut s = lock_session(&session);
            // Drafts are keyed by document path, so an untitled note that is
            // saved under a new name leaves its "untitled" draft behind; the
            // next cold start would then offer that stale text for restore.
            let draft_before = s
                .engine
                .path()
                .map(|p| crate::draft::key(Some(&p.display().to_string())))
                .unwrap_or_else(|| crate::draft::key(None));
            match s.engine.save(path.as_deref()) {
                Ok(p) => {
                    s.record_snapshot();
                    s.remember_recent(&p.display().to_string());
                    let key = crate::draft::key(Some(&p.display().to_string()));
                    crate::draft::clear(&key);
                    if key != draft_before {
                        crate::draft::clear(&draft_before);
                    }
                    (
                        200,
                        "application/json",
                        json!({ "saved": p.display().to_string(), "state": s.state_json() }).to_string(),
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
            if let Some(p) = new_path {
                if p != s.doc_identity() {
                    s.engine.set_path_preserving_state(Some(PathBuf::from(&p)));
                    s.hydrate_history();
                }
            }
            s.engine.mark_saved();
            s.record_snapshot();
            (200, "application/json", json!({ "state": s.state_json() }).to_string())
        }
        ("POST", "/api/repath") => with_json(body, |v| {
            let old_path = v.get("oldPath").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let new_path = v.get("newPath").and_then(Value::as_str).map(str::trim).unwrap_or("");
            let mut s = lock_session(&session);
            if !new_path.is_empty() {
                if !old_path.is_empty() {
                    crate::history::migrate(old_path, new_path);
                }
                s.engine.set_path_preserving_state(Some(PathBuf::from(new_path)));
            } else {
                s.engine.set_path_preserving_state(None);
            }
            (200, "application/json", json!({ "state": s.state_json() }).to_string())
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
            (200, "application/json", s.snapshot(Some(0)).to_string())
        }),
        ("POST", "/api/tab/close") => with_json(body, |v| {
            let index = v.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
            let mut s = lock_session(&session);
            s.close_tab(index);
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
                    let _ = s.engine.save(Some(&cur));
                    s.record_snapshot();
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
            let s = lock_session(&session);
            let base = doc_base_dir(&s);
            match crate::files::clean_unused_assets(&base) {
                Ok(removed) => (200, "application/json", json!({ "removed": removed }).to_string()),
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }
        ("POST", "/api/fs/list") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            match crate::files::list_dir(path) {
                Ok((dirs, files)) => (
                    200,
                    "application/json",
                    json!({ "path": path, "dirs": dirs, "files": files }).to_string(),
                ),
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
            match crate::files::rename(path, name) {
                Ok(next) => {
                    crate::pins::repath(path, &next);
                    let mut s = lock_session(&session);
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
                    let mut s = lock_session(&session);
                    s.detach_deleted_tabs(path);
                    (200, "application/json", json!({ "trash": trash, "state": s.state_json(), "tabs": s.tabs_json() }).to_string())
                }
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/fs/move") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let dir = v.get("dir").and_then(Value::as_str).unwrap_or("");
            match crate::files::move_to(path, dir) {
                Ok(next) => {
                    crate::pins::repath(path, &next);
                    let mut s = lock_session(&session);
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
        ("POST", "/api/image/save") => with_json(body, |v| {
            let data = v.get("data").and_then(Value::as_str).unwrap_or("");
            let raw_name = v.get("name").and_then(Value::as_str).unwrap_or("image.png");
            let b64 = match data.split_once(";base64,") {
                Some((_, b)) => b,
                None => data,
            };
            let bytes = match decode_base64(b64) {
                Some(b) if !b.is_empty() => b,
                _ => return (400, "application/json", json!({ "error": "无效的图片数据" }).to_string()),
            };
            let ext = std::path::Path::new(raw_name)
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| image_mime(e).is_some())
                .unwrap_or("png");
            let base = {
                let s = lock_session(&session);
                doc_base_dir(&s)
            };
            let assets_dir = base.join("assets");
            if let Err(e) = std::fs::create_dir_all(&assets_dir) {
                return (500, "application/json", json!({ "error": format!("无法创建 assets 目录: {}", e) }).to_string());
            }
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let fname = format!("img-{}.{}", ts, ext);
            let full_path = assets_dir.join(&fname);
            if let Err(e) = std::fs::write(&full_path, &bytes) {
                return (500, "application/json", json!({ "error": format!("保存图片失败: {}", e) }).to_string());
            }
            let rel = format!("assets/{}", fname);
            (200, "application/json", json!({ "url": rel, "path": full_path.display().to_string() }).to_string())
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
            let html = s.engine.html_with(raw);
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
            let html = lock_session(&session).pdf_stage.remove(token);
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
        ("POST", "/api/export/pdf") => with_json(body, |v| {
            let (html, port, out_path, stage_id) = {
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
                s.pdf_stage.insert(stage_id.clone(), html.clone());
                (html, s.port, out, stage_id)
            };
            // IMPORTANT: the session mutex is now dropped so headless Chromium can
            // fetch /api/pdf-stage/<id>, /vendor/* and /api/asset without deadlocking.
            let res = render_pdf_via_browser(port, &stage_id, &html, &out_path, &session);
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

fn default_pdf_path(s: &Session) -> String {
    if let Some(p) = s.engine.path() {
        let raw = p.to_string_lossy();
        if !raw.contains("://") {
            let mut pdf = p.to_path_buf();
            pdf.set_extension("pdf");
            return pdf.display().to_string();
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
    let file = if safe.trim().is_empty() { "export.pdf".to_string() } else { format!("{}.pdf", safe.trim()) };
    doc_base_dir(s).join(file).display().to_string()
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

fn render_pdf_via_browser(
    port: u16,
    stage_id: &str,
    html: &str,
    out_path: &std::path::Path,
    session: &Arc<Mutex<Session>>,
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
    let _ = std::fs::remove_file(&abs_out);

    let profile_dir = std::env::temp_dir().join(format!("mdrs-pdf-{}", generate_token()));
    let _ = std::fs::create_dir_all(&profile_dir);
    let url = format!("http://127.0.0.1:{}/api/pdf-stage/{}", port, stage_id);

    let run_with_flag = |headless_flag: &str| {
        std::process::Command::new(&browser)
            .arg(headless_flag)
            .arg("--disable-gpu")
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--no-pdf-header-footer")
            .arg("--virtual-time-budget=4000")
            .arg(format!("--user-data-dir={}", profile_dir.display()))
            .arg(format!("--print-to-pdf={}", abs_out.display()))
            .arg(&url)
            .output()
    };

    let first = run_with_flag("--headless=new");
    let mut ok = first.as_ref().map(|o| o.status.success()).unwrap_or(false) && abs_out.is_file();
    if !ok {
        lock_session(session).pdf_stage.insert(stage_id.to_string(), html.to_string());
        let second = run_with_flag("--headless");
        ok = second.as_ref().map(|o| o.status.success()).unwrap_or(false) && abs_out.is_file();
        if !ok {
            let _ = std::fs::remove_dir_all(&profile_dir);
            let msg = second
                .or(first)
                .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
                .unwrap_or_else(|e| e.to_string());
            return Err(if msg.is_empty() {
                "浏览器生成 PDF 失败".to_string()
            } else {
                format!("生成 PDF 失败: {}", msg)
            });
        }
    }
    let _ = std::fs::remove_dir_all(&profile_dir);

    let bytes = std::fs::read(&abs_out).map_err(|e| format!("读取生成文件失败: {}", e))?;
    if !bytes.starts_with(b"%PDF-") {
        let _ = std::fs::remove_file(&abs_out);
        return Err("生成的输出不是有效的 PDF 文件".to_string());
    }
    Ok(bytes.len() as u64)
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
}
    #[test]
    fn tabs_keep_their_own_text() {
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
        let mut s = Session::new(Engine::new("one"));
        s.new_tab(Engine::new("two"));
        assert!(!s.close_tab(99));
        assert!(s.close_tab(1));
        assert!(!s.close_tab(0));
    }

    #[test]
    fn repath_handles_unicode_folders_without_panicking() {
        let mut s = Session::new(Engine::new("hi"));
        s.engine.set_path_preserving_state(Some(PathBuf::from("C:/笔记İ/folder/doc.md")));
        s.repath_open_tabs("C:/笔记İ/folder", "C:/笔记/newfolder");
        let p = s.engine.path().unwrap().to_string_lossy().replace('\\', "/");
        assert!(p.ends_with("newfolder/doc.md"), "{}", p);
    }