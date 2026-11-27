//! Unified Profiles page:
//! 1. Device selector chips at top (Razer devices only)
//! 2. Unified single left list: ON-BOARD MEMORY slots (with hardware color dot
//!    + SD-card icon + real UTF-8 ProfileNameStructure names) and ON THIS COMPUTER
//!    profiles (with PC icon).
//! 3. Unified right inspector/editor: inspect/rename/activate/reset/delete/copy
//!    on-board slots, or edit PC profile mappings & DPI stages.

use egui::{Align2, CursorIcon, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use rsyn_core::{ButtonLayer, ConfigStore, Device, DeviceAction, DeviceKind, Profile, Rgb};

use crate::app::{Page, RustSynapseApp, display_profile_name, sanitize_ascii, sanitize_profile_name};
use crate::bg_worker::{self, DeviceProfileOp};
use crate::mappings;
use crate::ondevice::{self, ActiveProfileSource, Arm, slot_indicator_color};
use crate::theme::*;
use crate::ui::assign_dialog::{AssignDest, AssignDialog};
use crate::ui::assignments::{RowAction, rule_row};
use crate::ui::icons;
use crate::ui::mouse_page;
use crate::ui::widgets::{self, Btn, Chip, empty_state, notice};

#[derive(Clone, PartialEq, Eq)]
pub enum Selection {
    OnDevice(u8),
    Pc(String),
}

#[derive(Default)]
pub struct ProfilesUi {
    pub selected_pid: Option<u16>,
    pub selection: Option<Selection>,
    pub list: Vec<Profile>,
    pub editing: Option<Profile>,
    pub editing_original_name: Option<String>,
    pub dirty: bool,
    pub dpi_text: String,
    pub fs_error: Option<String>,
}

impl ProfilesUi {
    pub fn reload(&mut self, store: &ConfigStore, pid: u16) {
        self.list = store.profiles(pid);
    }
}

pub fn show(app: &mut RustSynapseApp, ui: &mut Ui) {
    widgets::page_header(
        ui,
        "Profiles",
        "Unified on-board memory slots and PC profiles for each Razer device",
        |_| {},
    );

    let razer: Vec<Device> = app.razer_devices().into_iter().cloned().collect();
    if razer.is_empty() {
        empty_state(
            ui,
            "No Razer devices connected",
            "Connect a Razer mouse, keyboard, or headset to manage its profiles.",
        );
        return;
    }

    if app.profiles_ui.selected_pid.is_none() {
        app.profiles_ui.selected_pid = Some(razer[0].pid);
    }

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        for d in &razer {
            let selected = app.profiles_ui.selected_pid == Some(d.pid);
            let clean = sanitize_ascii(&d.name);
            let prof = app.active_profile_label(d);
            let is_obm = app.active_profile_is_ondevice(d);
            if device_selector_chip(ui, selected, &clean, &prof, is_obm).clicked() {
                app.profiles_ui.selected_pid = Some(d.pid);
                app.profiles_ui.selection = None;
                app.profiles_ui.editing = None;
                app.profiles_ui.dirty = false;
                if let Ok(store) = ConfigStore::load_default() {
                    app.profiles_ui.reload(&store, d.pid);
                }
            }
        }
    });
    ui.add_space(14.0);

    let Some(pid) = app.profiles_ui.selected_pid else { return };
    let selected_device = razer.iter().find(|d| d.pid == pid).cloned();

    let store = match ConfigStore::load_default() {
        Ok(s) => s,
        Err(e) => {
            notice(ui, DANGER, &format!("PC profile store unavailable: {e}"));
            return;
        }
    };

    if app.profiles_ui.list.is_empty() && app.profiles_ui.editing.is_none() {
        app.profiles_ui.reload(&store, pid);
    }

    // Seed default selection once for this device (prefer active source)
    if app.profiles_ui.selection.is_none() {
        if let Some(dev) = &selected_device {
            let st = app.ondevice_ui(&dev.id);
            match &st.active_source {
                Some(ActiveProfileSource::OnDevice(id)) => {
                    app.profiles_ui.selection = Some(Selection::OnDevice(*id));
                }
                Some(ActiveProfileSource::Pc(name)) => {
                    app.profiles_ui.selection = Some(Selection::Pc(name.clone()));
                    if let Some(p) = app.profiles_ui.list.iter().find(|p| &p.name == name).cloned() {
                        app.profiles_ui.editing = Some(p);
                        app.profiles_ui.editing_original_name = Some(name.clone());
                        sync_dpi_text(app);
                    }
                }
                None => {
                    if let Some(id) = st.profiles.as_ref().and_then(|s| s.active) {
                        app.profiles_ui.selection = Some(Selection::OnDevice(id));
                    } else if let Some(p) = app.profiles_ui.list.first().cloned() {
                        app.profiles_ui.selection = Some(Selection::Pc(p.name.clone()));
                        app.profiles_ui.editing_original_name = Some(p.name.clone());
                        app.profiles_ui.editing = Some(p);
                        sync_dpi_text(app);
                    }
                }
            }
        }
    }

    if let Some(e) = &app.profiles_ui.fs_error {
        notice(ui, DANGER, &format!("Filesystem error: {e}"));
    }

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        widgets::two_columns(
            ui,
            app,
            0.36,
            18.0,
            |app, ui| unified_profile_list(app, ui, &store, pid, selected_device.as_ref()),
            |app, ui| match app.profiles_ui.selection.clone() {
                Some(Selection::OnDevice(slot_id)) => {
                    if let Some(dev) = &selected_device {
                        ondevice_slot_inspector(app, ui, &store, dev, slot_id);
                    } else {
                        empty_state(ui, "Device not connected", "Select a connected Razer device above.");
                    }
                }
                _ => {
                    let active_name = store.active_profile(pid);
                    editor(app, ui, &store, pid, &active_name);
                }
            },
        );
    });
}

fn device_selector_chip(
    ui: &mut Ui,
    selected: bool,
    name: &str,
    profile: &str,
    is_obm: bool,
) -> egui::Response {
    let w = (ui.painter().layout_no_wrap(name.to_string(), font_semibold(12.5), TEXT).size().x + 34.0).max(176.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 46.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let hov = resp.hovered();
        let fill = if selected {
            BG_RAISED
        } else if hov {
            BG_CARD_HOVER
        } else {
            BG_DEEP
        };
        let stroke = if selected {
            ACCENT
        } else if hov {
            STROKE_STRONG
        } else {
            STROKE
        };
        p.rect(rect, R_CARD, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
        p.text(
            pos2(rect.left() + 12.0, rect.top() + 15.0),
            Align2::LEFT_CENTER,
            name,
            font_semibold(12.5),
            if selected || hov { TEXT_STRONG } else { TEXT },
        );
        let prof_col = if selected { ACCENT } else { TEXT_DIM };
        let tx = if is_obm {
            let ir = egui::Rect::from_center_size(pos2(rect.left() + 18.0, rect.top() + 32.0), vec2(11.0, 11.0));
            icons::sd_card_icon(p, ir, prof_col);
            rect.left() + 28.0
        } else {
            rect.left() + 12.0
        };
        let prof_el = crate::ui::sidebar::elide(ui, profile, font_body(11.0), rect.right() - tx - 10.0);
        p.text(
            pos2(tx, rect.top() + 32.0),
            Align2::LEFT_CENTER,
            prof_el,
            font_body(11.0),
            prof_col,
        );
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn unified_profile_list(
    app: &mut RustSynapseApp,
    ui: &mut Ui,
    store: &ConfigStore,
    pid: u16,
    device: Option<&Device>,
) {
    let supports_hw = device
        .and_then(|d| app.probe_of(&d.id))
        .and_then(|p| p.caps)
        .map(|c| c.remap_on_device)
        .unwrap_or(false);

    let pc_active_name = store.active_profile(pid);
    let profiles = app.profiles_ui.list.clone();

    widgets::card(ui, |ui| {
        // ---- ON-BOARD MEMORY section ----
        if let Some(dev) = device {
            if supports_hw {
                let mut st = app.ondevice_ui(&dev.id);
                if !st.profiles_queried && !st.profiles_loading {
                    st.profiles_loading = true;
                    bg_worker::spawn_ondevice_profiles(app.bg_tx(), dev.clone());
                }

                widgets::card_header(
                    ui,
                    "Profiles",
                    "On-board slots (SD icon) & PC profiles",
                    |ui| {
                        if st.profiles_loading || st.profile_op_running {
                            widgets::spinner(ui);
                        }
                        if widgets::btn_small(ui, Btn::Secondary, "Refresh").clicked() {
                            st.profiles_loading = true;
                            st.profiles_error = None;
                            bg_worker::spawn_ondevice_profiles(app.bg_tx(), dev.clone());
                        }
                    },
                );

                ui.label(
                    RichText::new("ON-BOARD MEMORY")
                        .font(font_semibold(10.5))
                        .extra_letter_spacing(0.9)
                        .color(TEXT_MUTED),
                );
                ui.add_space(4.0);

                if let Some(snap) = st.profiles.clone() {
                    let is_obm_effective = app.active_profile_is_ondevice(dev);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for &slot_id in &snap.ids {
                        let slot_name = display_profile_name(
                            slot_id,
                            snap.names.get(&slot_id).map(String::as_str),
                        );
                        let is_hw_active = snap.active == Some(slot_id);
                        let is_effective_active = is_obm_effective && is_hw_active;
                        let is_selected = app.profiles_ui.selection == Some(Selection::OnDevice(slot_id));

                        if ondevice_row(ui, slot_id, &slot_name, is_effective_active, is_hw_active, is_selected).clicked() {
                            app.profiles_ui.selection = Some(Selection::OnDevice(slot_id));
                            st.profile_error = None;
                            st.armed = None;
                        }
                    }

                    if snap.ids.len() < 5 {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let mut cid = st.create_id.clamp(2, 5);
                            ui.label(RichText::new("New slot #").size(11.5).color(TEXT_DIM));
                            ui.add(egui::DragValue::new(&mut cid).range(2..=5));
                            st.create_id = cid;
                            if widgets::button_ex(ui, !st.profile_op_running, Btn::Secondary, "+ New on-board slot", true).clicked() {
                                st.profile_op_running = true;
                                st.profile_error = None;
                                bg_worker::spawn_ondevice_profile_op(
                                    app.bg_tx(),
                                    dev.clone(),
                                    DeviceProfileOp::Create(cid),
                                );
                            }
                        });
                    }
                } else if let Some(e) = &st.profiles_error {
                    notice(ui, WARN, &format!("Could not read on-board slots: {e}"));
                } else {
                    ui.horizontal(|ui| {
                        widgets::spinner(ui);
                        ui.label(widgets::dim("Reading on-board slots..."));
                    });
                }
                app.set_ondevice_ui(&dev.id, st);

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);
            } else {
                widgets::card_header(ui, "Profiles", "Saved profiles on this PC", |_| {});
            }
        }

        // ---- ON THIS COMPUTER section ----
        ui.label(
            RichText::new("ON THIS COMPUTER")
                .font(font_semibold(10.5))
                .extra_letter_spacing(0.9)
                .color(TEXT_MUTED),
        );
        ui.add_space(4.0);

        let mut load: Option<Profile> = None;
        let mut activate_name: Option<String> = None;
        let mut deactivate_now = false;
        let mut dup_profile: Option<Profile> = None;
        let mut delete_name: Option<String> = None;

        ui.spacing_mut().item_spacing.y = 4.0;
        for p in &profiles {
            let is_active = pc_active_name.as_deref() == Some(p.name.as_str());
            let is_open = matches!(&app.profiles_ui.selection, Some(Selection::Pc(n)) if n == &p.name)
                && app.profiles_ui.editing.as_ref().map(|e| e.name == p.name).unwrap_or(false);
            match profile_row(ui, p, is_active, is_open) {
                PcRowAction::Select => load = Some(p.clone()),
                PcRowAction::Activate => activate_name = Some(p.name.clone()),
                PcRowAction::Deactivate => deactivate_now = true,
                PcRowAction::Duplicate => dup_profile = Some(p.clone()),
                PcRowAction::Delete => delete_name = Some(p.name.clone()),
                PcRowAction::None => {}
            }
        }
        if profiles.is_empty() {
            ui.label(widgets::dim("No saved PC profiles yet."));
        }

        if let Some(name) = activate_name {
            app.select_pc_profile(pid, &name);
            app.profiles_ui.reload(store, pid);
        }
        if deactivate_now {
            clear_active_file(&pid);
            app.push_profile_to_engine(pid, Vec::new(), Vec::new());
            if let Some(dev) = device {
                let mut st = app.ondevice_ui(&dev.id);
                st.active_source = st.profiles.as_ref().and_then(|s| s.active).map(ActiveProfileSource::OnDevice);
                app.set_ondevice_ui(&dev.id, st);
            }
            app.log_line("Switched back to on-board hardware profile");
            app.profiles_ui.reload(store, pid);
        }
        if let Some(sel) = dup_profile {
            let mut dup = sel.clone();
            dup.name = unique_name(&profiles, &format!("{} copy", sel.name));
            app.profiles_ui.selection = Some(Selection::Pc(dup.name.clone()));
            app.profiles_ui.editing = Some(dup);
            app.profiles_ui.editing_original_name = None;
            app.profiles_ui.dirty = true;
            sync_dpi_text(app);
        }
        if let Some(name) = delete_name {
            match delete_profile(&pid, &name) {
                Ok(()) => {
                    app.log_line(format!("deleted PC profile '{name}'"));
                    if pc_active_name.as_deref() == Some(name.as_str()) {
                        clear_active_file(&pid);
                    }
                    if app.profiles_ui.editing.as_ref().map(|e| e.name.as_str()) == Some(name.as_str()) {
                        app.profiles_ui.editing = None;
                        app.profiles_ui.selection = None;
                        app.profiles_ui.dirty = false;
                    }
                    app.profiles_ui.reload(store, pid);
                }
                Err(e) => app.profiles_ui.fs_error = Some(e.to_string()),
            }
        }

        ui.add_space(10.0);
        if widgets::btn_small(ui, Btn::Secondary, "+ New PC profile").clicked() {
            let base = unique_name(&profiles, "New profile");
            app.profiles_ui.selection = Some(Selection::Pc(base.clone()));
            app.profiles_ui.editing = Some(Profile {
                name: base,
                mappings: Vec::new(),
                dpi_stages: vec![800, 1600, 3200],
                active_dpi_stage: 1,
                lighting: None,
            });
            app.profiles_ui.editing_original_name = None;
            app.profiles_ui.dirty = true;
            sync_dpi_text(app);
        }

        if let Some(p) = load {
            app.profiles_ui.selection = Some(Selection::Pc(p.name.clone()));
            app.profiles_ui.editing_original_name = Some(p.name.clone());
            app.profiles_ui.editing = Some(p);
            app.profiles_ui.dirty = false;
            sync_dpi_text(app);
        }
    });
}

fn ondevice_row(
    ui: &mut Ui,
    slot_id: u8,
    name: &str,
    effective_active: bool,
    hw_active: bool,
    selected: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let fill = if selected {
            BG_RAISED_HI
        } else if resp.hovered() {
            BG_CARD_HOVER
        } else {
            BG_APP
        };
        p.rect(rect, R_CONTROL, fill, Stroke::new(1.0, if selected { ACCENT } else { STROKE }), StrokeKind::Inside);
        if selected {
            p.rect_filled(egui::Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 0.0, ACCENT);
        }

        let dot_c = slot_indicator_color(slot_id);
        p.circle_filled(pos2(rect.left() + 14.0, rect.center().y), 4.0, dot_c);
        let ir = egui::Rect::from_center_size(pos2(rect.left() + 28.0, rect.center().y), vec2(12.0, 12.0));
        icons::sd_card_icon(p, ir, if effective_active || selected { ACCENT } else { TEXT_DIM });

        let text_el = crate::ui::sidebar::elide(ui, name, font_semibold(13.0), rect.width() - 120.0);
        p.text(
            pos2(rect.left() + 40.0, rect.top() + 15.0),
            Align2::LEFT_CENTER,
            text_el,
            font_semibold(13.0),
            if selected || effective_active { TEXT_STRONG } else { TEXT },
        );
        p.text(
            pos2(rect.left() + 40.0, rect.top() + 31.0),
            Align2::LEFT_CENTER,
            format!("On-board Slot #{slot_id}"),
            font_body(11.0),
            TEXT_DIM,
        );

        if effective_active {
            let r = egui::Rect::from_min_size(pos2(rect.right() - 68.0, rect.center().y - 10.0), vec2(56.0, 20.0));
            p.rect(r, R_PILL, BG_DEEP, Stroke::new(1.0, STROKE_CONTROL), StrokeKind::Inside);
            p.circle_filled(pos2(r.left() + 9.0, r.center().y), 2.0, ACCENT);
            p.text(pos2(r.left() + 15.0, r.center().y), Align2::LEFT_CENTER, "Active", font_semibold(10.5), TEXT);
        } else if hw_active {
            let r = egui::Rect::from_min_size(pos2(rect.right() - 50.0, rect.center().y - 10.0), vec2(38.0, 20.0));
            p.rect(r, R_PILL, BG_DEEP, Stroke::new(1.0, STROKE), StrokeKind::Inside);
            p.text(r.center(), Align2::CENTER_CENTER, "HW", font_semibold(10.0), TEXT_DIM);
        }
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn ondevice_slot_inspector(
    app: &mut RustSynapseApp,
    ui: &mut Ui,
    store: &ConfigStore,
    dev: &Device,
    slot_id: u8,
) {
    let mut st = app.ondevice_ui(&dev.id);
    let Some(snap) = st.profiles.clone() else {
        notice(ui, TEXT_DIM, "Loading on-board profile data...");
        return;
    };
    let raw_name = snap.names.get(&slot_id).map(String::as_str);
    let shown_name = display_profile_name(slot_id, raw_name);
    let is_hw_active = snap.active == Some(slot_id);
    let is_effective = app.active_profile_is_ondevice(dev) && is_hw_active;
    let op_running = st.profile_op_running;
    let dot_c = slot_indicator_color(slot_id);

    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            let (dr, _) = ui.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
            ui.painter().circle_filled(dr.center(), 4.5, dot_c);
            let (ir, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            icons::sd_card_icon(ui.painter(), ir, ACCENT);
            ui.label(RichText::new(&shown_name).font(font_heading(18.0)).color(TEXT_STRONG));
            widgets::chip_mono(ui, Chip::Muted, &format!("Slot #{slot_id}"));
            if is_effective {
                active_pill(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !is_effective {
                    if widgets::btn_enabled(ui, !op_running, Btn::Primary, "Set as active").clicked() {
                        app.set_ondevice_ui(&dev.id, st.clone());
                        app.select_ondevice_profile(dev, slot_id);
                        return;
                    }
                }
                if widgets::btn_small(ui, Btn::Secondary, "Open Customize →").clicked() {
                    app.set_ondevice_ui(&dev.id, st.clone());
                    app.select_ondevice_profile(dev, slot_id);
                    app.navigate_to(Page::Device(dev.id.clone()));
                    return;
                }
            });
        });
        ui.add_space(8.0);

        if slot_id == 1 {
            notice(
                ui,
                TEXT_DIM,
                "Slot #1 is the permanent Default slot (firmware locks slot #1 against rename and delete; remaps and Reset to defaults work normally).",
            );
        } else {
            ui.horizontal(|ui| {
                widgets::field_label(ui, "Slot name");
                let mut nm = st.rename_drafts.get(&slot_id).cloned().unwrap_or_default();
                if ui
                    .add_sized([220.0, 26.0], egui::TextEdit::singleline(&mut nm).hint_text(format!("Slot {slot_id}")))
                    .changed()
                {
                    st.rename_drafts.insert(slot_id, nm.clone());
                }
                if widgets::btn_enabled(ui, !op_running, Btn::Secondary, "Rename on device").clicked() {
                    let clean = sanitize_profile_name(&nm);
                    if clean.is_empty() {
                        st.profile_error = Some("Enter a profile name before renaming.".into());
                    } else if clean.len() > 64 {
                        st.profile_error = Some("On-board profile name must be 64 UTF-8 bytes or less.".into());
                    } else {
                        st.profile_op_running = true;
                        st.profile_error = None;
                        bg_worker::spawn_ondevice_profile_op(
                            app.bg_tx(),
                            dev.clone(),
                            DeviceProfileOp::Rename(slot_id, clean),
                        );
                    }
                }
            });
            if snap.color_supported {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    widgets::field_label(ui, "Slot LED");
                    let mut c = st.color_drafts.get(&slot_id).copied().unwrap_or([0x44, 0xD6, 0x2C]);
                    if ui.color_edit_button_srgb(&mut c).changed() {
                        st.color_drafts.insert(slot_id, c);
                    }
                    if widgets::btn_enabled(ui, !op_running, Btn::Secondary, "Set color").clicked() {
                        st.profile_op_running = true;
                        bg_worker::spawn_ondevice_profile_op(
                            app.bg_tx(),
                            dev.clone(),
                            DeviceProfileOp::Color(slot_id, Rgb { r: c[0], g: c[1], b: c[2] }),
                        );
                    }
                });
            }
        }

        if let Some(err) = &st.profile_error {
            ui.add_space(4.0);
            ui.label(RichText::new(err).size(12.0).color(DANGER));
        }

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);

        // Stored Remaps summary on this slot (if currently loaded from hardware)
        widgets::section_label(ui, "Stored remaps on this slot");
        ui.add_space(4.0);
        let lc = ButtonLayer::Normal.code();
        let mut copy_rules: Vec<rsyn_core::MappingRule> = Vec::new();
        if !is_hw_active {
            ui.label(widgets::dim("Activate this slot (or open Customize) to inspect its stored remaps."));
        } else if dev.kind == DeviceKind::Keyboard {
            let mut rows = Vec::new();
            for ((l, fw_id), act) in &st.keys_written {
                if *l != lc {
                    continue;
                }
                if let Some(kc) = rsyn_core::keys::razer_fw_id_to_key(*fw_id) {
                    if !ondevice::is_default_keyboard_action(*fw_id, lc, act) {
                        rows.push((kc, act));
                        if let DeviceAction::KeyCode { key, .. } = act {
                            copy_rules.push(rsyn_core::MappingRule {
                                trigger: rsyn_core::Trigger::Key { code: kc },
                                action: rsyn_core::Action::Key { code: *key },
                            });
                        }
                    }
                }
            }
            if st.keys_reading {
                widgets::spinner(ui);
            } else if rows.is_empty() {
                ui.label(widgets::dim("No custom key remaps found on Normal layer."));
            } else {
                for (kc, act) in rows {
                    ui.horizontal(|ui| {
                        widgets::chip_mono(ui, Chip::Ok, &rsyn_core::keys::key_display_name(kc));
                        ui.label(RichText::new("->").color(TEXT_MUTED));
                        ui.label(RichText::new(ondevice::action_label(act)).color(ACCENT));
                    });
                }
            }
        } else {
            let mut count = 0usize;
            for ((l, btn_id), act) in &st.written {
                if *l == lc && !mouse_page::is_default_mouse_action(*btn_id, lc, act) {
                    count += 1;
                    ui.horizontal(|ui| {
                        widgets::chip_mono(ui, Chip::Ok, &mouse_page::button_display_name(*btn_id));
                        ui.label(RichText::new("->").color(TEXT_MUTED));
                        ui.label(RichText::new(ondevice::action_label(act)).color(ACCENT));
                    });
                }
            }
            if st.buttons_reading {
                widgets::spinner(ui);
            } else if count == 0 {
                ui.label(widgets::dim("No custom button remaps loaded on Normal layer."));
            }
        }

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if !copy_rules.is_empty() || dev.kind == DeviceKind::Mouse {
                if widgets::btn_small(ui, Btn::Secondary, "Copy to new PC profile").clicked() {
                    let base = unique_name(&app.profiles_ui.list, &format!("{shown_name} (PC)"));
                    let prof = Profile {
                        name: base.clone(),
                        mappings: copy_rules,
                        dpi_stages: vec![800, 1600, 3200],
                        active_dpi_stage: 1,
                        lighting: None,
                    };
                    if store.save_profile(dev.pid, &prof).is_ok() {
                        app.profiles_ui.reload(store, dev.pid);
                        app.profiles_ui.selection = Some(Selection::Pc(base));
                        app.profiles_ui.editing = Some(prof);
                        app.profiles_ui.dirty = false;
                        sync_dpi_text(app);
                    }
                }
            }
            if widgets::btn_enabled(ui, !op_running, Btn::Secondary, "Reset to defaults").clicked() {
                st.armed = Some(Arm::ResetProfile(slot_id));
            }
            if slot_id > 1 && !is_hw_active {
                if widgets::btn_enabled(ui, !op_running, Btn::Secondary, "Delete slot").clicked() {
                    st.armed = Some(Arm::DeleteProfile(slot_id));
                }
            }
        });

        if let Some(arm) = st.armed {
            let msg = match arm {
                Arm::ResetProfile(s) => format!("Reset on-board slot {s} to factory defaults?"),
                Arm::DeleteProfile(s) => format!("Delete on-board slot {s} from device memory?"),
                Arm::ActivateProfile(s) => format!("Activate on-board slot {s}?"),
            };
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(BG_APP)
                .corner_radius(R_CONTROL)
                .stroke(Stroke::new(1.0, WARN.gamma_multiply(0.7)))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(msg).size(12.5).color(WARN));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if widgets::btn_small(ui, Btn::Secondary, "Cancel").clicked() {
                                st.armed = None;
                            }
                            if widgets::btn_small(ui, Btn::Warn, "Confirm").clicked() {
                                st.armed = None;
                                st.profile_op_running = true;
                                match arm {
                                    Arm::ResetProfile(s) => bg_worker::spawn_ondevice_profile_op(app.bg_tx(), dev.clone(), DeviceProfileOp::Reset(s)),
                                    Arm::DeleteProfile(s) => bg_worker::spawn_ondevice_profile_op(app.bg_tx(), dev.clone(), DeviceProfileOp::Delete(s)),
                                    Arm::ActivateProfile(s) => bg_worker::spawn_ondevice_profile_op(app.bg_tx(), dev.clone(), DeviceProfileOp::Activate(s)),
                                }
                            }
                        });
                    });
                });
        }
    });

    app.set_ondevice_ui(&dev.id, st);
}

#[allow(dead_code)]
fn hardware_profiles_section(app: &mut RustSynapseApp, ui: &mut Ui, dev: &Device) {
    let probe = app.probe_of(&dev.id).cloned();
    let supports_hw = probe
        .as_ref()
        .and_then(|p| p.caps)
        .map(|c| c.remap_on_device)
        .unwrap_or(false);

    widgets::card(ui, |ui| {
        if !supports_hw {
            widgets::card_header(
                ui,
                "On-board profiles",
                &format!("{} — on-board memory", sanitize_ascii(&dev.name)),
                |_| {},
            );
            match &probe {
                None => {
                    ui.horizontal(|ui| {
                        widgets::spinner(ui);
                        ui.label(widgets::dim("Checking on-board profile support..."));
                    });
                }
                Some(p) if !p.opened => {
                    ui.label(widgets::dim(
                        "This device has no writable vendor channel on Windows — profiles are stored on this PC below.",
                    ));
                }
                Some(_) => {
                    ui.label(widgets::dim(
                        "This model does not store profile slots in on-board memory — profiles are managed on this PC below.",
                    ));
                }
            }
            return;
        }

        let mut st = app.ondevice_ui(&dev.id);
        if !st.profiles_queried && !st.profiles_loading {
            st.profiles_loading = true;
            bg_worker::spawn_ondevice_profiles(app.bg_tx(), dev.clone());
        }

        widgets::card_header(
            ui,
            "On-board profiles",
            "Stored in the mouse's on-board memory — active even without Rust Synapse running",
            |ui| {
                if widgets::btn_small(ui, Btn::Secondary, "Refresh from device").clicked() {
                    st.profiles_loading = true;
                    st.profiles_error = None;
                    bg_worker::spawn_ondevice_profiles(app.bg_tx(), dev.clone());
                }
                if st.profiles_loading {
                    widgets::spinner(ui);
                }
            },
        );

        let Some(snap) = st.profiles.clone() else {
            if let Some(e) = &st.profiles_error {
                notice(ui, WARN, &format!("Could not read on-board profiles: {e}"));
            } else {
                ui.horizontal(|ui| {
                    widgets::spinner(ui);
                    ui.label(widgets::dim("Reading on-board profile slots from device..."));
                });
            }
            app.set_ondevice_ui(&dev.id, st);
            return;
        };

        let op_running = st.profile_op_running;
        let mut arm_from_menu: Option<Arm> = None;
        let mut confirm_now: Option<Arm> = None;

        if snap.ids.is_empty() {
            ui.label(widgets::dim("No on-board profile slots reported by device."));
        } else {
            ui.spacing_mut().item_spacing.y = 6.0;
            for pid_slot in &snap.ids {
                let is_active = snap.active == Some(*pid_slot);
                let raw_name = snap.names.get(pid_slot).map(|s| s.as_str());
                let shown_name = display_profile_name(*pid_slot, raw_name);

                egui::Frame::new()
                    .fill(BG_APP)
                    .stroke(Stroke::new(1.0, STROKE))
                    .corner_radius(R_CONTROL)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            let mut c = st.color_drafts.get(pid_slot).copied().unwrap_or([0x44, 0xD6, 0x2C]);
                            if ui.color_edit_button_srgb(&mut c).changed() {
                                st.color_drafts.insert(*pid_slot, c);
                            }

                            ui.label(
                                RichText::new(&shown_name)
                                    .font(font_semibold(13.5))
                                    .color(if is_active { TEXT_STRONG } else { TEXT }),
                            );
                            widgets::chip_mono(ui, Chip::Muted, &format!("Slot {pid_slot}"));
                            if is_active {
                                active_pill(ui);
                            }

                            let mut nm = st.rename_drafts.get(pid_slot).cloned().unwrap_or_default();
                            if ui
                                .add_sized(
                                    [150.0, 26.0],
                                    egui::TextEdit::singleline(&mut nm)
                                        .hint_text(&format!("Profile {pid_slot}")),
                                )
                                .changed()
                            {
                                st.rename_drafts.insert(*pid_slot, nm.clone());
                            }

                            if widgets::button_ex(ui, !op_running, Btn::Secondary, "Rename", true).clicked() {
                                let nm_t = sanitize_ascii(&nm);
                                if nm_t.is_empty() {
                                    st.profile_error = Some("Enter a printable ASCII name before renaming.".into());
                                } else if nm_t.len() > 64 {
                                    st.profile_error = Some("On-board profile name must be 64 bytes or less.".into());
                                } else {
                                    st.profile_op_running = true;
                                    st.profile_error = None;
                                    bg_worker::spawn_ondevice_profile_op(
                                        app.bg_tx(),
                                        dev.clone(),
                                        DeviceProfileOp::Rename(*pid_slot, nm_t.clone()),
                                    );
                                    app.log_line(format!(
                                        "{}: renaming on-board profile slot {pid_slot} to '{nm_t}'",
                                        dev.name
                                    ));
                                }
                            }

                            if widgets::button_ex(ui, !op_running, Btn::Secondary, "Set color", true).clicked() {
                                st.profile_op_running = true;
                                st.profile_error = None;
                                bg_worker::spawn_ondevice_profile_op(
                                    app.bg_tx(),
                                    dev.clone(),
                                    DeviceProfileOp::Color(*pid_slot, Rgb { r: c[0], g: c[1], b: c[2] }),
                                );
                            }

                            if !is_active {
                                if widgets::button_ex(ui, !op_running, Btn::Secondary, "Activate", true).clicked() {
                                    st.profile_op_running = true;
                                    st.profile_error = None;
                                    bg_worker::spawn_ondevice_profile_op(
                                        app.bg_tx(),
                                        dev.clone(),
                                        DeviceProfileOp::Activate(*pid_slot),
                                    );
                                    app.log_line(format!("{}: activating on-board profile slot {pid_slot}", dev.name));
                                }
                            }

                            // Per-row "⋯" overflow menu (Reset / Delete) — no red outlines everywhere
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let menu_id = ui.make_persistent_id(("hw_row_menu", *pid_slot));
                                let btn_resp = widgets::btn_small(ui, Btn::Ghost, "⋯")
                                    .on_hover_text("More slot actions (Reset / Delete)");
                                if btn_resp.clicked() {
                                    egui::Popup::toggle_id(ui.ctx(), menu_id);
                                }
                                egui::Popup::menu(&btn_resp)
                                    .id(menu_id)
                                    .show(|ui| {
                                        ui.set_min_width(140.0);
                                        if ui.add_enabled(!op_running, egui::Button::new("Reset to defaults")).clicked() {
                                            arm_from_menu = Some(Arm::ResetProfile(*pid_slot));
                                            ui.close();
                                        }
                                        let del_btn = ui
                                            .add_enabled(!op_running && !is_active, egui::Button::new(RichText::new("Delete slot").color(if is_active { TEXT_MUTED } else { DANGER })))
                                            .on_disabled_hover_text("Switch to another slot before deleting the active profile");
                                        if del_btn.clicked() {
                                            arm_from_menu = Some(Arm::DeleteProfile(*pid_slot));
                                            ui.close();
                                        }
                                    });
                            });
                        });
                    });
            }
        }

        if let Some(arm) = arm_from_menu {
            st.armed = Some(arm);
        }

        if let Some(arm) = st.armed {
            let msg = match arm {
                Arm::ResetProfile(slot) => format!("Reset on-board slot {slot} to factory defaults?"),
                Arm::DeleteProfile(slot) => format!("Delete on-board slot {slot} from mouse memory?"),
                Arm::ActivateProfile(slot) => format!("Activate on-board slot {slot}?"),
            };
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(BG_APP)
                .corner_radius(R_CONTROL)
                .stroke(Stroke::new(1.0, WARN.gamma_multiply(0.7)))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(msg).size(12.5).color(WARN));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if widgets::btn_small(ui, Btn::Secondary, "Cancel").clicked() {
                                st.armed = None;
                            }
                            if widgets::btn_small(ui, Btn::Warn, "Confirm").clicked() {
                                confirm_now = Some(arm);
                            }
                        });
                    });
                });
        }

        if let Some(arm) = confirm_now {
            st.armed = None;
            st.profile_op_running = true;
            st.profile_error = None;
            match arm {
                Arm::ActivateProfile(slot) => {
                    bg_worker::spawn_ondevice_profile_op(app.bg_tx(), dev.clone(), DeviceProfileOp::Activate(slot));
                }
                Arm::ResetProfile(slot) => {
                    bg_worker::spawn_ondevice_profile_op(app.bg_tx(), dev.clone(), DeviceProfileOp::Reset(slot));
                    app.log_line(format!("{}: resetting on-board profile slot {slot}", dev.name));
                }
                Arm::DeleteProfile(slot) => {
                    bg_worker::spawn_ondevice_profile_op(app.bg_tx(), dev.clone(), DeviceProfileOp::Delete(slot));
                    app.log_line(format!("{}: deleting on-board profile slot {slot}", dev.name));
                }
            }
        }

        if let Some(e) = &st.profile_error {
            ui.label(RichText::new(e).size(12.0).color(DANGER));
        }

        if !snap.errors.is_empty() {
            ui.add_space(6.0);
            notice(
                ui,
                WARN,
                "This mouse doesn't echo profile names/colors back — edits are write-only; set a name and it persists on the mouse.",
            );
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            widgets::field_label(ui, "Create on-board slot");
            let mut cid = st.create_id.clamp(1, 5);
            ui.add(egui::DragValue::new(&mut cid).range(1..=5));
            st.create_id = cid;
            if widgets::button_ex(ui, !op_running, Btn::Secondary, "Create on device", true).clicked() {
                st.profile_op_running = true;
                st.profile_error = None;
                bg_worker::spawn_ondevice_profile_op(app.bg_tx(), dev.clone(), DeviceProfileOp::Create(cid));
                app.log_line(format!("{}: creating on-board profile slot {cid}", dev.name));
            }
        });

        app.set_ondevice_ui(&dev.id, st);
    });
}

fn active_pill(ui: &mut Ui) {
    let galley = ui.painter().layout_no_wrap("Active".into(), font_semibold(10.5), TEXT_STRONG);
    let size = vec2(galley.size().x + 22.0, 20.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect(rect, R_PILL, BG_DEEP, Stroke::new(1.0, STROKE_CONTROL), StrokeKind::Inside);
        p.circle_filled(pos2(rect.left() + 9.0, rect.center().y), 2.0, ACCENT);
        p.galley_with_override_text_color(pos2(rect.left() + 15.0, rect.center().y - galley.size().y / 2.0), galley, TEXT);
    }
}

#[allow(dead_code)]
fn software_profiles_section(app: &mut RustSynapseApp, ui: &mut Ui, store: &ConfigStore, pid: u16) {
    if let Some(e) = &app.profiles_ui.fs_error {
        notice(ui, DANGER, &format!("Filesystem error: {e}"));
    }

    let active_name = store.active_profile(pid);
    let profiles = app.profiles_ui.list.clone();

    widgets::two_columns(
        ui,
        app,
        0.36,
        18.0,
        |app, ui| {
            widgets::card(ui, |ui| {
                let count_label = if profiles.len() == 1 {
                    "1 saved PC profile".to_string()
                } else {
                    format!("{} saved PC profiles", profiles.len())
                };
                widgets::card_header(
                    ui,
                    "PC profiles",
                    &count_label,
                    |_| {},
                );

                let mut load: Option<Profile> = None;
                let mut activate_name: Option<String> = None;
                let mut deactivate_now = false;
                let mut dup_profile: Option<Profile> = None;
                let mut delete_name: Option<String> = None;

                ui.spacing_mut().item_spacing.y = 4.0;
                for p in &profiles {
                    let is_active = active_name.as_deref() == Some(p.name.as_str());
                    let is_open = app.profiles_ui.editing.as_ref().map(|e| e.name == p.name).unwrap_or(false);
                    let row_act = profile_row(ui, p, is_active, is_open);
                    match row_act {
                        PcRowAction::Select => load = Some(p.clone()),
                        PcRowAction::Activate => activate_name = Some(p.name.clone()),
                        PcRowAction::Deactivate => deactivate_now = true,
                        PcRowAction::Duplicate => dup_profile = Some(p.clone()),
                        PcRowAction::Delete => delete_name = Some(p.name.clone()),
                        PcRowAction::None => {}
                    }
                }
                if profiles.is_empty() {
                    ui.label(RichText::new("No PC profiles yet").font(font_semibold(13.0)).color(TEXT));
                    ui.label(widgets::dim("Create a PC profile below to store remaps & DPI stages on this PC."));
                }

                if let Some(name) = activate_name {
                    if let Some(sel) = profiles.iter().find(|p| p.name == name) {
                        match store.set_active_profile(pid, &sel.name) {
                            Ok(()) => {
                                app.log_line(format!("'{}' is now active — pushing mappings to engine", sel.name));
                                app.push_profile_to_engine(pid, sel.mappings.clone(), sel.dpi_stages.clone());
                                app.profiles_ui.reload(store, pid);
                            }
                            Err(e) => app.profiles_ui.fs_error = Some(e.to_string()),
                        }
                    }
                }
                if deactivate_now {
                    clear_active_file(&pid);
                    app.log_line("Active PC profile cleared");
                    app.profiles_ui.reload(store, pid);
                }
                if let Some(sel) = dup_profile {
                    let mut dup = sel.clone();
                    dup.name = unique_name(&profiles, &format!("{} copy", sel.name));
                    app.profiles_ui.editing = Some(dup);
                    app.profiles_ui.editing_original_name = None;
                    app.profiles_ui.dirty = true;
                    sync_dpi_text(app);
                }
                if let Some(name) = delete_name {
                    match delete_profile(&pid, &name) {
                        Ok(()) => {
                            app.log_line(format!("deleted PC profile '{name}'"));
                            if active_name.as_deref() == Some(name.as_str()) {
                                clear_active_file(&pid);
                            }
                            if app.profiles_ui.editing.as_ref().map(|e| e.name.as_str()) == Some(name.as_str()) {
                                app.profiles_ui.editing = None;
                                app.profiles_ui.dirty = false;
                            }
                            app.profiles_ui.reload(store, pid);
                        }
                        Err(e) => app.profiles_ui.fs_error = Some(e.to_string()),
                    }
                }

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    if widgets::btn_small(ui, Btn::Secondary, "New").clicked() {
                        let base = unique_name(&profiles, "New profile");
                        app.profiles_ui.editing = Some(Profile {
                            name: base,
                            mappings: Vec::new(),
                            dpi_stages: vec![800, 1600, 3200],
                            active_dpi_stage: 1,
                            lighting: None,
                        });
                        app.profiles_ui.editing_original_name = None;
                        app.profiles_ui.dirty = true;
                        sync_dpi_text(app);
                    }
                    let selected = app.profiles_ui.editing.clone();
                    if let Some(sel) = &selected {
                        if widgets::btn_small(ui, Btn::Secondary, "Duplicate").clicked() {
                            let mut dup = sel.clone();
                            dup.name = unique_name(&profiles, &format!("{} copy", sel.name));
                            app.profiles_ui.editing = Some(dup);
                            app.profiles_ui.editing_original_name = None;
                            app.profiles_ui.dirty = true;
                            sync_dpi_text(app);
                        }
                        if active_name.as_deref() != Some(sel.name.as_str())
                            && widgets::btn_small(ui, Btn::Secondary, "Set active").clicked()
                        {
                            match store.set_active_profile(pid, &sel.name) {
                                Ok(()) => {
                                    app.log_line(format!(
                                        "'{}' is now active — pushing mappings to engine",
                                        sel.name
                                    ));
                                    app.push_profile_to_engine(pid, sel.mappings.clone(), sel.dpi_stages.clone());
                                    app.profiles_ui.reload(store, pid);
                                }
                                Err(e) => app.profiles_ui.fs_error = Some(e.to_string()),
                            }
                        }
                    }
                    if active_name.is_some() && widgets::btn_small(ui, Btn::Secondary, "Deactivate").clicked() {
                        clear_active_file(&pid);
                        app.log_line("Active PC profile cleared");
                        app.profiles_ui.reload(store, pid);
                    }
                });
                if let Some(p) = load {
                    app.profiles_ui.editing = Some(p);
                    app.profiles_ui.editing_original_name = app.profiles_ui.editing.as_ref().map(|e| e.name.clone());
                    app.profiles_ui.dirty = false;
                    sync_dpi_text(app);
                }
            });
        },
        |app, ui| editor(app, ui, store, pid, &active_name),
    );
}

enum PcRowAction {
    None,
    Select,
    Activate,
    Deactivate,
    Duplicate,
    Delete,
}

fn profile_row(ui: &mut Ui, p: &Profile, active: bool, open: bool) -> PcRowAction {
    let mut act = PcRowAction::None;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
    let painter = ui.painter();
    let fill = if open {
        BG_RAISED_HI
    } else if resp.hovered() {
        BG_CARD_HOVER
    } else {
        BG_APP
    };
    painter.rect(rect, R_CONTROL, fill, Stroke::new(1.0, if open { ACCENT } else { STROKE }), StrokeKind::Inside);
    if open {
        painter.rect_filled(egui::Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 0.0, ACCENT);
    }
    let name = crate::ui::sidebar::elide(ui, &p.name, font_semibold(13.5), rect.width() - 130.0);
    painter.text(pos2(rect.left() + 14.0, rect.top() + 15.0), Align2::LEFT_CENTER, name, font_semibold(13.5), if open || active { TEXT_STRONG } else { TEXT });
    painter.text(
        pos2(rect.left() + 14.0, rect.top() + 32.0),
        Align2::LEFT_CENTER,
        format!("{} mapping(s) · {} DPI stage(s)", p.mappings.len(), p.dpi_stages.len()),
        font_body(11.5),
        TEXT_DIM,
    );
    if active {
        let r = egui::Rect::from_min_size(pos2(rect.right() - 102.0, rect.center().y - 10.0), vec2(58.0, 20.0));
        painter.rect(r, R_PILL, BG_DEEP, Stroke::new(1.0, STROKE_CONTROL), StrokeKind::Inside);
        painter.circle_filled(pos2(r.left() + 9.0, r.center().y), 2.0, ACCENT);
        painter.text(pos2(r.left() + 15.0, r.center().y), Align2::LEFT_CENTER, "Active", font_semibold(10.5), TEXT);
    }

    // Per-row "⋯" overflow button inside right edge
    let menu_rect = egui::Rect::from_min_size(pos2(rect.right() - 34.0, rect.center().y - 11.0), vec2(26.0, 22.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(menu_rect).layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight)));
    let menu_id = child.make_persistent_id(("pc_row_menu", p.name.as_str()));
    let menu_btn = widgets::btn_small(&mut child, Btn::Ghost, "⋯").on_hover_text("Profile actions");
    if menu_btn.clicked() {
        egui::Popup::toggle_id(ui.ctx(), menu_id);
    }
    egui::Popup::menu(&menu_btn)
        .id(menu_id)
        .show(|ui| {
            ui.set_min_width(130.0);
            if active {
                if ui.button("Deactivate").clicked() {
                    act = PcRowAction::Deactivate;
                    ui.close();
                }
            } else if ui.button("Set active").clicked() {
                act = PcRowAction::Activate;
                ui.close();
            }
            if ui.button("Duplicate").clicked() {
                act = PcRowAction::Duplicate;
                ui.close();
            }
            ui.separator();
            if ui.button(RichText::new("Delete").color(DANGER)).clicked() {
                act = PcRowAction::Delete;
                ui.close();
            }
        });

    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !menu_btn.hovered() {
        act = PcRowAction::Select;
    }
    act
}

fn editor(app: &mut RustSynapseApp, ui: &mut Ui, store: &ConfigStore, pid: u16, active_name: &Option<String>) {
    let Some(mut snap) = app.profiles_ui.editing.clone() else {
        empty_state(
            ui,
            "No PC profile selected",
            "Pick a PC profile on the left, or click New to create one.",
        );
        return;
    };
    let mut dirty = app.profiles_ui.dirty;
    let mut save_clicked = false;
    let mut discard = false;

    let dpi_ok = mappings::parse_dpi_stages(&app.profiles_ui.dpi_text).is_some();

    widgets::card(ui, |ui| {
        widgets::card_header(ui, "PC Profile Editor", "Saved on this PC", |ui| {
            if dirty {
                widgets::chip(ui, Chip::Warn, "Unsaved changes");
            }
            if active_name.as_deref() == Some(snap.name.as_str()) {
                active_pill(ui);
            }
        });

        widgets::form_row(ui, "Name", |ui| {
            let before = snap.name.clone();
            if ui.add(egui::TextEdit::singleline(&mut snap.name).desired_width(240.0)).changed() && snap.name != before {
                dirty = true;
            }
        });
        widgets::form_row(ui, "DPI stages", |ui| {
            if ui
                .add(
                    egui::TextEdit::singleline(&mut app.profiles_ui.dpi_text)
                        .desired_width(240.0)
                        .hint_text("800, 1600, 3200"),
                )
                .changed()
            {
                dirty = true;
            }
            if dpi_ok {
                widgets::chip(ui, Chip::Ok, "Valid");
            } else {
                widgets::chip(ui, Chip::Warn, "Invalid");
            }
        });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            widgets::section_label(ui, "Mapping table");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::btn_small(ui, Btn::Secondary, "+ Add mapping").clicked() {
                    let dev_id = app
                        .devices_for_pid(pid)
                        .first()
                        .map(|d| d.id.clone())
                        .unwrap_or(rsyn_core::DeviceId(format!("PID {pid:04X}")));
                    let mut dlg = AssignDialog::new(dev_id, None, None);
                    dlg.dest = AssignDest::Profile;
                    app.assign = Some(dlg);
                }
            });
        });
        ui.add_space(4.0);

        let mut remove_idx: Option<usize> = None;
        let mut edit_idx: Option<usize> = None;
        if snap.mappings.is_empty() {
            ui.label(widgets::dim("No rules yet — click + Add mapping."));
        }
        let h = (ui.available_height() - 80.0).clamp(110.0, 340.0);
        egui::ScrollArea::vertical().id_salt("profile_rules").max_height(h).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for (i, rule) in snap.mappings.iter().enumerate() {
                match rule_row(ui, app, rule, false) {
                    RowAction::None => {}
                    RowAction::Edit => edit_idx = Some(i),
                    RowAction::Delete => remove_idx = Some(i),
                }
            }
        });
        if let Some(i) = remove_idx {
            snap.mappings.remove(i);
            dirty = true;
        }
            if let Some(i) = edit_idx {
                if let Some(rule) = snap.mappings.get(i).cloned() {
                    let dev_id = app
                        .devices_for_pid(pid)
                        .first()
                        .map(|d| d.id.clone())
                        .unwrap_or(rsyn_core::DeviceId(format!("PID {pid:04X}")));
                    let mut dlg = AssignDialog::new(dev_id, Some(rule.trigger), Some(&rule.action));
                    dlg.dest = AssignDest::Profile;
                    app.assign = Some(dlg);
                }
            }

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if widgets::btn(ui, Btn::Primary, "Save").clicked() {
                save_clicked = true;
            }
            if widgets::btn(ui, Btn::Secondary, "Discard").clicked() {
                discard = true;
            }
        });
    });

    if discard {
        app.profiles_ui.editing = None;
        app.profiles_ui.dirty = false;
        return;
    }

    app.profiles_ui.editing = Some(snap);
    app.profiles_ui.dirty = dirty;
    if save_clicked {
        save_profile(app, store, pid);
    }
}

fn profile_dir(pid: u16) -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(|base| {
        std::path::PathBuf::from(base)
            .join("RustSynapse")
            .join("profiles")
            .join(format!("{pid:04X}"))
    })
}

fn delete_profile(pid: &u16, name: &str) -> Result<(), String> {
    let dir = profile_dir(*pid).ok_or("APPDATA not set")?;
    let path = dir.join(format!("{}.toml", sanitize(name)));
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

fn clear_active_file(pid: &u16) {
    if let Some(base) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) {
        let _ = std::fs::remove_file(
            base.join("RustSynapse")
                .join("profiles")
                .join(format!("{pid:04X}.active")),
        );
    }
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .to_string()
}

fn unique_name(existing: &[Profile], base: &str) -> String {
    if !existing.iter().any(|p| p.name == base) {
        return base.to_string();
    }
    for n in 2.. {
        let candidate = format!("{base} {n}");
        if !existing.iter().any(|p| p.name == candidate) {
            return candidate;
        }
    }
    unreachable!()
}

fn sync_dpi_text(app: &mut RustSynapseApp) {
    if let Some(p) = &app.profiles_ui.editing {
        app.profiles_ui.dpi_text = p
            .dpi_stages
            .iter()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join(", ");
    }
}

fn save_profile(app: &mut RustSynapseApp, store: &ConfigStore, pid: u16) {
    let stages = mappings::parse_dpi_stages(&app.profiles_ui.dpi_text).unwrap_or_default();
    let Some(profile) = app.profiles_ui.editing.as_mut() else { return };
    profile.dpi_stages = stages;
    if profile.active_dpi_stage == 0 {
        profile.active_dpi_stage = 1;
    }
    profile.name = profile.name.trim().to_string();
    if profile.name.is_empty() {
        app.profiles_ui.fs_error = Some("Profile name must not be empty.".into());
        return;
    }
    let snapshot = profile.clone();
    let old_name = app.profiles_ui.editing_original_name.clone();

    match store.save_profile(pid, &snapshot) {
        Ok(()) => {
            if let Some(old) = old_name {
                if old != snapshot.name {
                    let _ = delete_profile(&pid, &old);
                }
            }
            app.log_line(format!(
                "saved PC profile '{}' for PID {pid:04X} ({} mapping(s))",
                snapshot.name,
                snapshot.mappings.len()
            ));
            if store.active_profile(pid).as_deref() == Some(snapshot.name.as_str()) {
                app.push_profile_to_engine(
                    pid,
                    snapshot.mappings.clone(),
                    snapshot.dpi_stages.clone(),
                );
            }
            app.profiles_ui.dirty = false;
            app.profiles_ui.editing_original_name = Some(snapshot.name.clone());
            app.profiles_ui.reload(store, pid);
        }
        Err(e) => app.profiles_ui.fs_error = Some(e.to_string()),
    }
}
