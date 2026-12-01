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
    /// Verbatim source mode (the </> toggle).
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
        };
        s.hydrate_history();
        s.record_snapshot();
        if let Some(path) = s.engine.path().map(|p| p.display().to_string()) {
            s.remember_recent(&path);
        }
        s
    }

    // ----- tabs -----

    fn doc_title(engine: &Engine) -> String {
        if let Some(p) = engine.path() {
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
        if self.parked.len() <= 1 {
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
    fn meta_json(&self, active: Option<usize>) -> Value {
        let view = if self.source {
            self.engine.source_view(active)
        } else {
            self.engine.view(active)
        };
        json!({
            "outline": view.outline,
            "stats": view.stats,
            "title": view.title,
            "total": view.lines.len(),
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
    let shared = Arc::new(Mutex::new(Session::new(engine)));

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
    let full = std::fs::canonicalize(base.join(&candidate)).ok()?;
    if !full.starts_with(&base) {
        return None;
    }
    let bytes = std::fs::read(&full).ok()?;
    Some((bytes, mime))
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
        } else if !matches!(
            clean,
            "/" | "/index.html" | "/app.css" | "/app.js" | "/vendor/katex.min.js" | "/vendor/katex.min.css" | "/vendor/hljs.min.js" | "/api/boot"
        ) {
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
            let mut s = lock_session(&session);
            s.engine.mark_saved();
            (200, "application/json", json!({ "state": s.state_json() }).to_string())
        }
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
                .map(|e| json!({ "id": e.id, "time": e.time, "lines": e.lines, "chars": e.chars }))
                .collect();
            (200, "application/json", json!({ "snapshots": list }).to_string())
        }
        ("POST", "/api/snapshots/restore") => with_json(body, |v| {
            let id = v.get("id").and_then(Value::as_u64).unwrap_or(0);
            let mut s = lock_session(&session);
            let found = s.snapshots.iter().find(|e| e.id == id).map(|e| e.text.clone());
            match found {
                Some(text) => {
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
                Ok(p) => match Engine::open(&p) {
                    Ok(e) => {
                        s.engine = e;
                        s.snapshots.clear();
                        s.record_snapshot();
                        (200, "application/json", s.snapshot(Some(0)).to_string())
                    }
                    Err(err) => (400, "application/json", json!({ "error": err.to_string() }).to_string()),
                },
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
                    // if the renamed file is the one on screen, follow it
                    let mut s = lock_session(&session);
                    let open = s.engine.path().map(|cur| cur == std::path::Path::new(path)).unwrap_or(false);
                    if open {
                        let _ = s.engine.save(Some(std::path::Path::new(&next)));
                    }
                    (200, "application/json", json!({ "path": next, "state": s.state_json() }).to_string())
                }
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/fs/delete") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            match crate::files::delete(path) {
                Ok(trash) => (200, "application/json", json!({ "trash": trash }).to_string()),
                Err(e) => (400, "application/json", json!({ "error": e }).to_string()),
            }
        }),
        ("POST", "/api/fs/move") => with_json(body, |v| {
            let path = v.get("path").and_then(Value::as_str).unwrap_or("");
            let dir = v.get("dir").and_then(Value::as_str).unwrap_or("");
            match crate::files::move_to(path, dir) {
                Ok(next) => (200, "application/json", json!({ "path": next }).to_string()),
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
            let s = lock_session(&session);
            let html = s.engine.html_with(raw);
            match std::fs::write(&path, html) {
                Ok(_) => (200, "application/json", json!({ "exported": path }).to_string()),
                Err(e) => (400, "application/json", json!({ "error": e.to_string() }).to_string()),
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

        // inside: relative, and the browser's leading slash
        assert!(resolve_local_image(&base, "assets/ok.png").is_some());
        assert!(resolve_local_image(&base, "/assets/ok.png").is_some());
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