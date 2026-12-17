#[cfg(not(target_os = "android"))]
pub mod desktop;
pub mod draft;
pub mod files;
pub mod history;
pub mod recent;
pub mod update;
pub mod version;
pub mod keymap;
pub mod pins;
pub mod prefs;
pub mod server;

use std::ffi::c_void;
use std::sync::OnceLock;
use mdcore::{Doc, Engine};
use serde_json::json;

/// Where the built-in welcome note lives when the editor starts with no file.
///
/// It sits next to the history and draft stores so the app owns one directory
/// (`%APPDATA%\dianmo` on Windows, `~/.config/dianmo` on Linux, Application
/// Support on macOS) instead of scattering files into the user's documents.
pub fn default_note_path() -> std::path::PathBuf {
    let mut dir = crate::history::root();
    dir.pop();
    dir.push("notes");
    dir.push("欢迎使用点墨.md");
    dir
}

fn legacy_default_document() -> String {
    let fence: &str = "\u{60}\u{60}\u{60}";
    let mut s = String::new();
    s.push_str("# 欢迎使用点墨\n\n");
    s.push_str("点墨是一个用 **Rust** 写引擎的 Markdown 编辑器：打字处即时渲染，源文本始终是普通的 .md 文件。\n\n");
    s.push_str("## 行内语法\n\n");
    s.push_str("- **粗体**、*斜体*、~~删除线~~、==高亮==\n");
    s.push_str("- [x] 已完成的任务（点一下方框即可切换）\n");
    s.push_str("- [ ] 待办任务\n");
    s.push_str("- 行内代码 `let x = 42;` 与 [一个链接](https://example.com)\n\n");
    s.push_str("> [!NOTE]\n");
    s.push_str("> 支持提示框、表格、代码高亮、数学公式与大纲跳转。\n\n");
    s.push_str("## 表格\n\n");
    s.push_str("| 功能 | 说明 |\n|---|---|\n| 即时渲染 | 光标处显示标记，其余位置显示效果 |\n| 多标签 | 桌面端一个窗口打开多篇 |\n| 版本历史 | 每次保存留一个快照 |\n\n");
    s.push_str("## 代码\n\n");
    s.push_str(fence);
    s.push_str("rust\nfn main() {\n    println!(\"hello from dianmo\");\n}\n");
    s.push_str(fence);
    s.push_str("\n");
    s
}

/// Create the welcome note on first run (never overwriting an edited one,
/// while seamlessly upgrading an untouched legacy welcome note).
pub fn ensure_default_note() -> std::io::Result<std::path::PathBuf> {
    let path = default_note_path();
    if path.exists() {
        if let Ok(existing) = std::fs::read_to_string(&path) {
            if existing.replace("\r\n", "\n").trim() == legacy_default_document().trim() {
                let _ = std::fs::write(&path, default_document());
            }
        }
        return Ok(path);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Older builds kept this document in memory only, keyed "untitled". If
    // such a crash draft is still around it is the user's own text for this
    // very note, so it wins over the sample text.
    let rescued = crate::draft::load(&crate::draft::key(None)).filter(|t| !t.trim().is_empty());
    match rescued {
        Some(text) => {
            std::fs::write(&path, text)?;
            crate::draft::clear(&crate::draft::key(None));
        }
        None => std::fs::write(&path, default_document())?,
    }
    Ok(path)
}

/// The engine the desktop server starts with: the welcome note on disk, so the
/// session has a real path (sidebar, autosave, version history) from the first
/// launch. Falls back to an unsaved buffer if the directory is not writable.
pub fn default_engine() -> Engine {
    match ensure_default_note() {
        Ok(path) => match Engine::open(&path) {
            Ok(engine) => return engine,
            Err(e) => eprintln!("mdrs: cannot open {}: {}", path.display(), e),
        },
        Err(e) => eprintln!("mdrs: cannot create the default note: {}", e),
    }
    Engine::new(&default_document())
}

/// Open the note that was active before the desktop client last closed; if none
/// exists or that file is gone, fall back to the built-in welcome guide.
pub fn startup_engine() -> Engine {
    let welcome = default_note_path();
    let recent = crate::recent::load();
    if let Some(first) = recent.first() {
        let p = std::path::Path::new(first);
        if p.is_file() && p != welcome.as_path() {
            match Engine::open(p) {
                Ok(engine) => return engine,
                Err(e) => eprintln!("mdrs: cannot reopen {}: {}", p.display(), e),
            }
        }
    }
    default_engine()
}

pub fn default_document() -> String {
    let fence: &str = "\u{60}\u{60}\u{60}";
    let mut s = String::new();
    s.push_str("# 欢迎使用点墨\n\n");
    s.push_str("点墨是一款本地优先的桌面端 Markdown 写作工具，底层由 **Rust** 增量解析引擎驱动：光标所在行保留源码便于精准修改，离开后即刻渲染为舒适的阅读排版。\n\n");
    s.push_str("> [!TIP]\n");
    s.push_str("> 你可以点击上方欢迎卡片直接**打开笔记文件夹**，也可以直接把本地 `.md` 文件或整个笔记库拖进窗口；下次启动会自动回到你上一次关闭时正在阅读的笔记。\n\n");
    s.push_str("## 桌面端常用工作流\n\n");
    s.push_str("- **目录树与附件图片**：左侧打开笔记文件夹后，`attachment/` 等目录内的图片会以图标列出，点击即可预览大图并一键插入 `![[文件名]]`\n");
    s.push_str("- **6 套护眼桌面配色**：右上角设置 → 外观与字体，可在 **森苔护眼 / 油墨纸本 / 松烟玫瑰 / 拿铁摩卡 / 青金石 / 极光冷灰** 间实时切换\n");
    s.push_str("- **沉浸与防误触**：左下角随时切换 `</>` 源码模式、专注模式（淡化非当前段落）与只读锁定\n");
    s.push_str("- **多标签与快照**：顶部支持多篇笔记标签并行编辑，每次保存均保留独立版本历史与回收站保护[^1]\n\n");
    s.push_str("## 排版与公式示例\n\n");
    s.push_str("- 行内格式：**粗体**、*斜体*、~~删除线~~、==荧光高亮==、行内代码 `let ink = \"dianmo\";` 与 [官网文档](https://github.com/YouRanxi/dianmo)\n");
    s.push_str("- [x] 点一下前方方框即可切换任务状态\n");
    s.push_str("- [ ] 试着点击这行文字，看看即时源码与预览之间的切换\n");
    s.push_str("- 行内数学公式：$E = mc^2$，或高斯积分块级公式：\n\n");
    s.push_str("$$\n\\int_{-\\infty}^{\\infty} e^{-x^2}\\,dx = \\sqrt{\\pi}\n$$\n\n");
    s.push_str("## 常用快捷键速查\n\n");
    s.push_str("| 快捷键 | 功能 | 说明 |\n|---|---|---|\n");
    s.push_str("| `Ctrl + O` | 打开笔记 | 呼出系统原生文件框 |\n");
    s.push_str("| `Ctrl + S` | 保存笔记 | 自动生成一条版本快照 |\n");
    s.push_str("| `Ctrl + P` | 快速跳转 | 全库模糊搜索并直达任意笔记 |\n");
    s.push_str("| `Ctrl + F` | 查找替换 | 支持大小写、全字与正则匹配 |\n");
    s.push_str("| `Ctrl + Shift + L` | 折叠侧栏 | 配合底部「专注」进入沉浸写作 |\n");
    s.push_str("| `Ctrl + ,` | 偏好设置 | 主题风格、字体与快捷键自定义 |\n\n");
    s.push_str("## 代码高亮示例\n\n");
    s.push_str(fence);
    s.push_str("rust\nfn main() {\n    println!(\"你好，点墨 —— 让写作回归平静\");\n}\n");
    s.push_str(fence);
    s.push_str("\n\n");
    s.push_str(fence);
    s.push_str("python\ndef summarize(words: int) -> str:\n    return f\"本篇共 {words} 字，本地安全保存\"\n");
    s.push_str(fence);
    s.push_str("\n\n");
    s.push_str("[^1]: 所有笔记、历史快照与回收站数据均保存在本地应用目录中，支持直接导出为独立 HTML 或矢量 PDF。\n");
    s
}

/// Minimal JNI invoke table layout so we can move strings across the boundary
/// without pulling in the `jni` crate.
///
/// The prefix must line up with `JNINativeInterface` in jni.h: after the
/// reserved slots come NewString(163), GetStringLength(164), GetStringChars(165)
/// and ReleaseStringChars(166).
#[repr(C)]
pub struct JNINativeInterface {
    reserved: [*const c_void; 163],
    new_string: unsafe extern "C" fn(
        env: *mut *const JNINativeInterface,
        chars: *const u16,
        len: i32,
    ) -> *mut c_void,
    get_string_length: unsafe extern "C" fn(env: *mut *const JNINativeInterface, s: *mut c_void) -> i32,
    get_string_chars: unsafe extern "C" fn(
        env: *mut *const JNINativeInterface,
        s: *mut c_void,
        is_copy: *mut u8,
    ) -> *const u16,
    release_string_chars: unsafe extern "C" fn(
        env: *mut *const JNINativeInterface,
        s: *mut c_void,
        chars: *const u16,
    ),
}

/// JNI strings are UTF-16 code units, not UTF-8.
///
/// The earlier version read `GetStringUTFChars` output as UTF-8. That is
/// *modified* UTF-8: a character outside the BMP (an emoji, an extension-B
/// ideograph) arrives as a CESU-8 surrogate pair — bytes that are not valid
/// UTF-8 — so `to_string_lossy` replaced it with U+FFFD and the next save wrote
/// the replacement back over the user's file. UTF-16 has no such gap, and it
/// also survives embedded NULs.
unsafe fn jstring_to_rust(env: *mut *const JNINativeInterface, js: *mut c_void) -> String {
    if env.is_null() || js.is_null() {
        return String::new();
    }
    let iface = &**env;
    let len = (iface.get_string_length)(env, js);
    if len <= 0 {
        return String::new();
    }
    let ptr = (iface.get_string_chars)(env, js, std::ptr::null_mut());
    if ptr.is_null() {
        return String::new();
    }
    let units = std::slice::from_raw_parts(ptr, len as usize);
    let out = String::from_utf16_lossy(units);
    (iface.release_string_chars)(env, js, ptr);
    out
}

unsafe fn rust_to_jstring(env: *mut *const JNINativeInterface, s: &str) -> *mut c_void {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    let iface = &**env;
    let units: Vec<u16> = s.encode_utf16().collect();
    (iface.new_string)(env, units.as_ptr(), units.len() as i32)
}

/// JNI: Parse markdown text using Rust `mdcore` and return structured JSON for native Android Views
/// (blocks, runs, parsed tables, outline headings, and CJK-aware word/char/minute stats).
#[no_mangle]
#[allow(private_interfaces)]
pub unsafe extern "C" fn Java_rs_mdrs_app_MainActivity_nativeParse(
    env: *mut *const JNINativeInterface,
    _class: *mut c_void,
    jtext: *mut c_void,
    active_line: i32,
) -> *mut c_void {
    let text = jstring_to_rust(env, jtext);
    let doc = Doc::new(&text);
    let active = if active_line >= 0 { Some(active_line as usize) } else { None };
    let view = mdcore::render::build(&doc, active);
    // View only. The native UI never read the exported HTML, and running a full
    // pulldown-cmark export on every refresh was the most expensive thing on the
    // Android render path (it is called once per keystroke in the native UI).
    let payload = json!({ "view": view });
    rust_to_jstring(env, &payload.to_string())
}

/// One process-wide session behind the embedded (JNI) transport. The HTTP server
/// in the desktop build keeps its own session; here the WebView calls straight
/// into the same routing table, so both UIs share one engine implementation.
static API_SESSION: OnceLock<std::sync::Arc<std::sync::Mutex<crate::server::Session>>> = OnceLock::new();

fn api_session() -> &'static std::sync::Arc<std::sync::Mutex<crate::server::Session>> {
    API_SESSION.get_or_init(|| {
        std::sync::Arc::new(std::sync::Mutex::new(crate::server::Session::new(Engine::new(
            &default_document(),
        ))))
    })
}

/// Dispatch a request against the shared session and return the JSON body.
pub fn api(method: &str, path: &str, body: &str) -> String {
    let session = api_session();
    let (_status, _ctype, payload) = crate::server::route(method, path, body, session);
    payload
}

/// Load a file into the shared session so autosave has a real target.
pub fn open_in_session(path: &str) -> String {
    let session = api_session();
    let mut guard = match session.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    match Engine::open(std::path::Path::new(path)) {
        Ok(engine) => {
            guard.load_document(engine);
            let state = serde_json::to_value(guard.engine.state()).unwrap_or(serde_json::Value::Null);
            json!({ "ok": true, "state": state }).to_string()
        }
        Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
    }
}

/// JNI: whole HTTP surface for the WebView bridge.
#[no_mangle]
#[allow(private_interfaces)]
pub unsafe extern "C" fn Java_rs_mdrs_app_MainActivity_nativeApi(
    env: *mut *const JNINativeInterface,
    _class: *mut c_void,
    jmethod: *mut c_void,
    jpath: *mut c_void,
    jbody: *mut c_void,
) -> *mut c_void {
    let method = jstring_to_rust(env, jmethod);
    let path = jstring_to_rust(env, jpath);
    let body = jstring_to_rust(env, jbody);
    rust_to_jstring(env, &api(&method, &path, &body))
}

/// Replace the session document with text the Android side already read
/// through a SAF content URI (the app cannot open /sdcard paths directly).
///
/// `path` is the document identity the shell uses (a `content://` URI). Keeping
/// it means drafts, version history and the tab title follow the document the
/// user actually opened instead of one shared "untitled" slot.
pub fn open_text_in_session(text: &str, path: Option<&str>) -> String {
    let session = api_session();
    let mut guard = match session.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    let mut engine = Engine::new(text);
    if let Some(p) = path.filter(|p| !p.is_empty()) {
        engine.attach_path(p);
    }
    guard.load_document(engine);
    let state = serde_json::to_value(guard.engine.state()).unwrap_or(serde_json::Value::Null);
    json!({ "ok": true, "state": state }).to_string()
}

/// JNI: hand over document text read from a content URI.
#[no_mangle]
#[allow(private_interfaces)]
pub unsafe extern "C" fn Java_rs_mdrs_app_MainActivity_nativeOpenText(
    env: *mut *const JNINativeInterface,
    _class: *mut c_void,
    jtext: *mut c_void,
) -> *mut c_void {
    let text = jstring_to_rust(env, jtext);
    rust_to_jstring(env, &open_text_in_session(&text, None))
}

/// JNI: hand over document text plus the identity it was opened through.
#[no_mangle]
#[allow(private_interfaces)]
pub unsafe extern "C" fn Java_rs_mdrs_app_MainActivity_nativeOpenTextAt(
    env: *mut *const JNINativeInterface,
    _class: *mut c_void,
    jtext: *mut c_void,
    jpath: *mut c_void,
) -> *mut c_void {
    let text = jstring_to_rust(env, jtext);
    let path = jstring_to_rust(env, jpath);
    rust_to_jstring(env, &open_text_in_session(&text, Some(&path)))
}

/// JNI: open a note file before the WebView starts.
#[no_mangle]
#[allow(private_interfaces)]
pub unsafe extern "C" fn Java_rs_mdrs_app_MainActivity_nativeOpen(
    env: *mut *const JNINativeInterface,
    _class: *mut c_void,
    jpath: *mut c_void,
) -> *mut c_void {
    let path = jstring_to_rust(env, jpath);
    rust_to_jstring(env, &open_in_session(&path))
}

/// JNI: Default welcome markdown document.
#[no_mangle]
#[allow(private_interfaces)]
pub unsafe extern "C" fn Java_rs_mdrs_app_MainActivity_nativeDefaultDoc(
    env: *mut *const JNINativeInterface,
    _class: *mut c_void,
) -> *mut c_void {
    rust_to_jstring(env, &default_document())
}

/// JNI: Legacy local server starter (kept for backwards compatibility).
#[no_mangle]
pub extern "C" fn Java_rs_mdrs_app_MainActivity_startServer(
    _env: *mut c_void,
    _class: *mut c_void,
    port: i32,
) -> i32 {
    static STARTED: OnceLock<i32> = OnceLock::new();
    let p = if (1024..=65535).contains(&port) { port as u16 } else { 7801 };
    *STARTED.get_or_init(|| {
        let engine = Engine::new(&default_document());
        match server::serve(engine, p, false) {
            Ok(url) => url
                .rsplit(':')
                .next()
                .and_then(|s| s.trim_end_matches('/').parse::<i32>().ok())
                .unwrap_or(p as i32),
            Err(_) => -1,
        }
    })
}
#[cfg(test)]
mod transport_tests {
    #[test]
    fn api_boot_reaches_the_router() {
        let payload = crate::api("GET", "/api/boot", "");
        let v: serde_json::Value = serde_json::from_str(&payload).expect("json");
        assert!(v.get("view").is_some(), "{}", payload);
        assert!(v.get("token").is_some());
    }

    #[test]
    fn api_edit_updates_the_shared_session() {
        crate::api("POST", "/api/edit", r##"{"text":"# hello\n\nworld\n"}"##);
        let boot = crate::api("GET", "/api/boot", "");
        let v: serde_json::Value = serde_json::from_str(&boot).expect("json");
        assert_eq!(v["text"].as_str().unwrap_or(""), "# hello\n\nworld\n");
    }
}
    #[test]
    fn default_note_is_created_once_and_then_reused() {
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-default-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("DIANMO_HOME", &home);

        let path = crate::default_note_path();
        assert!(path.ends_with("欢迎使用点墨.md"), "{}", path.display());
        assert!(!path.exists(), "nothing is created before the first launch");

        let engine = crate::default_engine();
        assert_eq!(engine.path().map(|p| p.to_path_buf()), Some(path.clone()));
        assert!(path.is_file(), "the welcome note is written to disk");
        assert!(engine.text().contains("欢迎使用点墨"));

        // A later launch must not overwrite what the user wrote.
        std::fs::write(&path, "# 改过了\n").unwrap();
        let again = crate::default_engine();
        assert_eq!(again.text(), "# 改过了\n");

        std::env::remove_var("DIANMO_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }
    #[test]
    fn default_note_rescues_the_orphaned_untitled_draft() {
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-rescue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("DIANMO_HOME", &home);

        // what an older build left behind: an unnamed session with real edits
        crate::draft::save(&crate::draft::key(None), "# 我写了一半\n");
        let path = crate::ensure_default_note().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# 我写了一半\n");
        assert!(crate::draft::load(&crate::draft::key(None)).is_none(), "draft is consumed");

        std::env::remove_var("DIANMO_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn legacy_welcome_note_upgrades_without_overwriting_user_edits() {
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-upgrade-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::env::set_var("DIANMO_HOME", &home);

        let path = crate::default_note_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, legacy_default_document()).unwrap();

        let upgraded = crate::default_engine();
        assert!(upgraded.text().contains("常用快捷键速查"));

        std::fs::write(&path, "# 我的自定义欢迎页\n").unwrap();
        let kept = crate::default_engine();
        assert_eq!(kept.text(), "# 我的自定义欢迎页\n");

        std::env::remove_var("DIANMO_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn startup_engine_restores_last_opened_note_or_falls_back_to_welcome() {
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-startup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("DIANMO_HOME", &home);

        // No recent.json yet -> falls back to welcome note.
        let initial = crate::startup_engine();
        assert_eq!(
            initial.path().map(|p| p.to_path_buf()),
            Some(crate::default_note_path())
        );

        // With a real recent note at index 0 -> restores it directly.
        let note = home.join("last-note.md");
        std::fs::write(&note, "# 上次未写完的笔记\n").unwrap();
        crate::recent::save(&[note.display().to_string()]);
        let restored = crate::startup_engine();
        assert_eq!(restored.text(), "# 上次未写完的笔记\n");

        // If that file disappears -> falls back cleanly to welcome note.
        std::fs::remove_file(&note).unwrap();
        let fallback = crate::startup_engine();
        assert_eq!(
            fallback.path().map(|p| p.to_path_buf()),
            Some(crate::default_note_path())
        );

        std::env::remove_var("DIANMO_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }