//! Profiles, mappings, actions + TOML config store (`%APPDATA%\RustSynapse`).

use crate::keys::{self, KeyCode};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
    WheelUp,
    WheelDown,
    TiltLeft,
    TiltRight,
}

impl MouseButton {
    pub fn display_name(&self) -> &'static str {
        match self {
            MouseButton::Left => "Left Click",
            MouseButton::Right => "Right Click",
            MouseButton::Middle => "Middle Click",
            MouseButton::X1 => "Side Button 1",
            MouseButton::X2 => "Side Button 2",
            MouseButton::WheelUp => "Scroll Up",
            MouseButton::WheelDown => "Scroll Down",
            MouseButton::TiltLeft => "Tilt Left",
            MouseButton::TiltRight => "Tilt Right",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MediaKey {
    PlayPause,
    Stop,
    Next,
    Prev,
    VolUp,
    VolDown,
    Mute,
}

impl MediaKey {
    pub fn key_code(&self) -> KeyCode {
        match self {
            MediaKey::PlayPause => keys::CONSUMER_PLAY_PAUSE,
            MediaKey::Stop => keys::CONSUMER_STOP,
            MediaKey::Next => keys::CONSUMER_NEXT,
            MediaKey::Prev => keys::CONSUMER_PREV,
            MediaKey::VolUp => keys::CONSUMER_VOL_UP,
            MediaKey::VolDown => keys::CONSUMER_VOL_DOWN,
            MediaKey::Mute => keys::CONSUMER_MUTE,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Trigger {
    Key { code: KeyCode },
    Mouse { button: MouseButton },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    Disabled,
    Key { code: KeyCode },
    Mouse { button: MouseButton },
    Media { key: MediaKey },
    Macro { id: String },
    Launch { program: String, args: Option<String> },
    DpiStage { index: u8 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MappingRule {
    pub trigger: Trigger,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightingEffect {
    Off,
    Static,
    Spectrum,
    Breath,
    Reactive,
    Wave,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LightingCfg {
    pub effect: LightingEffect,
    pub color: crate::protocol::Rgb,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub mappings: Vec<MappingRule>,
    #[serde(default)]
    pub dpi_stages: Vec<u16>,
    #[serde(default = "default_stage")]
    pub active_dpi_stage: u8,
    #[serde(default)]
    pub lighting: Option<LightingCfg>,
}

fn default_stage() -> u8 {
    1
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("toml deserialize: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("toml serialize: {0}")]
    TomlSer(#[from] toml::ser::Error),
}

/// Profile store on disk: `%APPDATA%\RustSynapse\profiles\<PID-hex>\<name>.toml`
/// plus a `<PID-hex>.active` marker file next to `profiles/`.
pub struct ConfigStore {
    root: PathBuf,
}

impl ConfigStore {
    pub fn load_default() -> Result<Self, ConfigError> {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "APPDATA not set")
            })?;
        Ok(Self::with_root(base.join("RustSynapse").join("profiles")))
    }

    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// All saved profiles for a device model, sorted by name.
    pub fn profiles(&self, pid: u16) -> Vec<Profile> {
        let dir = self.root.join(format!("{pid:04X}"));
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().map(|e| e == "toml").unwrap_or(false) {
                    if let Ok(text) = std::fs::read_to_string(&p) {
                        if let Ok(profile) = toml::from_str::<Profile>(&text) {
                            out.push(profile);
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn save_profile(&self, pid: u16, profile: &Profile) -> Result<(), ConfigError> {
        let dir = self.root.join(format!("{pid:04X}"));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.toml", sanitize_name(&profile.name)));
        std::fs::write(&path, toml::to_string_pretty(profile)?)?;
        Ok(())
    }

    pub fn active_profile(&self, pid: u16) -> Option<String> {
        std::fs::read_to_string(self.root.join(format!("{pid:04X}.active")))
            .ok()
            .map(|s| s.trim().to_string())
    }

    pub fn set_active_profile(&self, pid: u16, name: &str) -> Result<(), ConfigError> {
        std::fs::create_dir_all(&self.root)?;
        std::fs::write(self.root.join(format!("{pid:04X}.active")), name)?;
        Ok(())
    }
}

fn sanitize_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Profile {
        Profile {
            name: "FPS".into(),
            mappings: vec![
                MappingRule {
                    trigger: Trigger::Mouse { button: MouseButton::X1 },
                    action: Action::Key { code: keys::KEY_Q },
                },
                MappingRule {
                    trigger: Trigger::Key { code: keys::KEY_F13 },
                    action: Action::Media { key: MediaKey::Next },
                },
            ],
            dpi_stages: vec![800, 1800, 4500],
            active_dpi_stage: 2,
            lighting: Some(LightingCfg {
                effect: LightingEffect::Static,
                color: crate::protocol::Rgb { r: 0x28, g: 0xFF, b: 0x44 },
            }),
        }
    }

    #[test]
    fn profile_toml_roundtrip() {
        let p = sample();
        let text = toml::to_string_pretty(&p).unwrap();
        let back: Profile = toml::from_str(&text).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn store_save_load_active() {
        let tmp = std::env::temp_dir().join(format!("rsyn-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let store = ConfigStore::with_root(&tmp);
        store.save_profile(0x0067, &sample()).unwrap();
        let list = store.profiles(0x0067);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "FPS");
        store.set_active_profile(0x0067, "FPS").unwrap();
        assert_eq!(store.active_profile(0x0067).as_deref(), Some("FPS"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
