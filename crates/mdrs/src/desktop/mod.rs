//! Native desktop window host (`tao` + `wry`) serving the embedded Rust
//! core and full-fidelity 点墨 desktop UI in a standalone window.

use std::path::PathBuf;
use std::sync::mpsc;

use mdcore::Engine;
use serde_json::Value;
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
#[cfg(windows)]
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
#[cfg(target_os = "linux")]
use tao::platform::unix::WindowExtUnix;
use tao::window::{Icon, Theme, WindowBuilder};
#[cfg(target_os = "linux")]
use wry::WebViewBuilderExtUnix;
use wry::{DragDropEvent, WebViewBuilder};

enum UserEvent {
    TitleChanged(String),
    DropPaths(Vec<PathBuf>),
    DragHover(bool),
    RevealWindow,
    CloseApproved,
    CloseCancelled,
    OpenDialog {
        req: crate::server::DesktopDialogKind,
        tx: mpsc::SyncSender<Option<PathBuf>>,
    },
    ChromeChanged {
        dark: bool,
        caption: Option<(u8, u8, u8)>,
        text: Option<(u8, u8, u8)>,
        border: Option<(u8, u8, u8)>,
        bg: Option<(u8, u8, u8)>,
    },
}

pub fn run(initial_path: Option<PathBuf>) -> Result<(), String> {
    let mut initial_folder: Option<PathBuf> = None;
    let engine = match &initial_path {
        Some(p) if p.is_dir() => {
            initial_folder = Some(p.clone());
            let candidate = crate::startup_engine();
            let inside = candidate
                .path()
                .and_then(|cp| std::fs::canonicalize(cp).ok())
                .zip(std::fs::canonicalize(p).ok())
                .is_some_and(|(cp, dp)| cp.starts_with(&dp));
            if inside {
                candidate
            } else {
                crate::default_engine()
            }
        }
        Some(p) => {
            let open_target = std::fs::canonicalize(p)
                .map(|c| {
                    let s = c.display().to_string();
                    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
                })
                .unwrap_or_else(|_| {
                    if p.is_absolute() {
                        p.clone()
                    } else {
                        std::env::current_dir().unwrap_or_default().join(p)
                    }
                });
            match Engine::open(&open_target) {
                Ok(e) => e,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let mut e = Engine::new("");
                    e.set_path_preserving_state(Some(open_target));
                    e.mark_saved();
                    e
                }
                Err(err) => {
                    eprintln!("mdrs: cannot open {}: {}", open_target.display(), err);
                    Engine::new("")
                }
            }
        }
        None => crate::startup_engine(),
    };

    let base_url = crate::server::serve(engine, 17801, false)
        .map_err(|e| format!("无法启动本地文档引擎服务: {}", e))?;

    let mut start_url = format!("{}/?desktop=1", base_url);
    if let Some(ref folder) = initial_folder {
        let encoded = encode_query(&folder.display().to_string());
        start_url.push_str(&format!("&folder={}", encoded));
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

    #[cfg(target_os = "macos")]
    let _macos_menu = init_macos_menu();

    let proxy_title = event_loop.create_proxy();
    let proxy_drop = event_loop.create_proxy();
    let proxy_ipc = event_loop.create_proxy();
    let proxy_reveal = event_loop.create_proxy();
    let proxy_dialog = event_loop.create_proxy();

    crate::server::register_desktop_dialog_hook(move |req| {
        let (tx, rx) = mpsc::sync_channel(1);
        if proxy_dialog.send_event(UserEvent::OpenDialog { req, tx }).is_err() {
            return None;
        }
        rx.recv().ok().flatten()
    });

    // Clamp initial window dimensions to the primary monitor's logical work area so
    // 1080p@125%/150% laptops never overflow behind the taskbar.
    let (init_w, init_h, init_pos) = if let Some(mon) = event_loop.primary_monitor() {
        let scale = mon.scale_factor().max(1.0);
        let mon_w = mon.size().width as f64 / scale;
        let mon_h = mon.size().height as f64 / scale;
        let w = 1280.0_f64.min((mon_w * 0.90).floor()).max(520.0);
        let h = 840.0_f64.min(((mon_h - 48.0).max(420.0) * 0.90).floor()).max(420.0);
        let mon_pos = mon.position();
        let x = (mon_pos.x as f64 / scale) + ((mon_w - w) * 0.5).max(0.0);
        let y = (mon_pos.y as f64 / scale) + (((mon_h - 48.0) - h) * 0.45).max(0.0);
        (w, h, Some(LogicalPosition::new(x, y)))
    } else {
        (1200.0, 760.0, None)
    };

    let mut builder = WindowBuilder::new()
        .with_title("点墨")
        .with_visible(false)
        .with_inner_size(LogicalSize::new(init_w, init_h))
        .with_min_inner_size(LogicalSize::new(520.0, 420.0))
        .with_window_icon(build_brand_icon(32));

    if let Some(pos) = init_pos {
        builder = builder.with_position(pos);
    }

    #[cfg(windows)]
    {
        builder = builder.with_taskbar_icon(build_brand_icon(128));
    }

    let window = builder
        .build(&event_loop)
        .map_err(|e| format!("无法创建桌面窗口: {}", e))?;

    let init_dark = matches!(window.theme(), Theme::Dark);
    #[cfg(windows)]
    {
        let (cap, txt, brd) = if init_dark {
            ((0x27, 0x2e, 0x33), (0xd3, 0xc6, 0xaa), (0x3d, 0x48, 0x4d))
        } else {
            ((0xf4, 0xf0, 0xd9), (0x5c, 0x6a, 0x72), (0xe6, 0xdf, 0xc8))
        };
        apply_windows_chrome(window.hwnd(), init_dark, Some(cap), Some(txt), Some(brd));
    }

    let init_bg = if init_dark {
        (0x2d, 0x35, 0x3b, 255)
    } else {
        (0xfd, 0xf6, 0xe3, 255)
    };

    let webview_builder = WebViewBuilder::new()
        .with_url(&start_url)
        .with_clipboard(true)
        .with_background_color(init_bg)
        .with_initialization_script("window.__DIANMO_DESKTOP__ = true;")
        .with_ipc_handler(move |req| {
            let Ok(v) = serde_json::from_str::<Value>(req.body()) else {
                return;
            };
            match v.get("type").and_then(Value::as_str) {
                Some("chrome") => {
                    let dark = v.get("dark").and_then(Value::as_bool).unwrap_or(false);
                    let caption = v.get("caption").and_then(Value::as_str).and_then(parse_hex_rgb);
                    let text = v.get("text").and_then(Value::as_str).and_then(parse_hex_rgb);
                    let border = v.get("border").and_then(Value::as_str).and_then(parse_hex_rgb);
                    let bg = v.get("bg").and_then(Value::as_str).and_then(parse_hex_rgb);
                    let _ = proxy_ipc.send_event(UserEvent::ChromeChanged {
                        dark,
                        caption,
                        text,
                        border,
                        bg,
                    });
                }
                Some("close-approved") => {
                    let _ = proxy_ipc.send_event(UserEvent::CloseApproved);
                }
                Some("close-cancelled") => {
                    let _ = proxy_ipc.send_event(UserEvent::CloseCancelled);
                }
                _ => {}
            }
        })
        .with_document_title_changed_handler(move |title| {
            let _ = proxy_title.send_event(UserEvent::TitleChanged(title));
        })
        .with_drag_drop_handler(move |ev| {
            match ev {
                DragDropEvent::Enter { .. } => {
                    let _ = proxy_drop.send_event(UserEvent::DragHover(true));
                }
                DragDropEvent::Leave => {
                    let _ = proxy_drop.send_event(UserEvent::DragHover(false));
                }
                DragDropEvent::Drop { paths, .. } => {
                    let _ = proxy_drop.send_event(UserEvent::DragHover(false));
                    let _ = proxy_drop.send_event(UserEvent::DropPaths(paths));
                }
                _ => {}
            }
            true
        });

    #[cfg(target_os = "linux")]
    let webview_res = match window.default_vbox() {
        Some(vbox) => webview_builder.build_gtk(vbox),
        None => webview_builder.build(&window),
    };
    #[cfg(not(target_os = "linux"))]
    let webview_res = webview_builder.build(&window);

    let webview = webview_res.map_err(|e| {
        format!(
            "无法初始化桌面 WebView 视图: {}（可尝试运行 `mdrs serve` 在浏览器中使用）",
            e
        )
    })?;

    // Guarantee the window reveals promptly even if the first chrome IPC is delayed.
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(350));
        let _ = proxy_reveal.send_event(UserEvent::RevealWindow);
    });

    let mut revealed = false;
    let mut dialog_open = false;
    let mut close_pending = false;
    let mut pending_open: Option<(String, bool)> = None;

    event_loop.run(move |event, _, control_flow| {
        #[cfg(target_os = "macos")]
        let _ = &_macos_menu;
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(UserEvent::TitleChanged(title)) => {
                window.set_title(&title);
            }
            Event::UserEvent(UserEvent::RevealWindow) => {
                if !revealed {
                    revealed = true;
                    window.set_visible(true);
                    if let Some((p_json, is_dir)) = pending_open.take() {
                        let script = format!(
                            "if (window.__dianmoOpenDropped) window.__dianmoOpenDropped({}, {});",
                            p_json, is_dir
                        );
                        let _ = webview.evaluate_script(&script);
                    }
                }
            }
            Event::UserEvent(UserEvent::ChromeChanged {
                dark,
                caption,
                text,
                border,
                bg,
            }) => {
                window.set_theme(Some(if dark { Theme::Dark } else { Theme::Light }));
                if let Some((r, g, b)) = bg {
                    let _ = webview.set_background_color((r, g, b, 255));
                }
                #[cfg(windows)]
                apply_windows_chrome(window.hwnd(), dark, caption, text, border);
                #[cfg(not(windows))]
                let _ = (caption, text, border);
                if !revealed {
                    revealed = true;
                    window.set_visible(true);
                    if let Some((p_json, is_dir)) = pending_open.take() {
                        let script = format!(
                            "if (window.__dianmoOpenDropped) window.__dianmoOpenDropped({}, {});",
                            p_json, is_dir
                        );
                        let _ = webview.evaluate_script(&script);
                    }
                }
            }
            Event::Opened { urls } => {
                if let Some(path) = urls.iter().find_map(|u| u.to_file_path().ok()) {
                    let p_json =
                        serde_json::to_string(&path.display().to_string()).unwrap_or_default();
                    let is_dir = path.is_dir();
                    if revealed {
                        let script = format!(
                            "if (window.__dianmoOpenDropped) window.__dianmoOpenDropped({}, {});",
                            p_json, is_dir
                        );
                        let _ = webview.evaluate_script(&script);
                    } else {
                        pending_open = Some((p_json, is_dir));
                    }
                }
            }
            Event::Reopen {
                has_visible_windows,
                ..
            } => {
                if !has_visible_windows {
                    window.set_visible(true);
                }
            }
            Event::UserEvent(UserEvent::DragHover(on)) => {
                let script = format!("if (window.__dianmoDragHover) window.__dianmoDragHover({});", on);
                let _ = webview.evaluate_script(&script);
            }
            Event::UserEvent(UserEvent::DropPaths(paths)) => {
                if let Some(first) = paths.first() {
                    let p_json =
                        serde_json::to_string(&first.display().to_string()).unwrap_or_default();
                    let is_dir = first.is_dir();
                    let script = format!(
                        "if (window.__dianmoOpenDropped) window.__dianmoOpenDropped({}, {});",
                        p_json, is_dir
                    );
                    let _ = webview.evaluate_script(&script);
                }
            }
            Event::UserEvent(UserEvent::OpenDialog { req, tx }) => {
                if dialog_open {
                    let _ = tx.send(None);
                    return;
                }
                dialog_open = true;
                let picked = match req {
                    crate::server::DesktopDialogKind::OpenFile { dir } => rfd::FileDialog::new()
                        .set_parent(&window)
                        .set_directory(&dir)
                        .add_filter("Markdown 笔记", &["md", "markdown", "mdown", "txt"])
                        .add_filter("所有文件", &["*"])
                        .pick_file(),
                    crate::server::DesktopDialogKind::OpenFolder { dir } => rfd::FileDialog::new()
                        .set_parent(&window)
                        .set_directory(&dir)
                        .pick_folder(),
                    crate::server::DesktopDialogKind::SaveFile {
                        dir,
                        default_name,
                        kind,
                    } => {
                        let mut dlg = rfd::FileDialog::new()
                            .set_parent(&window)
                            .set_directory(&dir)
                            .set_file_name(&default_name);
                        dlg = match kind.as_str() {
                            "html" => dlg.add_filter("HTML 网页文档", &["html", "htm"]),
                            "pdf" => dlg.add_filter("PDF 文档", &["pdf"]),
                            "png" => dlg.add_filter("PNG 长图", &["png"]),
                            "docx" => dlg.add_filter("Word 文档", &["docx"]),
                            _ => dlg.add_filter("Markdown 笔记", &["md", "markdown", "txt"]),
                        };
                        dlg.save_file()
                    }
                };
                dialog_open = false;
                let _ = tx.send(picked);
            }
            Event::UserEvent(UserEvent::CloseApproved) => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::CloseCancelled) => {
                close_pending = false;
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if close_pending {
                    *control_flow = ControlFlow::Exit;
                    return;
                }
                close_pending = true;
                let script = "if (window.__dianmoBeforeClose) { window.__dianmoBeforeClose(); } else if (window.ipc) { window.ipc.postMessage(JSON.stringify({type:'close-approved'})); }";
                if webview.evaluate_script(script).is_err() {
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
        }
    });
}

#[cfg(target_os = "macos")]
fn init_macos_menu() -> Option<muda::Menu> {
    use muda::{Menu, PredefinedMenuItem, Submenu};

    // macOS WKWebView routes Cmd+C / Cmd+V / Cmd+X / Cmd+A through AppKit's
    // main menu responder chain. Undo/Redo are intentionally omitted here so
    // Cmd+Z / Cmd+Shift+Z reach the editor's Rust-backed undo stack directly.
    let menu = Menu::new();
    let app_menu = Submenu::new("点墨", true);
    let _ = app_menu.append_items(&[
        &PredefinedMenuItem::about(Some("关于点墨"), None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::hide(Some("隐藏点墨")),
        &PredefinedMenuItem::hide_others(Some("隐藏其他")),
        &PredefinedMenuItem::show_all(Some("全部显示")),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::quit(Some("退出点墨")),
    ]);

    let edit_menu = Submenu::new("编辑", true);
    let _ = edit_menu.append_items(&[
        &PredefinedMenuItem::cut(Some("剪切")),
        &PredefinedMenuItem::copy(Some("拷贝")),
        &PredefinedMenuItem::paste(Some("粘贴")),
        &PredefinedMenuItem::select_all(Some("全选")),
    ]);

    let window_menu = Submenu::new("窗口", true);
    let _ = window_menu.append_items(&[
        &PredefinedMenuItem::minimize(Some("最小化")),
        &PredefinedMenuItem::close_window(Some("关闭窗口")),
    ]);

    let _ = menu.append_items(&[&app_menu, &edit_menu, &window_menu]);
    menu.init_for_nsapp();
    Some(menu)
}

#[cfg(windows)]
fn apply_windows_chrome(
    hwnd: isize,
    dark: bool,
    caption: Option<(u8, u8, u8)>,
    text: Option<(u8, u8, u8)>,
    border: Option<(u8, u8, u8)>,
) {
    use std::ffi::c_void;

    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_CAPTION_COLOR: u32 = 35;
    const DWMWA_TEXT_COLOR: u32 = 36;
    const DWMWCP_ROUND: u32 = 2;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            attr: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetWindowPos(
            hwnd: isize,
            hwnd_insert_after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }

    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;

    let colorref = |(r, g, b): (u8, u8, u8)| -> u32 {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    };

    unsafe {
        let dark_val: u32 = u32::from(dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if let Some(rgb) = caption {
            let c = colorref(rgb);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                &c as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
        if let Some(rgb) = text {
            let c = colorref(rgb);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TEXT_COLOR,
                &c as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
        if let Some(rgb) = border {
            let c = colorref(rgb);
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &c as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
        let _ = SetWindowPos(
            hwnd,
            0,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let s = raw.trim().strip_prefix('#')?;
    if s.len() == 6 {
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        Some((r, g, b))
    } else if s.len() == 3 {
        let r = u8::from_str_radix(&s[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&s[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&s[2..3], 16).ok()? * 17;
        Some((r, g, b))
    } else {
        None
    }
}

fn encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// Sample the official Android/brand icon (`assets/brand/icon.svg`, 512x512 viewBox)
/// with 4x4 supersampled anti-aliasing so titlebar and taskbar icons match Android.
fn brand_sample_rgba(px: f32, py: f32) -> [u8; 4] {
    // Rounded container: 512x512, rx=116, #F5F4F0
    let qx = (px - 256.0).abs() - 140.0;
    let qy = (py - 256.0).abs() - 140.0;
    let box_sdf = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - 116.0;
    if box_sdf > 0.0 {
        return [0, 0, 0, 0];
    }

    // Blue ink dot: circle cx=256, cy=246, r=24, #2F6FEB
    if (px - 256.0).hypot(py - 246.0) <= 24.0 {
        return [0x2F, 0x6F, 0xEB, 0xFF];
    }

    // Center slit cut: rect x=249..263, y=104..246, #F5F4F0
    if (249.0..=263.0).contains(&px) && (104.0..=246.0).contains(&py) {
        return [0xF5, 0xF4, 0xF0, 0xFF];
    }

    // Nib polygon: (256,106)->(354,254)->(318,368)->(194,368)->(158,254), #181B22
    let in_nib = if (106.0..=254.0).contains(&py) {
        let hw = (py - 106.0) / 148.0 * 98.0;
        (px - 256.0).abs() <= hw
    } else if (254.0..=368.0).contains(&py) {
        let hw = 98.0 - (py - 254.0) / 114.0 * 36.0;
        (px - 256.0).abs() <= hw
    } else {
        false
    };
    if in_nib {
        return [0x18, 0x1B, 0x22, 0xFF];
    }

    // Base pill: rect x=194..318, y=386..408, rx=11, #181B22
    let pill_qx = (px - 256.0).abs() - 51.0;
    let pill_qy = (py - 397.0).abs();
    if pill_qx.max(0.0).hypot(pill_qy) <= 11.0 {
        return [0x18, 0x1B, 0x22, 0xFF];
    }

    [0xF5, 0xF4, 0xF0, 0xFF]
}

fn build_brand_rgba(size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let scale = 512.0 / size as f32;
    for y in 0..size {
        for x in 0..size {
            let mut r_sum = 0.0f32;
            let mut g_sum = 0.0f32;
            let mut b_sum = 0.0f32;
            let mut a_sum = 0.0f32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let px = (x as f32 + (sx as f32 + 0.5) * 0.25) * scale;
                    let py = (y as f32 + (sy as f32 + 0.5) * 0.25) * scale;
                    let [r, g, b, a] = brand_sample_rgba(px, py);
                    let af = a as f32 / 255.0;
                    r_sum += r as f32 * af;
                    g_sum += g as f32 * af;
                    b_sum += b as f32 * af;
                    a_sum += af;
                }
            }
            let idx = ((y * size + x) * 4) as usize;
            let cov = a_sum / 16.0;
            if a_sum > 0.0 {
                rgba[idx] = (r_sum / a_sum).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 1] = (g_sum / a_sum).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 2] = (b_sum / a_sum).round().clamp(0.0, 255.0) as u8;
                rgba[idx + 3] = (cov * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    rgba
}

fn build_brand_icon(size: u32) -> Option<Icon> {
    Icon::from_rgba(build_brand_rgba(size), size, size).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_rgb_values() {
        assert_eq!(parse_hex_rgb("#f4f0d9"), Some((0xf4, 0xf0, 0xd9)));
        assert_eq!(parse_hex_rgb(" #2D353B "), Some((0x2d, 0x35, 0x3b)));
        assert_eq!(parse_hex_rgb("#abc"), Some((0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_hex_rgb("invalid"), None);
    }

    #[test]
    fn brand_icon_matches_svg_palette() {
        let px = build_brand_rgba(64);
        assert_eq!(px.len(), 64 * 64 * 4);
        // Corner outside rounded rect is transparent
        assert_eq!(px[3], 0);
        // Center ink dot at (32, 31) is brand blue #2F6FEB
        let center_idx = ((31 * 64 + 32) * 4) as usize;
        assert_eq!(&px[center_idx..center_idx + 4], &[0x2F, 0x6F, 0xEB, 0xFF]);
        // Paper background near (10, 32) is warm off-white #F5F4F0
        let bg_idx = ((32 * 64 + 10) * 4) as usize;
        assert_eq!(&px[bg_idx..bg_idx + 4], &[0xF5, 0xF4, 0xF0, 0xFF]);
    }
}
