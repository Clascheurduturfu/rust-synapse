//! rust-synapse — eframe/egui GUI of the Rust Synapse workspace.
//!
//! Threading model (docs/ARCHITECTURE.md): this binary owns every thread —
//! background device workers (rsyn-app::bg_worker), the engine behind the
//! EngineBridge seam, and the egui UI thread, which only drains channels.

#![warn(clippy::all)]

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("rust-synapse {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(format!("Rust Synapse v{}", env!("CARGO_PKG_VERSION")))
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([1040.0, 660.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icon.png")) {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        format!("Rust Synapse v{}", env!("CARGO_PKG_VERSION")).as_str(),
        options,
        Box::new(|cc| Ok(Box::new(crate::app::RustSynapseApp::new(cc)))),
    )
}

mod app;
mod assets;
mod bg_worker;
mod engine_bridge;
mod macros_store;
mod mappings;
mod mock_engine;
mod ondevice;
mod real_engine;
mod theme;
mod ui;
mod updater;

#[cfg(test)]
mod tests {
    use crate::engine_bridge::{MacroAction, MacroFrame};
    use crate::mock_engine::demo_macro_frames;
    use rsyn_core::keys;

    #[test]
    fn demo_macro_is_deterministic() {
        let f = demo_macro_frames();
        assert_eq!(f.len(), 4);
        assert_eq!(f[0], MacroFrame { action: MacroAction::KeyDown(keys::KEY_Q), delay_ms: 0 });
        assert_eq!(f[3].action, MacroAction::KeyUp(keys::KEY_F13));
        assert_eq!(f.iter().map(|x| x.delay_ms).sum::<u32>(), 225);
    }
}
