//! In-memory macro list (mock until the engine wave persists recorded macros
//! via ConfigStore — ARCHITECTURE.md leaves macro storage to the app, the
//! engine only reports `MacroRecorded { frames }`).

use crate::engine_bridge::{MacroAction, MacroFrame};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct MacroDef {
    pub id: String,
    pub name: String,
    pub frames: Vec<MacroFrame>,
}

impl MacroDef {
    pub fn duration_ms(&self) -> u32 {
        self.frames.iter().map(|f| f.delay_ms).sum()
    }

    pub fn frame_summary(f: &MacroFrame) -> String {
        match f.action {
            MacroAction::KeyDown(c) => format!("Key Down {}", rsyn_core::keys::key_display_name(c)),
            MacroAction::KeyUp(c) => format!("Key Up {}", rsyn_core::keys::key_display_name(c)),
            MacroAction::MouseDown(b) => format!("Mouse Down {}", b.display_name()),
            MacroAction::MouseUp(b) => format!("Mouse Up {}", b.display_name()),
        }
    }
}

// ---------------------------------------------------------------------------
// Persistence — %APPDATA%\RustSynapse\macros.toml
// ---------------------------------------------------------------------------

fn macros_path() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA")
        .map(|base| std::path::PathBuf::from(base).join("RustSynapse").join("macros.toml"))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredMacros {
    macros: Vec<MacroDef>,
}

/// Persist the macro list (best-effort; caller logs errors).
pub fn persist(macros: &[MacroDef]) -> Result<(), String> {
    let Some(path) = macros_path() else {
        return Err("APPDATA not set".into());
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = toml::to_string_pretty(&StoredMacros { macros: macros.to_vec() })
        .map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

/// Load persisted macros (empty on first run or unreadable file).
pub fn load_stored() -> Vec<MacroDef> {
    let Some(path) = macros_path() else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(&path) else { return Vec::new() };
    toml::from_str::<StoredMacros>(&text)
        .map(|s| s.macros)
        .unwrap_or_default()
}

/// Next free macro id ("macro-3"), unique across the list.
pub fn next_macro_id(existing: &[MacroDef]) -> String {
    let mut n = existing.len() + 1;
    loop {
        let id = format!("macro-{n}");
        if existing.iter().any(|m| m.id == id) {
            n += 1;
        } else {
            return id;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        let m = MacroDef {
            id: "x".into(),
            name: "x".into(),
            frames: demo_like(),
        };
        assert_eq!(m.duration_ms(), 45 + 120 + 60);
    }

    fn demo_like() -> Vec<MacroFrame> {
        use rsyn_core::keys;
        vec![
            MacroFrame { action: MacroAction::KeyDown(keys::KEY_Q), delay_ms: 0 },
            MacroFrame { action: MacroAction::KeyUp(keys::KEY_Q), delay_ms: 45 },
            MacroFrame { action: MacroAction::KeyDown(keys::KEY_W), delay_ms: 120 },
            MacroFrame { action: MacroAction::KeyUp(keys::KEY_W), delay_ms: 60 },
        ]
    }

    #[test]
    fn ids_are_unique() {
        let existing = vec![
            MacroDef { id: "macro-1".into(), name: "a".into(), frames: vec![] },
            MacroDef { id: "macro-2".into(), name: "b".into(), frames: vec![] },
        ];
        assert_eq!(next_macro_id(&existing), "macro-3");
        let with_gap = vec![MacroDef { id: "macro-1".into(), name: "a".into(), frames: vec![] }];
        assert_eq!(next_macro_id(&with_gap), "macro-2");
    }

    #[test]
    fn persistence_roundtrip_in_tmp() {
        let dir = std::env::temp_dir().join(format!("rsyn-macro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let appdata = dir.join("appdata");
        std::fs::create_dir_all(&appdata).unwrap();
        std::env::set_var("APPDATA", &appdata);

        let defs = vec![MacroDef {
            id: "macro-1".into(),
            name: "test".into(),
            frames: demo_like(),
        }];
        persist(&defs).unwrap();
        let loaded = load_stored();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "macro-1");
        assert_eq!(loaded[0].frames, demo_like());

        std::env::remove_var("APPDATA");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
