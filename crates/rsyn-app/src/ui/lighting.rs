//! Lighting section for protocol-capable devices (Chroma effect engine +
//! color + brightness). Device-mutating calls fire ONLY on the explicit Apply click.

use egui::{RichText, Ui};

use rsyn_core::DeviceId;

use crate::app::RustSynapseApp;
use crate::bg_worker;
use crate::theme::*;
use crate::ui::widgets::{self, Btn, Chip};

const EFFECTS: [(rsyn_core::LightingEffect, &str); 6] = [
    (rsyn_core::LightingEffect::Off, "Off"),
    (rsyn_core::LightingEffect::Static, "Static"),
    (rsyn_core::LightingEffect::Spectrum, "Spectrum Cycling"),
    (rsyn_core::LightingEffect::Breath, "Breathing"),
    (rsyn_core::LightingEffect::Reactive, "Reactive"),
    (rsyn_core::LightingEffect::Wave, "Wave"),
];

pub fn show(app: &mut RustSynapseApp, ui: &mut Ui, id: &DeviceId) {
    let Some(probe) = app.probe_of(id).cloned() else {
        widgets::notice(ui, TEXT_DIM, "Reading device lighting capabilities...");
        return;
    };
    if !probe.opened {
        widgets::notice(
            ui,
            TEXT_DIM,
            "Lighting controls require a vendor control channel — unavailable on this device.",
        );
        return;
    }
    let Some(caps) = probe.caps else { return };
    if !caps.basic_led {
        widgets::notice(ui, TEXT_DIM, "This device does not expose Chroma lighting controls.");
        return;
    }

    let mut st = app.lighting_ui(id);

    widgets::card(ui, |ui| {
        widgets::card_header(
            ui,
            "Chroma Lighting",
            if caps.matrix {
                "Razer Chroma quick effects, color and brightness"
            } else {
                "Quick effects, logo / underglow color and brightness"
            },
            |_| {},
        );

        widgets::form_row(ui, "Effect", |ui| {
            let max_effects = if caps.matrix { 6 } else { 3 }; // Mice support Off/Static/Spectrum
            egui::ComboBox::from_id_salt(("lighting_effect", id.0.as_str()))
                .selected_text(effect_name(st.effect))
                .width(190.0)
                .show_ui(ui, |ui| {
                    for (e, name) in EFFECTS.iter().take(max_effects) {
                        ui.selectable_value(&mut st.effect, *e, *name);
                    }
                });
        });

        widgets::form_row(ui, "Color", |ui| {
            let mut c = st.color;
            if ui.color_edit_button_srgb(&mut c).changed() {
                st.color = c;
            }
            ui.label(widgets::mono(format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])));
        });

        widgets::form_row(ui, "Brightness", |ui| {
            widgets::slider(ui, egui::Slider::new(&mut st.brightness, 0.0..=100.0).suffix("%"));
        });

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if st.applying {
                widgets::spinner(ui);
                ui.label(widgets::dim("Applying to device..."));
            } else if widgets::btn(ui, Btn::Primary, "Apply lighting").clicked() {
                st.applying = true;
                st.last_result = None;
                if let Some(dev) = app.device_by_id(id).cloned() {
                    bg_worker::spawn_apply_lighting(
                        app.bg_tx(),
                        dev,
                        st.effect,
                        rsyn_core::Rgb { r: st.color[0], g: st.color[1], b: st.color[2] },
                        Some(st.brightness.round() as u8),
                    );
                    app.log_line(format!(
                        "{}: applying lighting {:?} #{:02X}{:02X}{:02X} @ {}%",
                        app.device_name(id),
                        st.effect,
                        st.color[0],
                        st.color[1],
                        st.color[2],
                        st.brightness.round() as u32
                    ));
                }
            }
            if let Some((ok, detail)) = &st.last_result {
                widgets::chip(ui, if *ok { Chip::Ok } else { Chip::Error }, if *ok { "Applied" } else { "Failed" })
                    .on_hover_text(detail.clone());
            }
        });
        if let Some((false, detail)) = &st.last_result {
            ui.label(RichText::new(detail).size(11.5).color(DANGER));
        }
        ui.add_space(4.0);
        ui.label(widgets::muted("Changes are sent to hardware only when you press Apply lighting."));
    });

    app.set_lighting_ui(id.clone(), st);

    if caps.remap_on_device {
        if let Some(dev) = app.device_by_id(id).cloned() {
            ui.add_space(12.0);
            let mut obm = app.ondevice_ui(id);
            if !obm.regions_queried && !obm.regions_loading {
                obm.regions_loading = true;
                bg_worker::spawn_ondevice_regions(app.bg_tx(), dev.clone());
            }
            crate::ui::ondevice_page::regions_card(app, ui, id, &Some(dev), &mut obm);
            app.set_ondevice_ui(id, obm);
        }
    }
}

fn effect_name(e: rsyn_core::LightingEffect) -> &'static str {
    EFFECTS.iter().find(|(v, _)| *v == e).map(|(_, n)| *n).unwrap_or("Static")
}
