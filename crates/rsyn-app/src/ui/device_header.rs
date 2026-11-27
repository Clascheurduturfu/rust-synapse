//! Shared Synapse device sub-header:
//! Row 1: centered uppercase device title + subtle connection status indicator.
//! Row 2: Unified Profile dropdown (on-board slots with SD-card icon + slot dot,
//!        PC profiles with PC icon) + On-Board Memory popover toggle on left,
//!        centered pill tabs (`CUSTOMIZE` / `PERFORMANCE` / `LIGHTING`).

use egui::{Align2, Color32, CursorIcon, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use rsyn_core::Device;

use crate::app::{Page, RustSynapseApp, display_profile_name, sanitize_ascii};
use crate::bg_worker::{self, DeviceProfileOp};
use crate::ondevice::{ActiveProfileSource, DeviceTab, slot_indicator_color};
use crate::theme::*;
use crate::ui::{icons, widgets};

pub fn show(app: &mut RustSynapseApp, ui: &mut Ui, device: &Device) {
    let probe = app.probe_of(&device.id).cloned();

    // --- Row 1: Centered device name + subtle status dot --------------------
    let row_resp = ui.horizontal(|ui| {
        ui.set_min_height(24.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            match &probe {
                None => {
                    widgets::status_dot_text(ui, TEXT_MUTED, "Probing...", false);
                    widgets::spinner(ui);
                }
                Some(p) if !p.opened => {
                    widgets::status_dot_text(ui, TEXT_MUTED, "Host remap only", false);
                }
                Some(p) => {
                    if let Some(b) = p.battery_pct {
                        let col = if b > 20 { ACCENT } else { DANGER };
                        widgets::status_dot_text(ui, col, &format!("Battery {b}%"), false);
                    } else if device.kind == rsyn_core::DeviceKind::Headset {
                        widgets::status_dot_text(ui, WARN, "Standby", false);
                    } else {
                        widgets::status_dot_text(ui, ACCENT, "Connected", false);
                    }
                }
            }
        });
    }).response;

    ui.painter().text(
        pos2(row_resp.rect.center().x, row_resp.rect.center().y),
        Align2::CENTER_CENTER,
        sanitize_ascii(&device.name).to_uppercase(),
        font_heading(16.0),
        TEXT_STRONG,
    );

    ui.add_space(6.0);
}

#[derive(Clone)]
enum DropdownChoice {
    OnDevice(u8),
    Pc(String),
    ManageProfiles,
}

/// Profile bar + sub-tabs strip (Synapse-style unified dropdown + OBM popover).
pub fn show_subbar(
    app: &mut RustSynapseApp,
    ui: &mut Ui,
    device: &Device,
    tab: &mut DeviceTab,
    tabs: &[(DeviceTab, &str, bool, &str)],
) {
    let pid = device.pid;
    let caps = app.probe_of(&device.id).and_then(|p| p.caps);
    let supports_obm = caps.map(|c| c.remap_on_device).unwrap_or(false);
    let sw_profiles = app.store.as_ref().map(|s| s.profiles(pid)).unwrap_or_default();

    let hw_snap = app
        .ondevice_ui
        .get(&device.id)
        .and_then(|st| st.profiles.clone());
    let active_source = app
        .ondevice_ui
        .get(&device.id)
        .and_then(|st| st.active_source.clone());

    let cur_label = app.active_profile_label(device);
    let is_cur_obm = app.active_profile_is_ondevice(device);
    let obm_drawer_open = app
        .ondevice_ui
        .get(&device.id)
        .map(|s| s.obm_drawer_open)
        .unwrap_or(false);

    let mut chosen: Option<DropdownChoice> = None;
    let mut toggle_drawer = false;

    egui::Frame::new()
        .fill(BG_DEEP)
        .corner_radius(R_CONTROL)
        .stroke(Stroke::new(1.0, STROKE))
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("PROFILE").font(font_semibold(10.5)).extra_letter_spacing(1.0).color(TEXT_MUTED));

                // Source indicator glyph next to dropdown value
                let (icon_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                if is_cur_obm {
                    icons::sd_card_icon(ui.painter(), icon_rect, ACCENT);
                } else {
                    icons::pc_icon(ui.painter(), icon_rect, TEXT_DIM);
                }

                egui::ComboBox::from_id_salt(("header_prof_combo", device.id.0.as_str()))
                    .selected_text(RichText::new(&cur_label).color(TEXT_STRONG))
                    .width(190.0)
                    .show_ui(ui, |ui| {
                        // On-board memory slots
                        if supports_obm || hw_snap.is_some() {
                            ui.label(
                                RichText::new("ON-BOARD MEMORY")
                                    .font(font_semibold(10.0))
                                    .extra_letter_spacing(0.8)
                                    .color(TEXT_MUTED),
                            );
                            if let Some(snap) = &hw_snap {
                                for &slot_id in &snap.ids {
                                    let slot_name = display_profile_name(
                                        slot_id,
                                        snap.names.get(&slot_id).map(String::as_str),
                                    );
                                    let is_act = match &active_source {
                                        Some(ActiveProfileSource::OnDevice(id)) => *id == slot_id,
                                        None => is_cur_obm && snap.active == Some(slot_id),
                                        _ => false,
                                    };
                                    let clicked = ui
                                        .horizontal(|ui| {
                                            let dot_c = slot_indicator_color(slot_id);
                                            let (dr, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
                                            ui.painter().circle_filled(dr.center(), 3.5, dot_c);
                                            let (ir, _) = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::hover());
                                            icons::sd_card_icon(ui.painter(), ir, if is_act { ACCENT } else { TEXT_DIM });
                                            let txt = RichText::new(slot_name)
                                                .color(if is_act { ACCENT } else { TEXT });
                                            ui.selectable_label(is_act, txt).clicked()
                                        })
                                        .inner;
                                    if clicked {
                                        chosen = Some(DropdownChoice::OnDevice(slot_id));
                                    }
                                }
                            } else {
                                ui.label(RichText::new("Reading on-board slots...").size(11.5).color(TEXT_DIM));
                            }
                            ui.separator();
                        }

                        // PC Profiles
                        ui.label(
                            RichText::new("ON COMPUTER")
                                .font(font_semibold(10.0))
                                .extra_letter_spacing(0.8)
                                .color(TEXT_MUTED),
                        );
                        if sw_profiles.is_empty() {
                            ui.label(RichText::new("No saved PC profiles").size(11.5).color(TEXT_DIM));
                        }
                        for p in &sw_profiles {
                            let is_act = match &active_source {
                                Some(ActiveProfileSource::Pc(n)) => n == &p.name,
                                None => !is_cur_obm
                                    && app.store.as_ref().and_then(|s| s.active_profile(pid)).as_deref()
                                        == Some(p.name.as_str()),
                                _ => false,
                            };
                            let clicked = ui
                                .horizontal(|ui| {
                                    let (ir, _) = ui.allocate_exact_size(vec2(13.0, 13.0), Sense::hover());
                                    icons::pc_icon(ui.painter(), ir, if is_act { ACCENT } else { TEXT_DIM });
                                    let txt = RichText::new(&p.name).color(if is_act { ACCENT } else { TEXT });
                                    ui.selectable_label(is_act, txt).clicked()
                                })
                                .inner;
                            if clicked {
                                chosen = Some(DropdownChoice::Pc(p.name.clone()));
                            }
                        }

                        ui.separator();
                        if ui
                            .selectable_label(false, RichText::new("+ Manage Profiles…").color(ACCENT))
                            .clicked()
                        {
                            chosen = Some(DropdownChoice::ManageProfiles);
                        }
                    });

                // On-Board Memory quick-popover button (Synapse SD-card icon)
                if supports_obm || hw_snap.is_some() {
                    if obm_sd_button(ui, obm_drawer_open)
                        .on_hover_text("On-Board Memory profiles & slots")
                        .clicked()
                    {
                        toggle_drawer = true;
                    }
                }

                if ui
                    .add(egui::Button::new(RichText::new("•••").size(12.0).color(TEXT_DIM)).frame(false))
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text("Manage on-board & PC profiles")
                    .clicked()
                {
                    chosen = Some(DropdownChoice::ManageProfiles);
                }

                ui.add_space(12.0);
                widgets::tab_strip(ui, tab, tabs);
            });
        });

    if toggle_drawer {
        let mut st = app.ondevice_ui(&device.id);
        st.obm_drawer_open = !st.obm_drawer_open;
        app.set_ondevice_ui(&device.id, st);
    }

    match chosen {
        Some(DropdownChoice::OnDevice(slot_id)) => {
            app.select_ondevice_profile(device, slot_id);
        }
        Some(DropdownChoice::Pc(name)) => {
            app.select_pc_profile(pid, &name);
        }
        Some(DropdownChoice::ManageProfiles) => {
            app.profiles_ui.selected_pid = Some(pid);
            app.navigate_to(Page::Profiles);
        }
        None => {}
    }

    // Inline Synapse-style On-Board Memory Popover when SD-card button is toggled open
    if obm_drawer_open && (supports_obm || hw_snap.is_some()) {
        ui.add_space(6.0);
        show_obm_drawer(app, ui, device);
    }

    ui.add_space(10.0);
}

fn obm_sd_button(ui: &mut Ui, open: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 22.0), Sense::click());
    let bg = if open {
        ACCENT_DARK
    } else if resp.hovered() {
        BG_RAISED_HI
    } else {
        BG_RAISED
    };
    let border = if open { ACCENT } else if resp.hovered() { STROKE_STRONG } else { STROKE };
    let p = ui.painter();
    p.rect_filled(rect, R_CONTROL, bg);
    p.rect_stroke(rect, R_CONTROL, Stroke::new(1.0, border), StrokeKind::Inside);
    let ir = Rect::from_center_size(rect.center(), vec2(13.0, 13.0));
    icons::sd_card_icon(p, ir, if open || resp.hovered() { ACCENT } else { TEXT_DIM });
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn show_obm_drawer(app: &mut RustSynapseApp, ui: &mut Ui, device: &Device) {
    let mut st = app.ondevice_ui(&device.id);
    widgets::card(ui, |ui| {
        widgets::card_header(
            ui,
            "On-Board Memory",
            "Hardware profile slots stored inside the device",
            |ui| {
                if st.profiles_loading || st.profile_op_running {
                    widgets::spinner(ui);
                }
                if widgets::btn_small(ui, widgets::Btn::Secondary, "Refresh").clicked() {
                    st.profiles_loading = true;
                    bg_worker::spawn_ondevice_profiles(app.bg_tx(), device.clone());
                }
                if widgets::btn_small(ui, widgets::Btn::Secondary, "Manage in Profiles").clicked() {
                    st.obm_drawer_open = false;
                    app.profiles_ui.selected_pid = Some(device.pid);
                    app.navigate_to(Page::Profiles);
                }
                if widgets::btn_small(ui, widgets::Btn::Ghost, "Close").clicked() {
                    st.obm_drawer_open = false;
                }
            },
        );

        if let Some(err) = &st.profile_error {
            ui.label(RichText::new(err).size(11.5).color(DANGER));
        }

        if let Some(snap) = st.profiles.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                for &slot_id in &snap.ids {
                    let is_hw_active = snap.active == Some(slot_id);
                    let slot_name = display_profile_name(
                        slot_id,
                        snap.names.get(&slot_id).map(String::as_str),
                    );
                    let dot_c = slot_indicator_color(slot_id);
                    egui::Frame::new()
                        .fill(if is_hw_active { ACCENT_DARK } else { BG_APP })
                        .corner_radius(R_CONTROL)
                        .stroke(Stroke::new(1.0, if is_hw_active { ACCENT } else { STROKE }))
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (dr, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
                                ui.painter().circle_filled(dr.center(), 3.5, dot_c);
                                ui.label(
                                    RichText::new(&slot_name)
                                        .font(font_semibold(12.5))
                                        .color(if is_hw_active { Color32::WHITE } else { TEXT_STRONG }),
                                );
                                ui.label(RichText::new(format!("#{slot_id}")).monospace().size(11.0).color(TEXT_MUTED));
                                if !is_hw_active {
                                    if widgets::btn_small(ui, widgets::Btn::Primary, "Activate").clicked() {
                                        app.set_ondevice_ui(&device.id, st.clone());
                                        app.select_ondevice_profile(device, slot_id);
                                        return;
                                    }
                                } else {
                                    widgets::chip(ui, widgets::Chip::Ok, "Active");
                                }
                            });
                        });
                }
            });

            if snap.ids.len() < 5 {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Add slot #").size(11.5).color(TEXT_DIM));
                    ui.add(egui::DragValue::new(&mut st.create_id).range(2..=5));
                    let create_id = st.create_id;
                    if widgets::btn_enabled(ui, !st.profile_op_running, widgets::Btn::Secondary, "+ Create slot")
                        .clicked()
                    {
                        st.profile_op_running = true;
                        bg_worker::spawn_ondevice_profile_op(
                            app.bg_tx(),
                            device.clone(),
                            DeviceProfileOp::Create(create_id),
                        );
                    }
                });
            }
        } else {
            ui.label(RichText::new("Loading on-board profile slots...").size(12.0).color(TEXT_DIM));
        }
    });
    app.set_ondevice_ui(&device.id, st);
}
