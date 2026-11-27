//! Dashboard (`SYNAPSE` home): faithful copy of `original/Screenshot 2026-11-24 at 18.32.51.png`.
//! Dark `#101010` device cards on a `#202020` canvas with real Razer product PNGs,
//! active profile subtitle in `#44D62C`, standby power glyph in `#FD4949`,
//! and a collapsed aggregated activity log below.

use egui::{Align2, Color32, CursorIcon, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::app::{Page, RustSynapseApp};
use crate::assets::main_asset_for_pid;
use crate::theme::*;
use crate::ui::render;
use crate::ui::sidebar::elide;
use crate::ui::title_bar::remapping_status;
use crate::ui::widgets::{self, Btn};

const CARD_W: f32 = 278.0;
const CARD_H: f32 = 246.0;

pub fn show(app: &mut RustSynapseApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("▾  DEVICES")
                .font(font_heading(14.5))
                .extra_letter_spacing(1.0)
                .color(TEXT),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::btn_enabled(ui, !app.enumerating, Btn::Secondary, "Refresh devices").clicked() {
                app.refresh_devices();
            }
            if app.enumerating {
                widgets::spinner(ui);
            }
        });
    });
    ui.add_space(12.0);

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let devices: Vec<rsyn_core::Device> = app.razer_devices().into_iter().cloned().collect();

        if devices.is_empty() {
            if app.enumerating {
                widgets::loading_state(ui, "Scanning for Razer devices...", "Enumerating HID interfaces and probing vendor channels.");
            } else {
                widgets::empty_state(
                    ui,
                    "No Razer devices detected",
                    "Plug in a Razer keyboard, mouse or headset, then press Refresh devices.",
                );
            }
        } else {
            let mut open_device: Option<rsyn_core::DeviceId> = None;
            egui::ScrollArea::horizontal()
                .id_salt("dash_device_strip")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 18.0;
                        for d in &devices {
                            if device_card(ui, app, d) {
                                open_device = Some(d.id.clone());
                            }
                        }
                    });
                });
            if let Some(id) = open_device {
                app.navigate_to(Page::Device(id));
            }
        }

        ui.add_space(22.0);
        engine_summary_strip(app, ui);
        ui.add_space(14.0);
        activity_log(app, ui);
    });
}

/// One Synapse device card (`18.32.51.png`): `#101010` fill, centered product render,
/// uppercase device name, `#44D62C` active profile name, 1px `#44D62C` border when active,
/// grayed + red power glyph when sleeping.
fn device_card(ui: &mut Ui, app: &mut RustSynapseApp, d: &rsyn_core::Device) -> bool {
    let probe = app.probe_of(&d.id).cloned();
    let probing = app.probing.contains(&d.id);
    let profile_label = app.active_profile_label(d);
    let tex = main_asset_for_pid(d.pid).and_then(|a| app.assets.get(ui.ctx(), a));

    let is_standby = matches!(
        &probe,
        Some(p) if p.opened && d.kind == rsyn_core::DeviceKind::Headset && p.battery_pct.is_none()
    );
    let is_limited = matches!(&probe, Some(p) if !p.opened);
    let is_active = !is_standby && app.last_active_device.as_ref() == Some(&d.id);

    let (rect, resp) = ui.allocate_exact_size(vec2(CARD_W, CARD_H), Sense::click());
    let hovered = resp.hovered();

    {
        let p = ui.painter_at(rect.expand(1.0));
        let bg = if hovered { Color32::from_rgb(0x16, 0x16, 0x16) } else { BG_DEEP };
        p.rect_filled(rect, R_CARD, bg);

        let stage = Rect::from_min_size(rect.min + vec2(18.0, 14.0), vec2(rect.width() - 36.0, 154.0));
        if let Some(tex) = &tex {
            let tsize = tex.size_vec2();
            let scale = (stage.width() / tsize.x).min(stage.height() / tsize.y);
            let draw_sz = tsize * scale;
            let img_rect = Rect::from_center_size(stage.center(), draw_sz);
            let tint = if is_standby {
                Color32::from_rgba_unmultiplied(125, 125, 125, 140)
            } else {
                Color32::WHITE
            };
            p.image(
                tex.id(),
                img_rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                tint,
            );
        } else {
            let light = if is_standby {
                TEXT_MUTED
            } else if probe.as_ref().map(|pd| pd.opened).unwrap_or(false) {
                ACCENT
            } else {
                TEXT_DIM
            };
            render::draw_device_render(&p, stage.shrink(10.0), d.kind, light);
        }

        // Standby red power glyph (matches Razer Nari Ultimate in 18.32.51.png)
        if is_standby {
            let pc = pos2(rect.right() - 20.0, rect.top() + 20.0);
            draw_power_icon(&p, pc, DANGER);
        }

        // Device uppercase name
        let clean_name = crate::app::sanitize_ascii(&d.name).to_uppercase();
        let name = elide(ui, &clean_name, font_semibold(13.0), rect.width() - 28.0);
        let name_col = if is_standby { TEXT_MUTED } else { TEXT_STRONG };
        p.text(
            pos2(rect.center().x, rect.bottom() - 48.0),
            Align2::CENTER_CENTER,
            name,
            font_semibold(13.0),
            name_col,
        );

        // Active profile name in Razer green (with SD-card icon when backed by on-board memory)
        if is_standby {
            p.text(
                pos2(rect.center().x, rect.bottom() - 27.0),
                Align2::CENTER_CENTER,
                "Standby — power on headset",
                font_body(11.5),
                TEXT_MUTED,
            );
        } else {
            let is_obm = app.active_profile_is_ondevice(d);
            let sub_text = elide(ui, &profile_label, font_body(12.0), rect.width() - if is_obm { 52.0 } else { 32.0 });
            if is_obm {
                let galley = ui.painter().layout_no_wrap(sub_text, font_body(12.0), ACCENT);
                let icon_sz = 12.0;
                let gap = 5.0;
                let total_w = icon_sz + gap + galley.size().x;
                let start_x = rect.center().x - total_w / 2.0;
                let cy = rect.bottom() - 27.0;
                let icon_rect = Rect::from_center_size(pos2(start_x + icon_sz / 2.0, cy), vec2(icon_sz, icon_sz));
                crate::ui::icons::sd_card_icon(&p, icon_rect, ACCENT);
                p.galley_with_override_text_color(
                    pos2(start_x + icon_sz + gap, cy - galley.size().y / 2.0),
                    galley,
                    ACCENT,
                );
            } else {
                p.text(
                    pos2(rect.center().x, rect.bottom() - 27.0),
                    Align2::CENTER_CENTER,
                    sub_text,
                    font_body(12.0),
                    ACCENT,
                );
            }
            if probing {
                p.text(
                    pos2(rect.center().x, rect.bottom() - 12.0),
                    Align2::CENTER_CENTER,
                    "Probing...",
                    font_body(10.5),
                    TEXT_MUTED,
                );
            } else if is_limited {
                p.text(
                    pos2(rect.center().x, rect.bottom() - 12.0),
                    Align2::CENTER_CENTER,
                    "Host remap",
                    font_body(10.5),
                    TEXT_MUTED,
                );
            }
        }

        let border = if is_active || hovered { ACCENT } else { STROKE };
        p.rect_stroke(rect, R_CARD, Stroke::new(1.0, border), StrokeKind::Inside);
    }

    let tip = if is_standby {
        "Headset is in standby. Power it on and click to view status."
    } else if is_limited {
        "Open device page (host-level remapping available)"
    } else {
        "Open device customization"
    };
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked()
}

fn draw_power_icon(p: &egui::Painter, center: Pos2, col: Color32) {
    let r = 7.5;
    let pts: Vec<Pos2> = (0..=20)
        .map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + 0.55 + (std::f32::consts::TAU - 1.1) * (i as f32 / 20.0);
            pos2(center.x + r * a.cos(), center.y + r * a.sin())
        })
        .collect();
    p.add(egui::Shape::line(pts, Stroke::new(1.8, col)));
    p.line_segment([pos2(center.x, center.y - r - 1.5), pos2(center.x, center.y)], Stroke::new(1.8, col));
}

fn engine_summary_strip(app: &mut RustSynapseApp, ui: &mut Ui) {
    let (col, text, tip) = remapping_status(app);
    let label_col = if col == ACCENT { TEXT_DIM } else { col };
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            widgets::dot(ui, col);
            ui.label(RichText::new(text).font(font_semibold(12.5)).color(label_col)).on_hover_text(&tip);
            ui.label(RichText::new("·").color(TEXT_MUTED));
            ui.label(RichText::new(tip).size(12.0).color(TEXT_MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if app.engine_unavailable_reason.is_none() {
                    if app.suspended {
                        if widgets::btn_small(ui, Btn::Primary, "Resume").clicked() {
                            app.suspended = false;
                            app.send_engine_control(crate::engine_bridge::Control::Suspend(false), "resume remapping");
                        }
                    } else if widgets::btn_small(ui, Btn::Secondary, "Pause remapping").clicked() {
                        app.suspended = true;
                        app.send_engine_control(crate::engine_bridge::Control::Suspend(true), "suspend remapping");
                    }
                }
            });
        });
    });
}

fn activity_log(app: &RustSynapseApp, ui: &mut Ui) {
    widgets::card(ui, |ui| {
        egui::CollapsingHeader::new(
            RichText::new(format!("ACTIVITY LOG ({})", app.log.len()))
                .font(font_heading(13.5))
                .extra_letter_spacing(0.8)
                .color(TEXT),
        )
        .id_salt("dash_activity")
        .default_open(false)
        .show(ui, |ui| {
            log_lines(app, ui, 180.0);
        });
    });
}

/// Monospace log list (shared with About).
pub fn log_lines(app: &RustSynapseApp, ui: &mut Ui, max_h: f32) {
    egui::Frame::new()
        .fill(BG_INPUT)
        .corner_radius(R_CONTROL)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                for line in &app.log {
                    let col = if line.contains("FAILED") || line.contains("FATAL") || line.contains("PROBLEM") || line.contains("unavailable") {
                        DANGER
                    } else {
                        TEXT_DIM
                    };
                    ui.label(RichText::new(line).monospace().size(11.0).color(col));
                }
            });
        });
}
