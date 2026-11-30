pub mod draft;
pub mod files;
pub mod history;
pub mod recent;
pub mod update;
pub mod version;
pub mod keymap;
pub mod server;

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::OnceLock;
use mdcore::{Doc, Engine};
use serde_json::json;

pub fn default_document() -> String {
    let fence: &str = "\u{60}\u{60}\u{60}";
    let mut s = String::new();
    s.push_str("# 欢迎使用 mdrs\n\n");
    s.push_str("这是一个基于 **Rust 核心引擎 (`mdcore`)** 构建的原生 Markdown 编辑器。\n\n");
    s.push_str("## 行内语法\n\n");
    s.push_str("- **粗体文字**、*斜体文字*、~~删除线~~、==高亮标记==\n");
    s.push_str("- [x] 已完成任务（点击左侧原生复选框直接切换）\n");
    s.push_str("- [ ] 待办任务项\n");
    s.push_str("- 行内代码 `let x = 42;` 与 [外部链接](https://example.com)\n\n");
    s.push_str("> [!NOTE]\n");
    s.push_str("> 支持原生 Callout 提示框、原生表格网格、代码卡片与大纲抽屉跳转。\n\n");
    s.push_str("## 原生表格\n\n");
    s.push_str("| 模块 | 架构 | 状态 |\n|---|---|---|\n| mdcore | Rust 原生引擎 | 运行中 |\n| Android UI | 纯原生 View | 已适配 |\n| 历史与大纲 | JNI 直连 | 零延迟 |\n\n");
    s.push_str("## 代码块\n\n");
    s.push_str(fence);
    s.push_str("rust\nfn main() {\n    println!(\"Hello from native Rust mdcore!\");\n}\n");
    s.push_str(fence);
    s.push_str("\n");
    s
}

/// Minimal JNI invoke table layout so we can read and create `jstring` without external crates.
#[repr(C)]
struct JNINativeInterface {
    reserved: [*const c_void; 167],
    new_string_utf: unsafe extern "C" fn(env: *mut *const JNINativeInterface, utf: *const c_char) -> *mut c_void,
    get_string_utf_length: *const c_void,
    get_string_utf_chars: unsafe extern "C" fn(
        env: *mut *const JNINativeInterface,
        s: *mut c_void,
        is_copy: *mut u8,
    ) -> *const c_char,
    release_string_utf_chars: unsafe extern "C" fn(
        env: *mut *const JNINativeInterface,
        s: *mut c_void,
        utf: *const c_char,
    ),
}

unsafe fn jstring_to_rust(env: *mut *const JNINativeInterface, js: *mut c_void) -> String {
    if env.is_null() || js.is_null() {
        return String::new();
    }
    let iface = &**env;
    let ptr = (iface.get_string_utf_chars)(env, js, std::ptr::null_mut());
    if ptr.is_null() {
        return String::new();
    }
    let out = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    (iface.release_string_utf_chars)(env, js, ptr);
    out
}

unsafe fn rust_to_jstring(env: *mut *const JNINativeInterface, s: &str) -> *mut c_void {
    if env.is_null() {
        return std::ptr::null_mut();
    }
    let iface = &**env;
    let clean = s.replace('\0', "");
    match CString::new(clean) {
        Ok(cstr) => (iface.new_string_utf)(env, cstr.as_ptr()),
        Err(_) => std::ptr::null_mut(),
    }
}

/// JNI: Parse markdown text using Rust `mdcore` and return structured JSON for native Android Views
/// (blocks, runs, parsed tables, outline headings, and CJK-aware word/char/minute stats).
#[no_mangle]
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
    let payload = json!({
        "view": view,
        "html": mdcore::export::to_html(&text, &mdcore::export::ExportOptions::default()),
    });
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
            guard.engine = engine;
            let state = serde_json::to_value(guard.engine.state()).unwrap_or(serde_json::Value::Null);
            json!({ "ok": true, "state": state }).to_string()
        }
        Err(e) => json!({ "ok": false, "error": e.to_string() }).to_string(),
    }
}

/// JNI: whole HTTP surface for the WebView bridge.
#[no_mangle]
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
pub fn open_text_in_session(text: &str) -> String {
    let session = api_session();
    let mut guard = match session.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    guard.engine = Engine::new(text);
    let state = serde_json::to_value(guard.engine.state()).unwrap_or(serde_json::Value::Null);
    json!({ "ok": true, "state": state }).to_string()
}

/// JNI: hand over document text read from a content URI.
#[no_mangle]
pub unsafe extern "C" fn Java_rs_mdrs_app_MainActivity_nativeOpenText(
    env: *mut *const JNINativeInterface,
    _class: *mut c_void,
    jtext: *mut c_void,
) -> *mut c_void {
    let text = jstring_to_rust(env, jtext);
    rust_to_jstring(env, &open_text_in_session(&text))
}

/// JNI: open a note file before the WebView starts.
#[no_mangle]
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
    static STARTED: OnceLock<u16> = OnceLock::new();
    let p = if (1024..=65535).contains(&port) { port as u16 } else { 7801 };
    let actual = *STARTED.get_or_init(|| {
        let engine = Engine::new(&default_document());
        let _ = server::serve(engine, p, false);
        p
    });
    actual as i32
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