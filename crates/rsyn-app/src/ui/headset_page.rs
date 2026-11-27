//! Headset device page (Razer Nari Ultimate): uses real `nari-ultimate.png`
//! render on the dotted Synapse stage, battery / standby status, HyperSense
//! haptics controls, and static color picker.

use egui::{Color32, RichText, Sense, Stroke, Ui, pos2, vec2};

use rsyn_core::DeviceId;

use crate::app::RustSynapseApp;
use crate::assets::main_asset_for_pid;
use crate::bg_worker::ProbeKind;
use crate::ondevice::DeviceTab;
use crate::theme::*;
use crate::ui::{device_header, render};
use crate::ui::widgets::{self, Btn, Chip, notice};

pub fn show(app: &mut RustSynapseApp, ui: &mut Ui, id: &DeviceId) {
    let device = match app.device_by_id(id) {
        Some(d) => d.clone(),
        None => return,
    };
    device_header::show(app, ui, &device);

    let mut tab = app.ondevice_ui(id).device_tab;
    if !matches!(tab, DeviceTab::Customize | DeviceTab::Lighting) {
        tab = DeviceTab::Customize;
    }
    let tabs = [
        (DeviceTab::Customize, "Sound & Haptics", true, ""),
        (DeviceTab::Lighting, "Lighting", true, ""),
    ];
    device_header::show_subbar(app, ui, &device, &mut tab, &tabs);
    app.ondevice_ui_mut(id).device_tab = tab;

    let mut st = app.headset_ui(id);
    let probe = app.probe_of(id).cloned();
    let lit = st.color;
    let tex = main_asset_for_pid(device.pid).and_then(|a| app.assets.get(ui.ctx(), a));

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        widgets::two_columns(
            ui,
            app,
            0.44,
            20.0,
            |_app, ui| {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 350.0), Sense::hover());
                let p = ui.painter_at(r);
                widgets::paint_dotted_stage(&p, r);
                let light = Color32::from_rgb(lit[0], lit[1], lit[2]);
                let is_standby = probe.as_ref().map(|pd| pd.opened && pd.battery_pct.is_none()).unwrap_or(false);
                if !is_standby {
                    render::glow(&p, r.center(), r.width() * 0.38, r.height() * 0.38, light, 0.12);
                }
                if let Some(t) = &tex {
                    let stage = r.shrink(28.0);
                    let tsize = t.size_vec2();
                    let scale = (stage.width() / tsize.x).min(stage.height() / tsize.y);
                    let img_rect = Rect::from_center_size(stage.center(), tsize * scale);
                    let tint = if is_standby {
                        Color32::from_rgba_unmultiplied(165, 165, 165, 190)
                    } else {
                        Color32::WHITE
                    };
                    p.image(t.id(), img_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
                } else {
                    render::draw_device_render(&p, r.shrink(40.0), rsyn_core::DeviceKind::Headset, light);
                }
            },
            |app, ui| {
                if tab == DeviceTab::Lighting {
                    widgets::card(ui, |ui| {
                        widgets::card_header(ui, "Ear Cup Lighting", "Static color (UI state)", |_| {});
                        ui.horizontal(|ui| {
                            let mut c = st.color;
                            if ui.color_edit_button_srgb(&mut c).changed() {
                                app.log_line(format!(
                                    "{}: headset static color set to #{:02X}{:02X}{:02X}",
                                    device.name, c[0], c[1], c[2]
                                ));
                                st.color = c;
                            }
                            ui.label(widgets::mono(format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])));
                        });
                        ui.add_space(4.0);
                        ui.label(widgets::muted(
                            "Nari lighting uses host-side RGB streaming; static preview color is saved in UI state.",
                        ));
                    });
                    return;
                }

                // Power & Battery Status
                widgets::card(ui, |ui| {
                    widgets::card_header(ui, "Power & Battery", "Wireless transceiver status", |_| {});
                    match &probe {
                        None => {
                            ui.horizontal(|ui| {
                                widgets::spinner(ui);
                                ui.label(widgets::dim("Checking headset status..."));
                            });
                        }
                        Some(p) if !p.opened => {
                            notice(ui, TEXT_DIM, "No writable control interface — headset telemetry unavailable.");
                        }
                        Some(p) => {
                            ui.horizontal(|ui| {
                                match p.battery_pct {
                                    Some(b) => battery_bar(ui, b),
                                    None => {
                                        widgets::chip(ui, Chip::Warn, "Standby — power on the headset").on_hover_text(
                                            p.battery_error.clone().unwrap_or_else(|| "Headset did not respond (powered off or asleep)".into()),
                                        );
                                    }
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if widgets::btn_small(ui, Btn::Secondary, "Refresh battery").clicked() {
                                        app.request_probe(&device, ProbeKind::Battery);
                                        app.log_line(format!("{}: battery refresh requested", device.name));
                                    }
                                });
                            });
                            if let Some(fw) = &p.firmware {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label(widgets::dim("Firmware"));
                                    ui.label(widgets::mono(fw.clone()));
                                });
                            }
                        }
                    }
                });
                ui.add_space(14.0);

                // HyperSense Haptics
                widgets::card(ui, |ui| {
                    widgets::card_header(ui, "HyperSense Haptics", "Bass-driven tactile feedback", |_| {});
                    ui.horizontal(|ui| {
                        let mut on = st.haptics_on;
                        if widgets::toggle(ui, &mut on).changed() {
                            st.haptics_on = on;
                            app.log_line(format!(
                                "{}: haptics {} (UI state)",
                                device.name,
                                if on { "enabled" } else { "disabled" }
                            ));
                        }
                        ui.label(RichText::new("Enable HyperSense haptics").size(13.0).color(TEXT));
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(widgets::dim("Intensity"));
                        ui.add_enabled_ui(st.haptics_on, |ui| {
                            widgets::slider(ui, egui::Slider::new(&mut st.haptics_intensity, 0.0..=100.0).suffix("%"));
                        });
                    });
                });
            },
        );
    });

    app.set_headset_ui(id.clone(), st);
}

use egui::Rect;

fn battery_bar(ui: &mut Ui, pct: u8) {
    let (rect, _) = ui.allocate_exact_size(vec2(140.0, 14.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 7.0, BG_INPUT);
    p.rect_stroke(rect, 7.0, Stroke::new(1.0, STROKE_STRONG), egui::StrokeKind::Inside);
    let color = if pct > 50 { ACCENT } else if pct > 20 { WARN } else { DANGER };
    let inner_w = (rect.width() - 4.0) * (f32::from(pct) / 100.0);
    if inner_w > 1.0 {
        p.rect_filled(egui::Rect::from_min_size(rect.min + vec2(2.0, 2.0), vec2(inner_w, rect.height() - 4.0)), 5.0, color);
    }
    ui.label(RichText::new(format!("{pct}%")).font(font_semibold(13.0)).color(TEXT_STRONG));
}
