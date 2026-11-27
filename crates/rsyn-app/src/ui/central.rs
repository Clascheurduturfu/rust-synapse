//! Central panel dispatcher + clean "Limited support" page for unmapped
//! plug-and-play Razer devices.

use egui::{CentralPanel, RichText, Sense, vec2};

use crate::app::{Page, RustSynapseApp};
use crate::ondevice::DeviceTab;
use crate::theme::*;
use crate::ui::widgets::{self, Chip};
use crate::ui::{about, assignments, dashboard, device_header, headset_page, keyboard_page, lighting, macros_page, mouse_page, performance, profiles_page, render};

pub fn show(app: &mut RustSynapseApp, ui: &mut egui::Ui) {
    CentralPanel::default_margins()
        .frame(egui::Frame::default().fill(BG_APP).inner_margin(egui::Margin { left: 24, right: 24, top: 14, bottom: 10 }))
        .show(ui, |ui| {
            if let Some(e) = &app.config_error {
                widgets::notice(ui, DANGER, &format!("Config store error: {e}"));
            }
            match app.page.clone() {
                Page::Dashboard => dashboard::show(app, ui),
                Page::Device(id) => match app.device_by_id(&id).map(|d| d.kind) {
                    Some(rsyn_core::DeviceKind::Mouse) => mouse_page::show(app, ui, &id),
                    Some(rsyn_core::DeviceKind::Keyboard) => keyboard_page::show(app, ui, &id),
                    Some(rsyn_core::DeviceKind::Headset) => headset_page::show(app, ui, &id),
                    Some(_) => generic_device_page(app, ui, &id),
                    None => {
                        widgets::page_header(ui, "Device disconnected", "This device is no longer connected.", |_| {});
                        widgets::empty_state(ui, "Device unavailable", "Reconnect the device, then press Refresh devices on the Dashboard.");
                    }
                },
                Page::Macros => macros_page::show(app, ui),
                Page::Profiles => profiles_page::show(app, ui),
                Page::About => about::show(app, ui),
            }
        });
}

fn generic_device_page(app: &mut RustSynapseApp, ui: &mut egui::Ui, id: &rsyn_core::DeviceId) {
    let Some(device) = app.device_by_id(id).cloned() else { return };
    device_header::show(app, ui, &device);

    let caps = app.probe_of(id).and_then(|p| p.caps);
    let perf_avail = caps.map(|c| c.dpi || c.polling).unwrap_or(false);
    let light_avail = caps.map(|c| c.basic_led).unwrap_or(false);

    let mut tab = app.ondevice_ui(id).device_tab;
    let tabs = [
        (DeviceTab::Customize, "Customize", true, ""),
        (DeviceTab::Performance, "Performance", perf_avail, "Not supported by this device"),
        (DeviceTab::Lighting, "Lighting", light_avail, "Not supported by this device"),
    ];
    device_header::show_subbar(app, ui, &device, &mut tab, &tabs);
    app.ondevice_ui_mut(id).device_tab = tab;

    match tab {
        DeviceTab::Performance => {
            performance::show(app, ui, id, &device);
            return;
        }
        DeviceTab::Lighting => {
            lighting::show(app, ui, id);
            return;
        }
        _ => {}
    }

    let rules = app.mappings.get(id).cloned().unwrap_or_default();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        widgets::notice(
            ui,
            TEXT_DIM,
            "Limited support — this Razer model isn't in the custom device map yet. Host-level remapping and HID inspection work normally.",
        );
        ui.add_space(8.0);

        widgets::two_columns(
            ui,
            app,
            0.44,
            18.0,
            |app_col, ui| {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 240.0), Sense::hover());
                let p = ui.painter_at(r);
                widgets::paint_dotted_stage(&p, r);
                render::draw_device_render(&p, r.shrink(30.0), device.kind, ACCENT);
                let armed = app_col.identify_device.as_ref() == Some(id);
                if widgets::identify_stage_btn(ui, r, armed).clicked() {
                    app_col.identify_device = if armed { None } else { Some(id.clone()) };
                }
                ui.add_space(12.0);
                widgets::card(ui, |ui| {
                    widgets::card_header(ui, "Device Interfaces", "Detected HID collections", |_| {});
                    for i in &device.interfaces {
                        ui.horizontal(|ui| {
                            widgets::chip_mono(ui, Chip::Muted, &format!("MI_{:02X}", i.mi));
                            ui.label(
                                RichText::new(format!("page 0x{:04X}  usage 0x{:04X}", i.usage_page, i.usage))
                                    .monospace()
                                    .size(11.5)
                                    .color(TEXT_DIM),
                            );
                            widgets::chip(
                                ui,
                                if i.write_access { Chip::Ok } else { Chip::Muted },
                                if i.write_access { "control" } else { "input" },
                            );
                        });
                    }
                });
            },
            |app, ui| {
                assignments::panel(app, ui, id, &rules);
            },
        );
    });
}
