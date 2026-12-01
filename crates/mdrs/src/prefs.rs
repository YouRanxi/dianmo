//! Small user preferences that belong to the app, not to a document.
//!
//! Stored as JSON next to `keymap.json` in the app-data directory
//! (`%APPDATA%\mdrs\prefs.json` on Windows), written atomically so a crash
//! mid-save cannot leave a half file that the next launch would refuse.

use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The only values the retention dropdown offers. 0 means "never clean up".
pub const TRASH_KEEP_CHOICES: [u32; 4] = [3, 7, 30, 0];

/// Long enough that a user who never opens the settings does not lose a note
/// they deleted last week, short enough that the trash cannot grow forever.
pub const DEFAULT_TRASH_KEEP_DAYS: u32 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prefs {
    /// Days a trashed item survives; 0 keeps it until the user empties it.
    pub trash_keep_days: u32,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { trash_keep_days: DEFAULT_TRASH_KEEP_DAYS }
    }
}

impl Prefs {
    /// Force the value into the offered set, so a hand-edited or stale file
    /// cannot ask for "clean up after 4000 days" or a value that would delete
    /// everything on the next start.
    pub fn normalized(mut self) -> Self {
        self.trash_keep_days = normalize(self.trash_keep_days);
        self
    }
}

pub fn normalize(days: u32) -> u32 {
    if TRASH_KEEP_CHOICES.contains(&days) { days } else { DEFAULT_TRASH_KEEP_DAYS }
}

pub fn path() -> PathBuf {
    // Same switch the history store uses, so a test can point every store at
    // one temporary directory instead of writing into the real profile.
    if let Ok(custom) = std::env::var("DIANMO_HOME") {
        return PathBuf::from(custom).join("prefs.json");
    }
    crate::keymap::dir().join("prefs.json")
}

pub fn load() -> Prefs {
    match std::fs::read_to_string(path()) {
        Ok(text) => match serde_json::from_str::<Prefs>(&text) {
            Ok(p) => p.normalized(),
            Err(_) => Prefs::default(),
        },
        Err(_) => Prefs::default(),
    }
}

/// Write through a temporary file and rename, so readers never see a partial
/// document (the trash sweep reads this at startup, while another instance may
/// still be saving).
pub fn save(prefs: &Prefs) -> io::Result<()> {
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let prefs = prefs.normalized();
    let text = serde_json::to_string_pretty(&prefs).unwrap_or_else(|_| "{}".to_string());
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    match std::fs::rename(&tmp, &p) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_ends_with_prefs_json() {
        assert!(path().ends_with("prefs.json"));
    }

    #[test]
    fn only_the_offered_values_survive_normalisation() {
        assert_eq!(normalize(3), 3);
        assert_eq!(normalize(7), 7);
        assert_eq!(normalize(30), 30);
        assert_eq!(normalize(0), 0);
        assert_eq!(normalize(1), DEFAULT_TRASH_KEEP_DAYS);
        assert_eq!(normalize(9_999), DEFAULT_TRASH_KEEP_DAYS);
    }

    #[test]
    fn defaults_round_trip_through_the_file() {
        let _guard = crate::history::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = std::env::temp_dir().join(format!("mdrs-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("DIANMO_HOME", &home);

        // nothing on disk yet: the documented default
        assert_eq!(load(), Prefs::default());

        let wanted = Prefs { trash_keep_days: 3 };
        save(&wanted).unwrap();
        assert_eq!(load(), wanted);
        assert!(!home.join("prefs.json.tmp").exists(), "the temp file is renamed away");

        // a stale file with an impossible value falls back instead of deleting
        std::fs::write(home.join("prefs.json"), r#"{"trashKeepDays":1}"#).unwrap();
        assert_eq!(load().trash_keep_days, DEFAULT_TRASH_KEEP_DAYS);

        // garbage is not fatal
        std::fs::write(home.join("prefs.json"), "not json").unwrap();
        assert_eq!(load(), Prefs::default());

        std::env::remove_var("DIANMO_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }
}
