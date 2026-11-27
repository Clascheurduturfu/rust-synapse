//! Helper functions shared across navigation/labels (Synapse now uses the
//! top module & device bar in `title_bar.rs`, matching the reference shots).

use egui::{Color32, Ui};

#[allow(dead_code)]
pub const SIDEBAR_WIDTH: f32 = 0.0;

/// Navigation now lives in `title_bar.rs` to match Synapse's full-width canvas.
pub fn show(_app: &mut crate::app::RustSynapseApp, _ui: &mut egui::Ui) {}

#[allow(dead_code)]
pub fn kind_label(k: rsyn_core::DeviceKind) -> &'static str {
    match k {
        rsyn_core::DeviceKind::Mouse => "Mouse",
        rsyn_core::DeviceKind::Keyboard => "Keyboard",
        rsyn_core::DeviceKind::Headset => "Headset",
        rsyn_core::DeviceKind::Other => "Device",
    }
}

/// Truncate with an ellipsis to fit `max_w`.
pub fn elide(ui: &Ui, text: &str, font: egui::FontId, max_w: f32) -> String {
    let width = |s: &str| ui.painter().layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x;
    if width(text) <= max_w {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let s: String = chars.iter().collect::<String>() + "...";
        if width(&s) <= max_w {
            return s;
        }
    }
    "...".into()
}
