//! Shared Synapse Performance tab (`original/Screenshot 2026-11-24 at 18.32.59.png`):
//! - Left card: `SENSITIVITY` (5 stages, slider 100..max, Apply DPI button)
//! - Right top card: `WIRED POLLING RATE` (125 / 500 / 1000 Hz buttons)
//! - Right bottom card: `MOUSE PROPERTIES` (Windows mouse settings + live readout)

use egui::{Align2, Color32, CursorIcon, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use rsyn_core::registry::PID_VIPER_MINI;
use rsyn_core::{Device, DeviceId, DeviceKind};

use crate::app::RustSynapseApp;
use crate::bg_worker;
use crate::theme::*;
use crate::ui::widgets::{self, Btn, Chip};

pub fn show(app: &mut RustSynapseApp, ui: &mut Ui, id: &DeviceId, device: &Device) {
    let Some(probe) = app.probe_of(id).cloned() else {
        widgets::notice(ui, TEXT_DIM, "Reading device capabilities...");
        return;
    };
    if !probe.opened {
        widgets::notice(
            ui,
            TEXT_DIM,
            "Performance controls require a vendor control channel — this device is using host-level remapping only.",
        );
        return;
    }
    let Some(caps) = probe.caps else { return };
    let mut st = app.perf_ui(id);

    let max_dpi: u16 = if device.pid == PID_VIPER_MINI { 8500 } else { 16000 };

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let mut pair: (&mut RustSynapseApp, &mut crate::app::PerformanceUi) = (&mut *app, &mut st);
        widgets::two_columns(
            ui,
            &mut pair,
            0.52,
            18.0,
            |(app, st), ui| {
                if caps.dpi {
                    widgets::card(ui, |ui| {
                        widgets::card_header(
                            ui,
                            "Sensitivity",
                            "The number of dots-per-inch (DPI) of mouse movement.",
                            |ui| {
                                if let Some(live_dpi) = probe.dpi {
                                    widgets::chip_mono(ui, Chip::Muted, &format!("Live: {live_dpi} DPI"));
                                }
                            },
                        );

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Sensitivity Stages").size(13.0).color(TEXT));
                            ui.add_space(6.0);
                            widgets::toggle(ui, &mut st.stages_enabled);
                        });
                        ui.add_space(10.0);

                        // Stage selector circles (1..=5) matching 18.32.59.png
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let count = if st.stages_enabled { 5 } else { 1 };
                            for i in 0..count {
                                let active = st.active_stage == i;
                                let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
                                let p = ui.painter();
                                let fill = if active {
                                    ACCENT
                                } else if resp.hovered() {
                                    BG_RAISED_HI
                                } else {
                                    BG_RAISED
                                };
                                p.circle_filled(rect.center(), 14.0, fill);
                                if active {
                                    p.circle_filled(pos2(rect.center().x, rect.top() + 6.0), 2.2, DANGER);
                                }
                                p.text(
                                    pos2(rect.center().x, rect.center().y + if active { 2.0 } else { 0.0 }),
                                    Align2::CENTER_CENTER,
                                    format!("{}", i + 1),
                                    font_semibold(12.5),
                                    if active { BG_BASE } else { TEXT },
                                );
                                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                    st.active_stage = i;
                                }
                            }
                        });

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("DPI").size(12.0).color(TEXT_DIM));
                            ui.add_space(14.0);
                            ui.label(RichText::new("100").size(11.5).color(TEXT_MUTED));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(format!("{max_dpi}")).size(11.5).color(TEXT_MUTED));
                            });
                        });

                        let idx = st.active_stage.min(4);
                        let mut dpi_val = st.stages[idx].clamp(100, max_dpi);
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [62.0, 26.0],
                                egui::DragValue::new(&mut dpi_val).range(100..=max_dpi).speed(50.0),
                            );
                            ui.add_space(6.0);
                            widgets::slider(ui, egui::Slider::new(&mut dpi_val, 100..=max_dpi).show_value(false));
                        });
                        st.stages[idx] = dpi_val;

                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            if st.applying {
                                widgets::spinner(ui);
                                ui.label(widgets::dim("Applying to device..."));
                            } else if widgets::btn(ui, Btn::Primary, "Apply DPI to device").clicked() {
                                st.applying = true;
                                st.last_result = None;
                                bg_worker::spawn_apply_performance(app.bg_tx(), device.clone(), Some(dpi_val), None);
                                app.log_line(format!("{}: applying DPI {dpi_val}", device.name));
                            }
                            if let Some((ok, detail)) = &st.last_result {
                                widgets::chip(ui, if *ok { Chip::Ok } else { Chip::Error }, if *ok { "Applied" } else { "Failed" })
                                    .on_hover_text(detail.clone());
                            }
                        });
                    });
                } else {
                    widgets::card(ui, |ui| {
                        widgets::card_header(ui, "Device Performance", "Sensor settings", |_| {});
                        ui.label(widgets::dim("This device does not expose adjustable DPI over the vendor protocol."));
                    });
                }
            },
            |(app, st), ui| {
                if caps.polling {
                    widgets::card(ui, |ui| {
                        widgets::card_header(
                            ui,
                            "Wired Polling Rate",
                            "The frequency (Hz) of data updates in a second.",
                            |ui| {
                                if let Some(hz) = probe.polling_hz {
                                    widgets::chip_mono(ui, Chip::Muted, &format!("Live: {hz} Hz"));
                                }
                            },
                        );

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            for hz in [125u16, 500, 1000] {
                                let selected = st.polling_hz == hz;
                                if polling_box(ui, selected, hz, !st.applying).clicked() {
                                    st.polling_hz = hz;
                                    st.applying = true;
                                    st.last_result = None;
                                    bg_worker::spawn_apply_performance(app.bg_tx(), device.clone(), None, Some(hz));
                                    app.log_line(format!("{}: setting polling rate to {hz} Hz", device.name));
                                }
                            }
                        });
                    });
                    ui.add_space(16.0);
                }

                if device.kind == DeviceKind::Mouse {
                    widgets::card(ui, |ui| {
                        widgets::card_header(ui, "Mouse Properties", "Operating system pointer settings", |_| {});
                        ui.horizontal(|ui| {
                            windows_flag_icon(ui);
                            ui.add_space(8.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Open Windows Mouse Properties")
                                            .size(13.0)
                                            .underline()
                                            .color(TEXT_STRONG),
                                    )
                                    .frame(false),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                #[cfg(windows)]
                                {
                                    let _ = std::process::Command::new("control.exe")
                                        .arg("main.cpl")
                                        .spawn();
                                }
                            }
                        });
                    });
                }
            },
        );
        app.set_perf_ui(id.clone(), st);
    });
}

fn polling_box(ui: &mut Ui, selected: bool, hz: u16, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(84.0, 32.0), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let hovered = enabled && resp.hovered();
    let fill = if selected {
        BG_RAISED
    } else if hovered {
        BG_CARD_HOVER
    } else {
        BG_APP
    };
    let stroke = if selected {
        ACCENT
    } else if hovered {
        STROKE_STRONG
    } else {
        STROKE_CONTROL
    };
    p.rect(rect, R_CONTROL, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        hz.to_string(),
        font_semibold(13.0),
        if selected { TEXT_STRONG } else { TEXT },
    );
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

fn windows_flag_icon(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
    let p = ui.painter();
    let gap = 2.0;
    let cw = (rect.width() - gap) / 2.0;
    let ch = (rect.height() - gap) / 2.0;
    let col = Color32::from_rgb(0xB8, 0xB8, 0xB8);
    for (dx, dy) in [(0.0, 0.0), (cw + gap, 0.0), (0.0, ch + gap), (cw + gap, ch + gap)] {
        p.rect_filled(egui::Rect::from_min_size(rect.min + vec2(dx, dy), vec2(cw, ch)), 1.0, col);
    }
}
