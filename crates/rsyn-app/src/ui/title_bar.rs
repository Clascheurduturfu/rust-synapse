//! Synapse 4 top module/device bar (`#000000`) and bottom status strip.
//! Mirrors `18.32.39.png` / `18.32.51.png`: top row holds SYNAPSE, MACRO,
//! PROFILES, and connected Razer devices as clickable tabs; right side shows
//! build version, human-clear remapping status, Pause/Resume, and About (`?`).

use egui::{Align2, Color32, CursorIcon, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, pos2, vec2};

use rsyn_core::Device;

use crate::app::{Page, RustSynapseApp, sanitize_ascii};
use crate::engine_bridge::{Control, HookHealth};
use crate::ondevice::slot_indicator_color;
use crate::theme::*;
use crate::ui::icons::{NavIcon, device_icon, nav_icon, sd_card_icon};
use crate::ui::sidebar::elide;
use crate::ui::widgets::{self, Btn};

pub fn show(app: &mut RustSynapseApp, ui: &mut egui::Ui) {
    // --- Top Synapse module & device bar (#000000) --------------------------
    egui::Panel::top("synapse_top_bar")
        .resizable(false)
        .exact_size(44.0)
        .frame(egui::Frame::default().fill(BG_BASE).inner_margin(egui::Margin { left: 8, right: 14, top: 0, bottom: 0 }))
        .show(ui, |ui| {
            let mut goto: Option<Page> = None;
            let razer: Vec<Device> = app.razer_devices().into_iter().cloned().collect();

            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;

                // Module tabs: SYNAPSE, MACRO, PROFILES
                if top_module_tab(ui, app.page == Page::Dashboard, "SYNAPSE", NavIcon::Dashboard, true).clicked() {
                    goto = Some(Page::Dashboard);
                }
                if top_module_tab(ui, app.page == Page::Macros, "MACRO", NavIcon::Macros, false).clicked() {
                    goto = Some(Page::Macros);
                }
                if top_module_tab(ui, app.page == Page::Profiles, "PROFILES", NavIcon::Profiles, false).clicked() {
                    goto = Some(Page::Profiles);
                }

                // Connected Razer device tabs (like 18.32.39.png)
                for d in &razer {
                    let selected = app.page == Page::Device(d.id.clone());
                    let short = short_device_label(&d.name);
                    if top_device_tab(ui, selected, &short, d.kind).clicked() {
                        goto = Some(Page::Device(d.id.clone()));
                    }
                }

                // Right utility cluster: Pause/Resume, About (?)
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    if about_icon_btn(ui, app.page == Page::About, app.updater.has_update()).clicked() {
                        goto = Some(Page::About);
                    }

                    if app.engine_unavailable_reason.is_none() {
                        if app.suspended {
                            if widgets::btn_small(ui, Btn::Warn, "Resume")
                                .on_hover_text("Remapping paused — press Resume to re-enable host remaps")
                                .clicked()
                            {
                                app.suspended = false;
                                app.send_engine_control(Control::Suspend(false), "resume remapping");
                            }
                        } else if widgets::btn_small(ui, Btn::Secondary, "Pause")
                            .on_hover_text("Pause host remapping (pass every input through unchanged)")
                            .clicked()
                        {
                            app.suspended = true;
                            app.send_engine_control(Control::Suspend(true), "suspend remapping");
                        }
                    }
                });
            });

            if let Some(p) = goto {
                app.navigate_to(p);
            }
        });

    // --- Bottom status bar (#000000) ----------------------------------------
    egui::Panel::bottom("status_bar")
        .resizable(false)
        .exact_size(26.0)
        .frame(egui::Frame::default().fill(BG_BASE).inner_margin(egui::Margin::symmetric(14, 0)))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (col, text, tip) = remapping_status(app);
                let text_col = if col == ACCENT { TEXT_DIM } else { col };
                widgets::dot(ui, col);
                status_text(ui, &text, text_col, 320.0).on_hover_text(tip);
                sep(ui);

                if app.enumerating {
                    ui.add(egui::Spinner::new().size(11.0).color(ACCENT));
                    status_text(ui, "Scanning Razer devices...", TEXT_DIM, 200.0);
                } else {
                    let n = app.razer_devices().len();
                    widgets::dot(ui, if n > 0 { ACCENT } else { TEXT_MUTED });
                    status_text(
                        ui,
                        &format!("{n} Razer device{}", if n == 1 { "" } else { "s" }),
                        TEXT_DIM,
                        180.0,
                    );
                }
                sep(ui);
                status_text(ui, &app.engine.label(), TEXT_MUTED, 220.0);

                if let Some(f) = &app.fatal {
                    sep(ui);
                    status_text(ui, &format!("Engine error: {f}"), DANGER, ui.available_width() - 90.0);
                } else if let Some(toast) = &app.profile_toast {
                    sep(ui);
                    egui::Frame::new()
                        .fill(ACCENT_DARK)
                        .stroke(Stroke::new(1.0, ACCENT_DIM))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(6, 1))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 5.0;
                                widgets::dot(ui, slot_indicator_color(toast.slot_id));
                                let (icon_rect, _) =
                                    ui.allocate_exact_size(vec2(11.0, 11.0), Sense::hover());
                                sd_card_icon(ui.painter(), icon_rect, ACCENT);
                                let msg = format!(
                                    "{}: {} (Slot #{})",
                                    sanitize_ascii(&toast.device_name),
                                    toast.profile_name,
                                    toast.slot_id
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(msg).size(11.0).strong().color(TEXT_STRONG),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                            .monospace()
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );
                });
            });
        });
}

/// Clear human-readable engine/remapping state with cause & action.
pub fn remapping_status(app: &RustSynapseApp) -> (Color32, String, String) {
    if let Some(reason) = &app.engine_unavailable_reason {
        return (
            DANGER,
            format!("Engine unavailable: {reason} — remapping off"),
            "Close the other Rust Synapse instance and restart to enable host remapping.".into(),
        );
    }
    if let Some(f) = &app.fatal {
        return (
            DANGER,
            format!("Engine unavailable: {f} — remapping off"),
            "The input hook engine stopped unexpectedly. Check the About log.".into(),
        );
    }
    if app.suspended {
        return (
            WARN,
            "Remapping paused — press Resume".into(),
            "All inputs currently pass through unchanged. Click Resume in the top bar to re-enable.".into(),
        );
    }
    match app.engine.hook_health() {
        HookHealth::Healthy => (
            ACCENT,
            "Remapping active".into(),
            "Global input hooks are running — host remaps and macros are active.".into(),
        ),
        HookHealth::Degraded(d) if d.contains("not seen yet") => (
            ACCENT,
            "Remapping active".into(),
            "Input hook engine is installed and ready (idle desktop heartbeat).".into(),
        ),
        HookHealth::Degraded(d) => (
            WARN,
            format!("Remapping degraded: {d}"),
            "Hook heartbeat is delayed; remaps may pause under heavy load or elevated windows.".into(),
        ),
        HookHealth::Down(d) => (
            DANGER,
            format!("Engine unavailable: {d} — remapping off"),
            "Input hook engine is down. Check the About page log for details.".into(),
        ),
    }
}

fn short_device_label(name: &str) -> String {
    let clean = crate::app::sanitize_ascii(name);
    clean
        .strip_prefix("Razer ")
        .or_else(|| clean.strip_prefix("RAZER "))
        .unwrap_or(&clean)
        .to_uppercase()
}

fn top_module_tab(ui: &mut Ui, selected: bool, label: &str, icon: NavIcon, green_brand: bool) -> egui::Response {
    let font = font_semibold(11.5);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, Color32::WHITE);
    let w = 36.0 + galley.size().x + 14.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 0.0, BG_APP);
        p.rect_filled(Rect::from_min_size(rect.min, vec2(rect.width(), 2.0)), 0.0, ACCENT);
    } else if resp.hovered() {
        p.rect_filled(rect, 0.0, BG_DEEP);
    }
    let ic_col = if green_brand || selected {
        ACCENT
    } else if resp.hovered() {
        TEXT_STRONG
    } else {
        TEXT_DIM
    };
    let text_col = if selected {
        TEXT_STRONG
    } else if resp.hovered() {
        TEXT_STRONG
    } else {
        TEXT_DIM
    };
    let ir = Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), vec2(16.0, 16.0));
    if green_brand {
        logo_mark(p, ir);
    } else {
        nav_icon(p, ir, icon, ic_col);
    }
    p.galley_with_override_text_color(pos2(rect.left() + 34.0, rect.center().y - galley.size().y / 2.0), galley, text_col);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn top_device_tab(ui: &mut Ui, selected: bool, label: &str, kind: rsyn_core::DeviceKind) -> egui::Response {
    let font = font_semibold(11.5);
    let display = elide(ui, label, font.clone(), 138.0);
    let galley = ui.painter().layout_no_wrap(display, font, Color32::WHITE);
    let w = 36.0 + galley.size().x + 14.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 0.0, BG_APP);
        p.rect_filled(Rect::from_min_size(rect.min, vec2(rect.width(), 2.0)), 0.0, ACCENT);
    } else if resp.hovered() {
        p.rect_filled(rect, 0.0, BG_DEEP);
    }
    let col = if selected {
        TEXT_STRONG
    } else if resp.hovered() {
        TEXT_STRONG
    } else {
        TEXT_DIM
    };
    let ir = Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), vec2(17.0, 17.0));
    device_icon(p, ir, kind, if selected { ACCENT } else { col });
    p.galley_with_override_text_color(pos2(rect.left() + 34.0, rect.center().y - galley.size().y / 2.0), galley, col);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn about_icon_btn(ui: &mut Ui, active: bool, update_available: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let p = ui.painter();
    let col = if active { ACCENT } else if resp.hovered() { TEXT_STRONG } else { TEXT_DIM };
    p.circle_stroke(rect.center(), 9.0, Stroke::new(1.4, col));
    p.text(rect.center(), Align2::CENTER_CENTER, "?", font_semibold(11.5), col);
    if update_available {
        p.circle_filled(pos2(rect.right() - 4.0, rect.top() + 4.0), 3.0, ACCENT);
    }
    let tip = if update_available {
        "About & Diagnostics (update available)"
    } else {
        "About & Diagnostics"
    };
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}

fn status_text(ui: &mut Ui, text: &str, color: Color32, max_w: f32) -> egui::Response {
    let resp = ui.add(
        egui::Label::new(RichText::new(text).size(11.5).color(color))
            .truncate()
            .sense(Sense::hover()),
    );
    if resp.rect.width() >= max_w - 1.0 || text.len() > 60 {
        resp.clone().on_hover_text(text);
    }
    resp
}

fn sep(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(9.0, 12.0), Sense::hover());
    ui.painter().line_segment([pos2(r.center().x, r.top()), pos2(r.center().x, r.bottom())], Stroke::new(1.0, STROKE));
}

fn logo_mark(p: &egui::Painter, r: Rect) {
    let c = r.center();
    let d = |s: f32| -> Vec<Pos2> {
        vec![pos2(c.x, c.y - s), pos2(c.x + s, c.y), pos2(c.x, c.y + s), pos2(c.x - s, c.y)]
    };
    p.add(Shape::closed_line(d(7.5), Stroke::new(1.6, ACCENT)));
    p.add(Shape::convex_polygon(d(3.5), ACCENT, Stroke::NONE));
}
