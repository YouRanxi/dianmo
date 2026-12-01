//! Keyboard shortcut bindings: defaults, validation, persistence.
//!
//! Command ids are shared with the front end (which owns labels and behaviour).
//! Only the id -> accelerator mapping lives here, so a user file can never
//! introduce a command the editor does not implement.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

use serde::Serialize;

/// ASCII backtick, escaped so tooling round-trips cleanly.
const TICK: char = '\u{60}';

/// (command id, default accelerator). Keep in sync with frontend/app.js.
pub const DEFAULTS: &[(&str, &str)] = &[
    ("save", "Ctrl+S"),
    ("saveAs", "Ctrl+Shift+S"),
    ("open", "Ctrl+O"),
    ("exportHtml", "Ctrl+E"),
    ("undo", "Ctrl+Z"),
    ("redo", "Ctrl+Y"),
    ("find", "Ctrl+F"),
    ("replace", "Ctrl+H"),
    ("findNext", "F3"),
    ("findPrev", "Shift+F3"),
    ("toggleSource", "Ctrl+/"),
    ("toggleSidebar", "Ctrl+Shift+L"),
    ("quickOpen", "Ctrl+P"),
    ("focusMode", "F8"),
    ("typewriterMode", "F9"),
    ("bold", "Ctrl+B"),
    ("italic", "Ctrl+I"),
    ("strike", "Ctrl+Shift+X"),
    ("highlight", "Ctrl+Shift+H"),
    ("inlineCode", "Ctrl+Shift+\u{60}"),
    ("math", "Ctrl+Shift+M"),
    ("link", "Ctrl+K"),
    ("h1", "Ctrl+1"),
    ("h2", "Ctrl+2"),
    ("h3", "Ctrl+3"),
    ("h4", "Ctrl+4"),
    ("h5", "Ctrl+5"),
    ("h6", "Ctrl+6"),
    ("paragraph", "Ctrl+0"),
    ("quote", "Ctrl+Shift+Q"),
    ("fence", "Ctrl+Shift+K"),
    ("bullet", "Ctrl+Shift+U"),
    ("ordered", "Ctrl+Shift+O"),
    ("task", "Ctrl+Shift+T"),
    ("moveUp", "Alt+ArrowUp"),
    ("moveDown", "Alt+ArrowDown"),
    ("duplicateLine", "Ctrl+Shift+D"),
    ("deleteLine", "Ctrl+Shift+Backspace"),
];

pub fn command_ids() -> Vec<&'static str> {
    DEFAULTS.iter().map(|(c, _)| *c).collect()
}

pub fn defaults() -> BTreeMap<String, String> {
    DEFAULTS.iter().map(|(c, k)| (c.to_string(), k.to_string())).collect()
}

fn is_modifier(p: &str) -> bool {
    matches!(p, "Ctrl" | "Alt" | "Shift" | "Meta")
}

fn is_punct(c: char) -> bool {
    "-=[]\\;',./ ".contains(c) || c == TICK
}

fn is_key_name(p: &str) -> bool {
    if p.len() == 1 {
        return p.chars().next().map(|c| c.is_ascii_alphanumeric() || is_punct(c)).unwrap_or(false);
    }
    matches!(
        p,
        "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight" | "Enter" | "Tab" | "Escape"
            | "Backspace" | "Delete" | "Space" | "Home" | "End" | "PageUp" | "PageDown"
    ) || (p.starts_with('F') && p[1..].parse::<u8>().map(|n| (1..=12).contains(&n)).unwrap_or(false))
}

/// Validate a binding set; returns human readable errors.
pub fn validate(bindings: &BTreeMap<String, String>) -> Vec<String> {
    let mut errors = Vec::new();
    let known = command_ids();
    let mut seen: BTreeMap<&str, &str> = BTreeMap::new();

    for (cmd, accel) in bindings {
        if !known.contains(&cmd.as_str()) {
            errors.push(format!("未知命令: {}", cmd));
            continue;
        }
        if accel.trim().is_empty() {
            continue; // unbound on purpose
        }
        let parts: Vec<&str> = accel.split('+').collect();
        if parts.is_empty() || parts.len() > 4 {
            errors.push(format!("{}: 快捷键格式错误 ({})", cmd, accel));
            continue;
        }
        let split = parts.split_last().expect("non-empty");
        let key = split.0;
        let mods = split.1;
        if !is_key_name(key) {
            errors.push(format!("{}: 不认识的键 \"{}\"", cmd, key));
            continue;
        }
        if !mods.iter().all(|m| is_modifier(m)) {
            errors.push(format!("{}: 修饰键只能是 Ctrl/Alt/Shift ({})", cmd, accel));
            continue;
        }
        if let Some(prev) = seen.get(accel.as_str()) {
            errors.push(format!("{} 与 {} 都绑定了 {}", prev, cmd, accel));
        } else {
            seen.insert(accel.as_str(), cmd.as_str());
        }
    }
    errors
}

/// Merge a stored file over the defaults, dropping unknown command ids.
pub fn merge(stored: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut out = defaults();
    for (cmd, accel) in stored {
        if out.contains_key(&cmd) {
            out.insert(cmd, accel);
        }
    }
    out
}

#[derive(Serialize)]
pub struct Payload {
    pub defaults: BTreeMap<String, String>,
    pub bindings: BTreeMap<String, String>,
}

/// The app's settings directory (`%APPDATA%\mdrs`, `~/.config/mdrs`, …).
///
/// Every non-document file the editor owns (keymap, prefs) lives here, so a
/// backup of one directory captures the whole configuration.
pub fn dir() -> PathBuf {
    let dir = if cfg!(windows) {
        std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("."))
    } else if cfg!(target_os = "macos") {
        std::env::var("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support"))
            .unwrap_or_else(|_| PathBuf::from("."))
    } else {
        std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|_| std::env::var("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|_| PathBuf::from("."))
    };
    dir.join("mdrs")
}

pub fn path() -> PathBuf {
    dir().join("keymap.json")
}

pub fn load() -> BTreeMap<String, String> {
    match std::fs::read_to_string(path()) {
        Ok(text) => match serde_json::from_str::<BTreeMap<String, String>>(&text) {
            Ok(map) => merge(map),
            Err(_) => defaults(),
        },
        Err(_) => defaults(),
    }
}

pub fn save(bindings: &BTreeMap<String, String>) -> io::Result<()> {
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(bindings).unwrap_or_else(|_| "{}".to_string());
    std::fs::write(&p, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        let errs = validate(&defaults());
        assert!(errs.is_empty(), "{:?}", errs);
    }

    #[test]
    fn duplicate_accelerators_are_rejected() {
        let mut m = defaults();
        m.insert("bold".into(), "Ctrl+I".into());
        let errs = validate(&m);
        assert!(errs.iter().any(|e| e.contains("都绑定了")), "{:?}", errs);
    }

    #[test]
    fn unknown_keys_are_rejected() {
        let mut m = defaults();
        m.insert("bold".into(), "Ctrl+Nope".into());
        assert!(!validate(&m).is_empty());
    }

    #[test]
    fn unknown_commands_are_dropped_on_merge() {
        let mut stored = BTreeMap::new();
        stored.insert("nonsense".to_string(), "Ctrl+Q".to_string());
        stored.insert("bold".to_string(), "Ctrl+Alt+B".to_string());
        let merged = merge(stored);
        assert!(!merged.contains_key("nonsense"));
        assert_eq!(merged.get("bold").unwrap(), "Ctrl+Alt+B");
        assert_eq!(merged.len(), defaults().len());
    }

    #[test]
    fn empty_binding_is_allowed() {
        let mut m = defaults();
        m.insert("bold".into(), "".into());
        assert!(validate(&m).is_empty());
    }

    #[test]
    fn path_ends_with_keymap_json() {
        assert!(path().ends_with("keymap.json"));
    }
}
