//! State Taskless keeps for itself between runs, in
//! `%LOCALAPPDATA%\Taskless\state.toml`: recent apps and whether the
//! native taskbar was hidden (so a crash can be repaired on next start).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct State {
    pub recent: Vec<RecentApp>,
    /// App keys in the last order chosen in the dock. An unpinned app
    /// occupies its place only while open. Pins themselves live in config.
    pub dock_order: Vec<String>,
    /// Application identity to monitor interface path. Unlike a display
    /// number this distinguishes two identical monitors after a reboot.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub preferred_displays: std::collections::BTreeMap<String, String>,
    /// Set while Taskless has the Windows taskbar hidden.
    pub taskbar_hidden: bool,
    /// The taskbar auto-hide setting before Taskless changed it.
    pub taskbar_autohide_before: bool,
    /// What the display does to each app's colors on an HDR screen,
    /// learned by measuring (see hdr.rs).
    pub hdr_seen: Vec<crate::hdr::Seen>,
    /// The apps last launched from the Start panel, most recent first
    /// (their targets).
    pub start_recent: Vec<String>,
    /// Unix timestamp in seconds of the last automatic update check.
    #[serde(default)]
    pub last_update_check: u64,
    /// Version string dismissed by the user (for example `"0.2.2"`).
    #[serde(default)]
    pub dismissed_update: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RecentApp {
    pub key: String,
    pub name: String,
    pub launch: String,
    pub icon: String,
}

fn path() -> PathBuf {
    crate::config::state_dir().join("state.toml")
}

impl State {
    pub fn load() -> Self {
        let mut state: State = std::fs::read_to_string(path())
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
        // Earlier versions recorded Start and Search as recent apps.
        // Earlier versions also recorded helper programs (Steam's
        // steamwebhelper.exe) as what to launch; those do nothing alone.
        state.recent.retain(|r| {
            !crate::shell::apps::is_shell_app(&r.key)
                && !r.launch.to_lowercase().contains("helper.exe")
        });
        state
    }

    pub fn save(&self) {
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = toml::to_string(self) {
            // Write then rename so a crash never leaves a half-written file.
            let tmp = p.with_extension("toml.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
    }

    /// Moves `app` to the front of the recent list, keeping at most `max`.
    pub fn push_recent(&mut self, app: RecentApp, max: usize) {
        // Its entry from before an update (another version folder) too.
        self.recent
            .retain(|r| r.key != app.key && !crate::shell::apps::same_program(&r.launch, &app.launch));
        self.recent.insert(0, app);
        self.recent.truncate(max.max(1) * 2);
    }

    pub fn forget_recent(&mut self, key: &str) {
        self.recent.retain(|r| r.key != key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(key: &str) -> RecentApp {
        RecentApp {
            key: key.into(),
            ..Default::default()
        }
    }

    #[test]
    fn recent_moves_to_front_without_duplicates() {
        let mut s = State::default();
        s.push_recent(app("a"), 3);
        s.push_recent(app("b"), 3);
        s.push_recent(app("a"), 3);
        let keys: Vec<_> = s.recent.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["a", "b"]);
    }

    #[test]
    fn round_trips_through_toml() {
        let mut s = State {
            taskbar_hidden: true,
            dock_order: vec!["run:path:a.exe".into(), "pin:b.lnk".into()],
            preferred_displays: [(r"path:c:\app.exe".into(), r"\\?\display#lg".into())].into(),
            ..Default::default()
        };
        s.push_recent(
            RecentApp {
                key: "path:c:\\x.exe".into(),
                name: "X".into(),
                launch: "C:\\x.exe".into(),
                icon: "C:\\x.exe".into(),
            },
            3,
        );
        let text = toml::to_string(&s).unwrap();
        assert_eq!(toml::from_str::<State>(&text).unwrap(), s);
    }

    #[test]
    fn loads_legacy_state_without_update_fields() {
        let legacy = r#"
taskbar_hidden = true
taskbar_autohide_before = false
dock_order = ["run:path:a.exe", "pin:b.lnk"]
start_recent = ['C:\Apps\Tool.exe']

[preferred_displays]
'path:c:\app.exe' = '\\?\display#lg'

[[recent]]
key = 'path:c:\x.exe'
name = "X"
launch = 'C:\x.exe'
icon = 'C:\x.exe'
"#;
        let state: State = toml::from_str(legacy).unwrap();
        assert!(state.taskbar_hidden);
        assert!(!state.taskbar_autohide_before);
        assert_eq!(state.dock_order, ["run:path:a.exe", "pin:b.lnk"]);
        assert_eq!(state.start_recent, [r"C:\Apps\Tool.exe"]);
        assert_eq!(
            state.preferred_displays.get(r"path:c:\app.exe").map(String::as_str),
            Some(r"\\?\display#lg")
        );
        assert_eq!(state.recent.len(), 1);
        assert_eq!(state.recent[0].name, "X");
        assert_eq!(state.last_update_check, 0);
        assert_eq!(state.dismissed_update, "");
    }

    #[test]
    fn round_trips_update_metadata_through_toml() {
        let s = State {
            last_update_check: 1_766_259_667,
            dismissed_update: "0.2.2".into(),
            ..Default::default()
        };
        let text = toml::to_string(&s).unwrap();
        let loaded: State = toml::from_str(&text).unwrap();
        assert_eq!(loaded, s);
        assert_eq!(loaded.last_update_check, 1_766_259_667);
        assert_eq!(loaded.dismissed_update, "0.2.2");
    }
}
