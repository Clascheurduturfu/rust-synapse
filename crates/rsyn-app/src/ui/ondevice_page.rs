//! On-device ("OBM") section — settings stored on the mouse itself:
//! device profiles (class 0x05), button remap (class 0x02), region
//! lighting (class 0x0F) and macro storage info (class 0x06).
//!
//! SAFETY (docs/RAZER_PROTOCOL.md §12.11 — resolved v1.2, REA §9.0):
//! - read-back (`0x02/0x8C`, corrected `[profileId, buttonId, buttonMode]`
//!   args) is verified safe but runs ONLY on the explicit "Read from
//!   device" click — never in polling or render loops;
//! - `button_assignment_list` / `button_mapping_mode` GETs answer
//!   benign-but-FAILURE in the power-on state — not called anywhere;
//! - brightness GET answers FAILURE on this device — not queried here;
//! - every SET is spawned by a bg worker from an explicit user click only;
//! - auto-queries on section open are the verified-safe GETs only
//!   (class 0x05/0x0F/0x06).

use egui::{Align2, Color32, CursorIcon, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use rsyn_core::keys::{self, KeyCode};
use rsyn_core::{
    Device, DeviceAction, DeviceId, DpiAction, PowerAction, ProfileAction, ScrollWheelAction,
    Win8Shortcut,
};

use crate::app::{Page, RustSynapseApp};
use crate::bg_worker;
use crate::mappings;
use crate::ondevice::{
    EMULATE_BUTTONS, MEDIA_KEYS, MODIFIER_LABELS, MacroVariant, RAZER_KEY_CODES, RegionKind,
    TurboTarget, ActionDraft, ActionKind, action_label, emulate_button_name, layer_name,
    mem_label, razer_label, region_effect_name, region_name, scroll_name, standard_buttons,
    switch_kind, trinity_side_buttons,
};
use crate::theme::*;
use crate::ui::widgets::{self, Btn, Chip, notice};

#[allow(dead_code)]
pub fn show(app: &mut RustSynapseApp, ui: &mut Ui, id: &DeviceId) {
    let Some(probe) = app.probe_of(id).cloned() else {
        notice(ui, TEXT_DIM, "Probing device…");
        return;
    };
    if !probe.opened {
        notice(
            ui,
            WARN,
            "No vendor protocol channel — the on-device section needs a writable control interface.",
        );
        return;
    }
    let Some(caps) = probe.caps else { return };
    let device = app.device_by_id(id).cloned();

    let mut st = app.ondevice_ui(id);

    // Auto-query once per section entry: the verified-safe GETs only.
    if let Some(dev) = &device {
        if !st.profiles_queried && !st.profiles_loading {
            st.profiles_loading = true;
            bg_worker::spawn_ondevice_profiles(app.bg_tx(), dev.clone());
        }
        if !st.regions_queried && !st.regions_loading {
            st.regions_loading = true;
            bg_worker::spawn_ondevice_regions(app.bg_tx(), dev.clone());
        }
        if !st.macros_queried && !st.macros_loading {
            st.macros_loading = true;
            bg_worker::spawn_ondevice_macro_storage(app.bg_tx(), dev.clone());
        }
    }

    notice(
        ui,
        TEXT_DIM,
        "Stored on the mouse itself — these settings apply even without Rust Synapse running. \
         Changes are written to hardware only when you click Apply.",
    );
    ui.add_space(6.0);

    let mut goto_profiles = false;
    egui::ScrollArea::vertical()
        .max_height(ui.available_height() - 10.0)
        .show(ui, |ui| {
            // Slim link to the single hardware profile editor on the Profiles page
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("ON-BOARD PROFILES")
                                .font(font_heading(14.0))
                                .extra_letter_spacing(0.8)
                                .color(TEXT_STRONG),
                        );
                        ui.label(
                            RichText::new("Hardware profile slots are managed on the Profiles page.")
                                .size(12.0)
                                .color(TEXT_DIM),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::btn_small(ui, Btn::Secondary, "Manage on-board profiles → Profiles").clicked() {
                            goto_profiles = true;
                        }
                    });
                });
            });
            ui.add_space(12.0);
            if caps.remap_on_device {
                remap_card(app, ui, id, &device, &mut st);
                ui.add_space(10.0);
            }
            regions_card(app, ui, id, &device, &mut st);
            if caps.macro_on_device {
                ui.add_space(10.0);
                macro_storage_card(app, ui, id, &device, &mut st);
            }
        });

    app.set_ondevice_ui(id, st);
    if goto_profiles {
        if let Some(dev) = &device {
            app.profiles_ui.selected_pid = Some(dev.pid);
        }
        app.navigate_to(Page::Profiles);
    }
}

fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    widgets::card(ui, body);
}

fn spinner_or(ui: &mut Ui, running: bool, body: impl FnOnce(&mut Ui)) {
    if running {
        widgets::spinner(ui);
        ui.label(RichText::new("Working…").size(12.0).color(TEXT_DIM));
    } else {
        body(ui);
    }
}

// ---------------------------------------------------------------------------
// On-device remap
// ---------------------------------------------------------------------------

fn remap_card(
    app: &mut RustSynapseApp,
    ui: &mut Ui,
    id: &DeviceId,
    device: &Option<Device>,
    st: &mut crate::ondevice::OnDeviceUi,
) {
    card(ui, |ui| {
        widgets::card_header(ui, "On-device remap", "Button assignments written into the mouse's on-board memory", |_| {});
        notice(
            ui,
            TEXT_DIM,
            "Read-back queries stored bindings from the mouse's on-board memory only when you click Read from device.",
        );
        ui.add_space(4.0);

        // Layer toggle (Normal / Hypershift are separate bindings) + read-back.
        ui.horizontal(|ui| {
            widgets::field_label(ui, "Layer");
            for (val, label) in [
                (rsyn_core::ButtonLayer::Normal, "Normal"),
                (rsyn_core::ButtonLayer::Hypershift, "Hypershift"),
            ] {
                let selected = st.layer == val;
                let g = ui.painter().layout_no_wrap(label.into(), font_semibold(12.0), Color32::WHITE);
                let sz = vec2(g.size().x + 22.0, 26.0);
                let (r, resp) = ui.allocate_exact_size(sz, Sense::click());
                if ui.is_rect_visible(r) {
                    let p = ui.painter();
                    let (fill, stroke, col) = if selected {
                        (BG_RAISED_HI, ACCENT, TEXT_STRONG)
                    } else if resp.hovered() {
                        (BG_RAISED, STROKE_STRONG, TEXT_STRONG)
                    } else {
                        (BG_DEEP, STROKE_CONTROL, TEXT)
                    };
                    p.rect(r, R_PILL, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
                    p.galley_with_override_text_color(r.center() - g.size() / 2.0, g, col);
                }
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !selected {
                    st.layer = val;
                }
            }
            ui.add_space(8.0);
            if st.buttons_reading {
                widgets::spinner(ui);
                ui.label(RichText::new("Reading device…").size(12.0).color(TEXT_DIM));
            } else if widgets::btn_small(ui, Btn::Secondary, "Read from device").clicked() {
                let mut ids: Vec<u8> = trinity_side_buttons()
                    .iter()
                    .map(|(_, b)| *b)
                    .collect();
                ids.extend(standard_buttons().iter().map(|(_, b)| *b));
                ids.extend(st.extra_buttons.iter().copied());
                st.buttons_reading = true;
                st.read_error = None;
                if let Some(dev) = device {
                    bg_worker::spawn_ondevice_read_buttons(
                        app.bg_tx(),
                        dev.clone(),
                        None,
                        st.layer.code(),
                        ids,
                    );
                }
                app.log_line(format!(
                    "{}: reading on-device assignments ({} layer) — explicit read, corrected args",
                    app.device_name(id),
                    layer_name(st.layer.code())
                ));
            }
            if let Some(e) = &st.read_error {
                ui.label(RichText::new(format!("read failed: {e}")).size(12.0).color(DANGER));
            }
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!(
                    "{} pending edit(s)",
                    st.drafts
                        .keys()
                        .filter(|(l, _)| *l == st.layer.code())
                        .count()
                ))
                .size(11.5)
                .color(TEXT_DIM),
            );
        });

        // Button grid: Side-by-side 12-button thumb grid (3x4, visually matching
        // Customize's 12-button sideplate) + standard mouse buttons + tracked raw ids.
        let side = trinity_side_buttons();
        let std_btns = standard_buttons();
        ui.add_space(6.0);
        widgets::two_columns(
            ui,
            st,
            0.52,
            16.0,
            |st, ui| {
                widgets::section_label(ui, "12-Button Thumb Grid (ids 64-75)");
                ui.add_space(4.0);
                egui::Grid::new("obm_side_grid")
                    .min_col_width(108.0)
                    .spacing([6.0, 6.0])
                    .show(ui, |ui| {
                        for (idx, (i, btn_id)) in side.iter().enumerate() {
                            let label = format!("Side {i}");
                            let key = (st.layer.code(), *btn_id);
                            let edited = st.drafts.get(&key);
                            let written = st.written.get(&key);
                            let failed = st
                                .last_button_results
                                .iter()
                                .any(|(b, l, ok, _)| b == btn_id && l == &key.0 && !ok);
                            let sub = edited
                                .map(|d| d.label())
                                .unwrap_or_else(|| written.map(action_label).unwrap_or_else(|| "Default".into()));
                            let selected = st.editing_cell == Some(*btn_id);
                            if remap_tile(ui, &label, &sub, edited.is_some(), failed, written.is_some(), selected).clicked() {
                                let prefill = match edited {
                                    Some(d) => Some(d.clone()),
                                    None => Some(crate::ondevice::ActionDraft::from_written(written)),
                                };
                                st.editing_cell = Some(*btn_id);
                                st.editing_draft = prefill;
                            }
                            if idx % 3 == 2 {
                                ui.end_row();
                            }
                        }
                    });
            },
            |st, ui| {
                widgets::section_label(ui, "Top & Scroll Buttons");
                ui.add_space(4.0);
                let mut right_cells: Vec<(String, u8)> = std_btns.iter().map(|(n, b)| (n.to_string(), *b)).collect();
                for extra in &st.extra_buttons {
                    right_cells.push((format!("Button {extra}"), *extra));
                }
                egui::Grid::new("obm_std_grid")
                    .min_col_width(114.0)
                    .spacing([6.0, 6.0])
                    .show(ui, |ui| {
                        for (idx, (label, btn_id)) in right_cells.iter().enumerate() {
                            let key = (st.layer.code(), *btn_id);
                            let edited = st.drafts.get(&key);
                            let written = st.written.get(&key);
                            let failed = st
                                .last_button_results
                                .iter()
                                .any(|(b, l, ok, _)| b == btn_id && l == &key.0 && !ok);
                            let sub = edited
                                .map(|d| d.label())
                                .unwrap_or_else(|| written.map(action_label).unwrap_or_else(|| "Default".into()));
                            let selected = st.editing_cell == Some(*btn_id);
                            if remap_tile(ui, label, &sub, edited.is_some(), failed, written.is_some(), selected).clicked() {
                                let prefill = match edited {
                                    Some(d) => Some(d.clone()),
                                    None => Some(crate::ondevice::ActionDraft::from_written(written)),
                                };
                                st.editing_cell = Some(*btn_id);
                                st.editing_draft = prefill;
                            }
                            if idx % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
            },
        );

        // Raw id tracking row.
        ui.horizontal(|ui| {
            widgets::field_label(ui, "Track raw button id");
            let mut raw = st.raw_button_id;
            ui.add(egui::DragValue::new(&mut raw).range(1..=255));
            st.raw_button_id = raw;
            if widgets::btn_small(ui, Btn::Secondary, "Add to grid").clicked() {
                let known = side.iter().any(|(_, b)| b == &st.raw_button_id)
                    || standard_buttons().iter().any(|(_, b)| b == &st.raw_button_id)
                    || st.extra_buttons.contains(&st.raw_button_id);
                if !known {
                    st.extra_buttons.insert(st.raw_button_id);
                }
            }
            ui.label(
                RichText::new(
                    "advanced — for ids outside the documented grid (side buttons 64–75 and \
                     standard Bx ids 1/2/3/4/5/9/10, REA §9.2)",
                )
                .size(11.0)
                .color(TEXT_DIM),
            );
        });

        // Cell editor — typed action picker over the DeviceAction catalog
        // (REA §9.1), with the raw fnId + hex editor as the escape hatch.
        if let Some(cell) = st.editing_cell {
            ui.add_space(8.0);
            egui::Frame::new()
                .fill(egui::Color32::from_rgb(0x17, 0x17, 0x17))
                .corner_radius(R_CARD)
                .inner_margin(egui::Margin::same(14))
                .stroke(Stroke::new(1.0, ACCENT.gamma_multiply(0.6)))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(format!(
                            "BUTTON {cell} — {} LAYER",
                            layer_name(st.layer.code()).to_uppercase()
                        ))
                        .font(font_heading(14.0))
                        .extra_letter_spacing(0.6)
                        .color(TEXT_STRONG),
                    );
                    ui.add_space(4.0);

                    // Action-type groups (Raw stays the last escape hatch).
                    let kind = st
                        .editing_draft
                        .as_ref()
                        .map(|d| d.kind())
                        .unwrap_or(ActionKind::Off);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for k in ActionKind::ALL {
                            if widgets::pill(ui, kind == k, k.label()).clicked() && kind != k {
                                st.editing_draft = Some(switch_kind(st.editing_draft.as_ref(), k));
                            }
                        }
                    });
                    ui.add_space(2.0);

                    // Per-group parameters. Field-disjoint borrows: the
                    // profile ids are cloned before the draft borrow starts.
                    let stored_profile_ids = st
                        .profiles
                        .as_ref()
                        .map(|s| s.ids.clone())
                        .unwrap_or_default();
                    let key_filter = &mut st.editing_key_filter;
                    let draft = st
                        .editing_draft
                        .get_or_insert(ActionDraft::Off);
                    editor_params(key_filter, &stored_profile_ids, ui, draft);

                    if let Some(d) = &st.editing_draft {
                        if let Err(e) = d.to_device_action() {
                            ui.label(RichText::new(e).size(12.0).color(DANGER));
                        }
                    }

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let key = (st.layer.code(), cell);
                        if widgets::btn_small(ui, Btn::Primary, "Save to grid").clicked() {
                            let draft = st.editing_draft.clone().unwrap_or(ActionDraft::Off);
                            match draft.to_device_action() {
                                Ok(_) => {
                                    st.drafts.insert(key, draft);
                                    st.editing_cell = None;
                                    st.editing_draft = None;
                                    st.remap_error = None;
                                }
                                Err(e) => {
                                    st.remap_error = Some(format!("button {cell}: {e}"));
                                }
                            }
                        }
                        if widgets::btn_small(ui, Btn::Secondary, "Discard pending edit").clicked() {
                            st.drafts.remove(&key);
                            st.editing_cell = None;
                            st.editing_draft = None;
                            st.remap_error = None;
                        }
                        if !side.iter().any(|(_, b)| b == &cell)
                            && widgets::btn_small(ui, Btn::Danger, "Remove cell from grid").clicked()
                        {
                            st.extra_buttons.remove(&cell);
                            st.editing_cell = None;
                            st.editing_draft = None;
                        }
                        if widgets::btn_small(ui, Btn::Ghost, "Close").clicked() {
                            st.editing_cell = None;
                            st.editing_draft = None;
                        }
                    });
                });
        }

        ui.add_space(6.0);

        // Apply row.
        ui.horizontal(|ui| {
            let pending = st.drafts.len();
            if st.remap_running {
                widgets::spinner(ui);
                ui.label(
                    RichText::new("Writing on-device assignments into the then-active profile…")
                        .size(12.0)
                        .color(TEXT_DIM),
                );
            } else {
                let apply_label = format!("Apply {pending} change(s) to device");
                if widgets::btn_enabled(ui, pending > 0, Btn::Primary, &apply_label).clicked() {
                    match st.validate_edits() {
                        Err(e) => st.remap_error = Some(e),
                        Ok(writes) => {
                            st.remap_error = None;
                            st.remap_running = true;
                            st.last_button_results.clear();
                            if let Some(dev) = device {
                                bg_worker::spawn_ondevice_apply_buttons(
                                    app.bg_tx(),
                                    dev.clone(),
                                    None,
                                    writes.clone(),
                                );
                            }
                            app.log_line(format!(
                                "{}: writing {} on-device button assignment(s) (then-active profile, REA §9.0)",
                                app.device_name(id),
                                writes.len()
                            ));
                        }
                    }
                }
                if widgets::btn_enabled(ui, pending > 0, Btn::Secondary, "Discard edits").clicked() {
                    st.drafts.clear();
                    st.remap_error = None;
                }
            }
            if let Some(e) = &st.remap_error {
                ui.label(RichText::new(e).size(12.0).color(DANGER));
            }
        });

        // Per-button results of the last apply — status chips
        // (ok = green, error = red; the failure detail is on hover + below).
        if !st.last_button_results.is_empty() {
            ui.add_space(6.0);
            widgets::section_label(ui, "Last apply");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (b, l, ok, msg) in &st.last_button_results {
                    let text = format!("button {b} · {}", layer_name(*l));
                    if *ok {
                        widgets::chip(ui, Chip::Ok, &format!("{text} · ok"));
                    } else {
                        widgets::chip(ui, Chip::Error, &format!("{text} · failed")).on_hover_text(msg.clone());
                    }
                }
            });
            for (b, l, ok, msg) in &st.last_button_results {
                if !*ok {
                    ui.label(
                        RichText::new(format!("button {b} ({}): FAILED — {msg}", layer_name(*l)))
                            .size(11.5)
                            .color(DANGER),
                    );
                }
            }
        }
    });
}

/// One on-device button cell (Synapse-style tile): name on top, current /
/// pending action below. Pending edit = green border + dot, last write
/// failed = red border, selected (editor open) = green fill tint.
fn remap_tile(
    ui: &mut Ui,
    label: &str,
    sub: &str,
    edited: bool,
    failed: bool,
    known: bool,
    selected: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(114.0, 48.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let hovered = resp.hovered();
        let fill = if selected {
            ACCENT_DARK.gamma_multiply(0.55)
        } else if hovered {
            BG_CARD_HOVER
        } else {
            BG_APP
        };
        let border = if failed {
            DANGER
        } else if edited || selected || hovered {
            ACCENT
        } else {
            STROKE
        };
        p.rect(rect, R_CONTROL, fill, Stroke::new(if edited || failed { 1.5 } else { 1.0 }, border), StrokeKind::Inside);
        p.text(
            pos2(rect.left() + 10.0, rect.top() + 14.0),
            Align2::LEFT_CENTER,
            label.to_uppercase(),
            font_semibold(10.5),
            TEXT_MUTED,
        );
        let col = if edited {
            ACCENT
        } else if known {
            TEXT_STRONG
        } else {
            TEXT_DIM
        };
        let text = crate::ui::sidebar::elide(ui, sub, font_semibold(12.5), rect.width() - 20.0);
        p.text(pos2(rect.left() + 10.0, rect.top() + 33.0), Align2::LEFT_CENTER, text, font_semibold(12.5), col);
        if edited {
            p.circle_filled(pos2(rect.right() - 10.0, rect.top() + 10.0), 3.5, ACCENT);
        }
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(sub.to_string())
}

// ---------------------------------------------------------------------------
// Action picker parameter editors (per ActionKind group)
// ---------------------------------------------------------------------------

/// Parameter editors for the selected action group. Validation lives in
/// `ActionDraft::to_device_action` and is displayed by the caller — nothing
/// here blocks editing, it only feeds the draft.
pub(crate) fn editor_params(
    key_filter: &mut String,
    stored_profile_ids: &[u8],
    ui: &mut Ui,
    draft: &mut ActionDraft,
) {
    match draft {
        ActionDraft::Off => {
            ui.label(
                RichText::new(
                    "The button will do nothing (fnId 0 — Synapse's default binding).",
                )
                .color(TEXT_DIM),
            );
        }
        ActionDraft::Key { modifiers, key } => {
            ui.horizontal_wrapped(|ui| {
                ui.label("Modifiers:");
                for i in 0..8 {
                    widgets::checkbox(ui, &mut modifiers[i], MODIFIER_LABELS[i]);
                }
            });
            ui.label("Key:");
            key_search_ui(key_filter, ui, key);
        }
        ActionDraft::Media { key } => {
            ui.horizontal(|ui| {
                ui.label("Media key:");
                egui::ComboBox::from_id_salt("obm_media_key")
                    .selected_text(keys::key_display_name(*key))
                    .show_ui(ui, |ui| {
                        for m in MEDIA_KEYS {
                            ui.selectable_value(key, m, keys::key_display_name(m));
                        }
                    });
            });
        }
        ActionDraft::Button { button_id } => {
            ui.horizontal(|ui| {
                ui.label("Emulated button:");
                egui::ComboBox::from_id_salt("obm_button_code")
                    .selected_text(emulated_button_text(*button_id))
                    .show_ui(ui, |ui| {
                        for (name, id) in EMULATE_BUTTONS {
                            ui.selectable_value(button_id, id, name);
                        }
                    });
            });
        }
        ActionDraft::Macro { macro_id_text, variant, repeats } => {
            ui.horizontal(|ui| {
                ui.label("Macro id:");
                ui.add_sized(
                    [120.0, 20.0],
                    egui::TextEdit::singleline(macro_id_text).hint_text("0x1211 / decimal"),
                );
                ui.separator();
                egui::ComboBox::from_id_salt("obm_macro_variant")
                    .selected_text(variant.name())
                    .show_ui(ui, |ui| {
                        for v in MacroVariant::ALL {
                            ui.selectable_value(variant, v, v.name());
                        }
                    });
                if *variant == MacroVariant::Play {
                    ui.label("repeats:");
                    ui.add(egui::DragValue::new(repeats).range(1..=255));
                }
            });
            ui.label(
                RichText::new(
                    "id of a macro stored in the mouse's on-board memory (max id in the storage \
                     card below) — 0 is not a valid slot",
                )
                .size(11.0)
                .color(TEXT_DIM),
            );
        }
        ActionDraft::Dpi(action) => {
            ui.horizontal(|ui| {
                ui.label("DPI action:");
                egui::ComboBox::from_id_salt("obm_dpi_action")
                    .selected_text(crate::ondevice::dpi_action_label(*action))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(action, DpiAction::Up, "Up");
                        ui.selectable_value(action, DpiAction::Down, "Down");
                        ui.selectable_value(action, DpiAction::CycleUp, "Cycle Up");
                        ui.selectable_value(action, DpiAction::CycleDown, "Cycle Down");
                        let prev = match action {
                            DpiAction::Clutch { x, y } => (*x, *y),
                            _ => (800u16, 800u16),
                        };
                        if ui
                            .selectable_label(
                                matches!(action, DpiAction::Clutch { .. }),
                                "Clutch (hold DPI)",
                            )
                            .clicked()
                        {
                            *action = DpiAction::Clutch { x: prev.0, y: prev.1 };
                        }
                    });
                if let DpiAction::Clutch { x, y } = action {
                    ui.label("while held:");
                    ui.add(egui::DragValue::new(x).range(0..=65535));
                    ui.label("x ·");
                    ui.add(egui::DragValue::new(y).range(0..=65535));
                    ui.label("y");
                }
            });
        }
        ActionDraft::Profile(action) => {
            ui.horizontal(|ui| {
                ui.label("Profile action:");
                egui::ComboBox::from_id_salt("obm_profile_action")
                    .selected_text(crate::ondevice::profile_action_label(*action))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(action, ProfileAction::Up, "Up");
                        ui.selectable_value(action, ProfileAction::Down, "Down");
                        ui.selectable_value(action, ProfileAction::CycleUp, "Cycle Up");
                        ui.selectable_value(action, ProfileAction::CycleDown, "Cycle Down");
                        let prev = match action {
                            ProfileAction::Specific { profile_id } => *profile_id,
                            _ => 2u8,
                        };
                        if ui
                            .selectable_label(
                                matches!(action, ProfileAction::Specific { .. }),
                                "Specific…",
                            )
                            .clicked()
                        {
                            *action = ProfileAction::Specific { profile_id: prev };
                        }
                    });
                if let ProfileAction::Specific { profile_id } = action {
                    ui.label("id:");
                    ui.add(egui::DragValue::new(profile_id).range(0..=255));
                }
            });
            if !stored_profile_ids.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("stored device profiles:").size(11.5).color(TEXT_DIM));
                    for pid in stored_profile_ids {
                        if let ProfileAction::Specific { profile_id } = action {
                            if ui.selectable_label(*profile_id == *pid, format!("{pid}")).clicked() {
                                *profile_id = *pid;
                            }
                        }
                    }
                });
            }
        }
        ActionDraft::HypershiftToggle => {
            ui.label(
                RichText::new("Toggles the Hypershift layer on the device (fnId 12).")
                    .color(TEXT_DIM),
            );
        }
        ActionDraft::Turbo(t) => {
            ui.horizontal(|ui| {
                ui.label("Target:");
                let is_key = matches!(t.target, TurboTarget::Key { .. });
                if ui.selectable_label(is_key, "Key").clicked() && !is_key {
                    t.target = TurboTarget::Key { modifiers: [false; 8], key: keys::KEY_W };
                }
                if ui.selectable_label(!is_key, "Mouse button").clicked() && is_key {
                    t.target = TurboTarget::Button { button_id: 4 };
                }
                ui.separator();
                ui.label("Keys per second:");
                ui.add(egui::DragValue::new(&mut t.keys_per_second).range(1..=1000));
                ui.label(
                    RichText::new(format!(
                        "= repeats every {} ms (Synapse default 7)",
                        DeviceAction::turbo_interval_ms(t.keys_per_second)
                    ))
                    .size(11.5)
                    .color(TEXT_DIM),
                );
            });
            match &mut t.target {
                TurboTarget::Key { modifiers, key } => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Modifiers:");
                        for i in 0..8 {
                            widgets::checkbox(ui, &mut modifiers[i], MODIFIER_LABELS[i]);
                        }
                    });
                    ui.label("Key:");
                    key_search_ui(key_filter, ui, key);
                }
                TurboTarget::Button { button_id } => {
                    ui.horizontal(|ui| {
                        ui.label("Emulated button:");
                        egui::ComboBox::from_id_salt("obm_turbo_button")
                            .selected_text(emulated_button_text(*button_id))
                            .show_ui(ui, |ui| {
                                for (name, id) in EMULATE_BUTTONS {
                                    ui.selectable_value(button_id, id, name);
                                }
                            });
                    });
                }
            }
        }
        ActionDraft::ScrollWheel(action) => {
            ui.horizontal(|ui| {
                ui.label("Scroll wheel mode:");
                egui::ComboBox::from_id_salt("obm_scroll_action")
                    .selected_text(scroll_name(*action))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(action, ScrollWheelAction::Up, "Up");
                        ui.selectable_value(action, ScrollWheelAction::Down, "Down");
                        ui.selectable_value(action, ScrollWheelAction::CycleUp, "Cycle Up");
                        ui.selectable_value(action, ScrollWheelAction::CycleDown, "Cycle Down");
                    });
            });
        }
        ActionDraft::Win8Shortcut(action) => {
            ui.horizontal(|ui| {
                ui.label("Windows shortcut:");
                egui::ComboBox::from_id_salt("obm_win8_action")
                    .selected_text(crate::ondevice::win8_action_label(*action))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(action, Win8Shortcut::Screenshot, "Screenshot");
                        ui.selectable_value(action, Win8Shortcut::XboxGameBar, "Xbox Game Bar");
                        ui.selectable_value(action, Win8Shortcut::CycleApps, "Cycle Apps");
                    });
            });
        }
        ActionDraft::Power(action) => {
            ui.horizontal(|ui| {
                ui.label("System control:");
                egui::ComboBox::from_id_salt("obm_power_action")
                    .selected_text(crate::ondevice::power_action_label(*action))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(action, PowerAction::SystemPower, "Power Down");
                        ui.selectable_value(action, PowerAction::SystemSleep, "Sleep");
                        ui.selectable_value(action, PowerAction::SystemWake, "Wake");
                    });
            });
        }
        ActionDraft::DoubleClick => {
            ui.label(
                RichText::new("Sends a double click (fnId 11).").color(TEXT_DIM),
            );
        }
        ActionDraft::RazerKey { code } => {
            ui.horizontal(|ui| {
                ui.label("Special key:");
                egui::ComboBox::from_id_salt("obm_razer_key")
                    .selected_text(razer_label(*code))
                    .show_ui(ui, |ui| {
                        for (name, c) in RAZER_KEY_CODES {
                            ui.selectable_value(code, c, name);
                        }
                    });
                ui.label("raw code:");
                ui.add(egui::DragValue::new(code).range(0..=255));
            });
        }
        ActionDraft::Controller { fw_id } => {
            ui.horizontal(|ui| {
                ui.label("Controller fwId:");
                ui.add(egui::DragValue::new(fw_id).range(0..=255));
                ui.label(
                    RichText::new(
                        "gamepad button emulation (Xbox/PlayStation table — irrelevant for mice, REA §9.1)",
                    )
                    .size(11.0)
                    .color(TEXT_DIM),
                );
            });
        }
        ActionDraft::Raw { fn_id_text, data_text } => {
            ui.horizontal(|ui| {
                ui.label("fnId:");
                ui.add_sized([64.0, 20.0], egui::TextEdit::singleline(fn_id_text));
                ui.label("data bytes (hex, ≤ 5):");
                ui.add_sized([200.0, 20.0], egui::TextEdit::singleline(data_text));
            });
            ui.label(
                RichText::new(
                    "accepts 0x1F / 1F / 31; data as AA BB, AABB or 0x0A 0x0B — empty data is \
                     valid. Escape hatch for the unresolved catalog entries (fnId 8 Lighting, \
                     fnId 22 Perfect180) and anything not yet modeled",
                )
                .size(11.0)
                .color(TEXT_DIM),
            );
        }
    }
}

/// Searchable keyboard-page key list (fnId 2 Key / fnId 13 TurboKey target).
/// Consumer-page codes are excluded — fnId 10 Media carries those, and the
/// KeyCode fnData slot is a single keyboard-page usage byte.
fn key_search_ui(key_filter: &mut String, ui: &mut Ui, key: &mut KeyCode) {
    ui.add_sized(
        [ui.available_width(), 20.0],
        egui::TextEdit::singleline(key_filter).hint_text("search keys…"),
    );
    let filter = key_filter.clone();
    egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
        for code in mappings::filtered_keys(&filter) {
            if keys::is_consumer(code) {
                continue;
            }
            let selected = *key == code;
            if widgets::list_row(ui, selected, &keys::key_display_name(code)).clicked() {
                *key = code;
            }
        }
    });
}

fn emulated_button_text(id: u8) -> String {
    emulate_button_name(id)
        .map(str::to_string)
        .unwrap_or_else(|| format!("id {id}"))
}

// ---------------------------------------------------------------------------
// Region lighting
// ---------------------------------------------------------------------------

pub(crate) fn regions_card(
    app: &mut RustSynapseApp,
    ui: &mut Ui,
    id: &DeviceId,
    device: &Option<Device>,
    st: &mut crate::ondevice::OnDeviceUi,
) {
    card(ui, |ui| {
        widgets::card_header(ui, "Region lighting", "Per-region Chroma effects (generic 0x0F model, REA §6.4)", |ui| {
            {
                if widgets::btn_small(ui, Btn::Secondary, "Refresh regions").clicked() {
                    st.regions_loading = true;
                    st.regions_error = None;
                    if let Some(dev) = device {
                        bg_worker::spawn_ondevice_regions(app.bg_tx(), dev.clone());
                    }
                }
                if st.regions_loading {
                    widgets::spinner(ui);
                }
            }
        });

        // Region selector: aggregate 0 always + queried ids.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            widgets::field_label(ui, "Region");
            let mut ids = vec![0u8];
            if let Some(v) = &st.regions {
                for rid in v {
                    if !ids.contains(rid) {
                        ids.push(*rid);
                    }
                }
            }
            for rid in ids {
                let sel = st.region.region_id == rid;
                if widgets::pill(ui, sel, &format!("{rid} · {}", region_name(rid))).clicked() {
                    st.region.region_id = rid;
                }
            }
            ui.add_space(6.0);
            widgets::field_label(ui, "manual id");
            ui.add(egui::DragValue::new(&mut st.region.region_id).range(0..=255));
        });
        if let Some(e) = &st.regions_error {
            ui.label(RichText::new(format!("region list failed: {e} — manual ids still allowed")).size(11.5).color(WARN));
        }

        ui.horizontal_wrapped(|ui| {
            ui.label("Effect:");
            egui::ComboBox::from_id_salt("ondevice_region_effect")
                .selected_text(st.region.kind.name())
                .show_ui(ui, |ui| {
                    for k in RegionKind::ALL {
                        ui.selectable_value(&mut st.region.kind, k, k.name());
                    }
                });

            ui.label("profileId:");
            ui.add(egui::DragValue::new(&mut st.region.profile_id).range(0..=255))
                .on_hover_text(
                    "profileId in the 0x0F/0x02 packet — Synapse's own Trinity startup frame \
                     uses 1; the verified 3-zone static frame uses profile 0 / region 0",
                );

            // Effect parameters.
            let kind = st.region.kind;
            let mut color = st.region.color;
            match kind {
                RegionKind::None | RegionKind::BreathRandom | RegionKind::Spectrum => {}
                RegionKind::Static | RegionKind::BreathSingle | RegionKind::Reactive => {
                    if ui.color_edit_button_srgb(&mut color).changed() {
                        st.region.color = color;
                    }
                }
                RegionKind::BreathDual => {
                    if ui.color_edit_button_srgb(&mut color).changed() {
                        st.region.color = color;
                    }
                    let mut c2 = st.region.color2;
                    if ui.color_edit_button_srgb(&mut c2).changed() {
                        st.region.color2 = c2;
                    }
                }
                RegionKind::Wave => {
                    egui::ComboBox::from_id_salt("region_wave_dir")
                        .selected_text(format!("direction {}", st.region.wave_dir))
                        .show_ui(ui, |ui| {
                            for d in [1u8, 2] {
                                ui.selectable_value(&mut st.region.wave_dir, d, format!("direction {d}"));
                            }
                        });
                }
            }
            if kind == RegionKind::Reactive {
                ui.label("speed:");
                ui.add(egui::Slider::new(&mut st.region.reactive_speed, 1..=4));
            }
        });

        // Verified 3-zone static frame companion (profile 0 / region 0 only).
        let frame_route = st.region.kind == RegionKind::Static
            && st.region.profile_id == 0
            && st.region.region_id == 0;
        if frame_route {
            ui.label(
                RichText::new(
                    "Static at profile 0 / region 0 also pushes the VERIFIED 3-zone frame packet \
                     (0x0F/0x03, docs §12.4):",
                )
                .size(11.5)
                .color(ACCENT_DIM),
            );
            ui.horizontal(|ui| {
                for (i, (name, c)) in [("Scroll", st.zone_colors[0]), ("Logo", st.zone_colors[1]), ("Side", st.zone_colors[2])]
                    .into_iter()
                    .enumerate()
                {
                    ui.label(name);
                    let mut c = c;
                    if ui.color_edit_button_srgb(&mut c).changed() {
                        st.zone_colors[i] = c;
                    }
                }
            });
        }

        // Diff chip + Apply.
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if let Some(applied) = &st.region_applied {
                if st.region.differs_from(applied) {
                    widgets::chip(ui, Chip::Warn, "Changed — Apply to send");
                } else {
                    widgets::chip(ui, Chip::Ok, &format!("Matches last apply ({})", region_effect_name(&applied.2)));
                }
            } else {
                widgets::chip(ui, Chip::Muted, "Not applied this session");
            }
            ui.add_space(8.0);
            spinner_or(ui, st.region_running, |ui| {
                let effect = st.region.to_effect();
                if widgets::btn(ui, Btn::Primary, "Apply effect").clicked() {
                    st.region_running = true;
                    let frame_rgb = frame_route.then(|| {
                        let mut v = [0u8; 9];
                        for (i, c) in st.zone_colors.iter().enumerate() {
                            v[i * 3..i * 3 + 3].copy_from_slice(c);
                        }
                        v
                    });
                    if let Some(dev) = device {
                        bg_worker::spawn_ondevice_region_apply(
                            app.bg_tx(),
                            dev.clone(),
                            st.region.profile_id,
                            st.region.region_id,
                            effect,
                            frame_rgb,
                        );
                    }
                    app.log_line(format!(
                        "{}: applying region effect {} (profile {}, region {}{})",
                        app.device_name(id),
                        region_effect_name(&effect),
                        st.region.profile_id,
                        st.region.region_id,
                        if frame_rgb.is_some() { ", + 3-zone frame" } else { "" }
                    ));
                }
            });
        });

        ui.label(
            RichText::new(
                "Effect SETs go through the generic region model — unverified effect ids on this \
                 firmware await live confirmation (docs §12.3); failures land in the activity log.",
            )
            .size(11.0)
            .color(TEXT_DIM),
        );
    });
}

// ---------------------------------------------------------------------------
// Device macro storage
// ---------------------------------------------------------------------------

pub(crate) fn macro_storage_card(
    app: &mut RustSynapseApp,
    ui: &mut Ui,
    _id: &DeviceId,
    device: &Option<Device>,
    st: &mut crate::ondevice::OnDeviceUi,
) {
    card(ui, |ui| {
        widgets::card_header(ui, "Device macro storage", "On-board macro engine (class 0x06)", |ui| {
            {
                if widgets::btn_small(ui, Btn::Secondary, "Refresh").clicked() {
                    st.macros_loading = true;
                    st.macro_error = None;
                    if let Some(dev) = device {
                        bg_worker::spawn_ondevice_macro_storage(app.bg_tx(), dev.clone());
                    }
                }
                if st.macros_loading {
                    widgets::spinner(ui);
                }
            }
        });

        if let Some(info) = &st.macro_storage {
            egui::Grid::new("macro_storage_grid")
                .num_columns(2)
                .spacing([18.0, 6.0])
                .show(ui, |ui| {
                    widgets::kv(ui, "Max macro id", widgets::mono(info.max_id.to_string()).color(TEXT_STRONG));
                    widgets::kv(ui, "Max memory", widgets::mono(mem_label(info.max_memory)).color(TEXT_STRONG));
                    widgets::kv(ui, "Available", widgets::mono(mem_label(info.available_memory)).color(ACCENT));
                    widgets::kv(ui, "Recyclable", widgets::mono(mem_label(info.recyclable_memory)).color(TEXT_STRONG));
                });
        } else if !st.macros_loading {
            if let Some(e) = &st.macro_error {
                ui.label(RichText::new(e).size(12.0).color(DANGER));
            } else {
                ui.label(
                    RichText::new("not queried yet — press Refresh")
                        .size(12.0)
                        .color(TEXT_DIM),
                );
            }
        }
        if let Some(e) = &st.macro_error {
            if st.macro_storage.is_some() {
                ui.label(RichText::new(e).size(11.0).color(TEXT_DIM));
            }
        }

        ui.label(
            RichText::new(
                "Info only in this wave — creating/writing device macros lands when the \
                 macro-link fnIds are captured (the button remap grid already accepts a macro \
                 id as raw fnData once known).",
            )
            .size(11.0)
            .color(TEXT_DIM),
        );
    });
}
