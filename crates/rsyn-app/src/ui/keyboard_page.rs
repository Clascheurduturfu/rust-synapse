//! Keyboard device page — Synapse Customization view (`18.33.21.png`):
//! uses `assets/devices/huntsman-v2.png` with aligned interactive keycap hotspots
//! for Huntsman V2, or clean vector keycaps for generic keyboards, plus
//! Performance (polling rate) and Lighting tabs.

use std::collections::{HashMap, HashSet};

use egui::{Align2, Color32, CursorIcon, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use rsyn_core::keys::{self, KeyCode};
use rsyn_core::registry::PID_HUNTSMAN_V2;
use rsyn_core::{ButtonLayer, DeviceAction, DeviceId, Trigger};

use crate::app::RustSynapseApp;
use crate::assets::DeviceAsset;
use crate::bg_worker;
use crate::ondevice::{self, ActiveProfileSource, DeviceTab};
use crate::theme::*;
use crate::ui::assign_dialog::AssignDialog;
use crate::ui::assignments;
use crate::ui::{device_header, lighting, performance, render};
use crate::ui::widgets::{self, Btn, Chip};

const GAP: KeyCode = 0xFFFF;

struct Cell {
    code: KeyCode,
    w: f32,
    label: String,
}

fn k(code: KeyCode) -> Cell {
    Cell { code, w: 1.0, label: keycap_legend(&keys::key_display_name(code)) }
}

pub fn keycap_legend(name: &str) -> String {
    let short = match name {
        "Print Screen" => "PrtSc",
        "Scroll Lock" => "ScrLk",
        "Insert" => "Ins",
        "Delete" => "Del",
        "Page Up" => "PgUp",
        "Page Down" => "PgDn",
        "Num Lock" => "Num",
        "Num Enter" => "Enter",
        "Left" => "←",
        "Right" => "→",
        "Up" => "↑",
        "Down" => "↓",
        _ => "",
    };
    if !short.is_empty() {
        return short.to_string();
    }
    match name.strip_prefix("Num ") {
        Some(rest) => rest.to_string(),
        None => name.to_string(),
    }
}

#[cfg(test)]
mod legend_tests {
    use super::keycap_legend;

    #[test]
    fn legends_are_short() {
        assert_eq!(keycap_legend("Num 7"), "7");
        assert_eq!(keycap_legend("Num Lock"), "Num");
        assert_eq!(keycap_legend("Num Enter"), "Enter");
        assert_eq!(keycap_legend("Page Down"), "PgDn");
        assert_eq!(keycap_legend("Print Screen"), "PrtSc");
        assert_eq!(keycap_legend("Up"), "↑");
        assert_eq!(keycap_legend("Q"), "Q");
    }
}

fn wide(code: KeyCode, units: f32, label: &str) -> Cell {
    Cell { code, w: units, label: label.to_string() }
}
fn gap(units: f32) -> Cell {
    Cell { code: GAP, w: units, label: String::new() }
}

fn grid_rows() -> Vec<Vec<Cell>> {
    use keys::*;
    vec![
        vec![
            k(KEY_ESC), gap(1.0),
            k(KEY_F1), k(KEY_F2), k(KEY_F3), k(KEY_F4), gap(0.5),
            k(KEY_F5), k(KEY_F6), k(KEY_F7), k(KEY_F8), gap(0.5),
            k(KEY_F9), k(KEY_F10), k(KEY_F11), k(KEY_F12),
        ],
        vec![
            k(KEY_GRAVE),
            k(KEY_1), k(KEY_2), k(KEY_3), k(KEY_4), k(KEY_5), k(KEY_6),
            k(KEY_7), k(KEY_8), k(KEY_9), k(KEY_0),
            k(KEY_MINUS), k(KEY_EQUAL),
            wide(KEY_BACKSPACE, 2.0, "Backspace"),
        ],
        vec![
            wide(KEY_TAB, 1.5, "Tab"),
            k(KEY_Q), k(KEY_W), k(KEY_E), k(KEY_R), k(KEY_T), k(KEY_Y),
            k(KEY_U), k(KEY_I), k(KEY_O), k(KEY_P),
            k(KEY_LBRACKET), k(KEY_RBRACKET),
            wide(KEY_BACKSLASH, 1.5, "\\"),
        ],
        vec![
            wide(KEY_CAPSLOCK, 1.75, "Caps"),
            k(KEY_A), k(KEY_S), k(KEY_D), k(KEY_F), k(KEY_G), k(KEY_H),
            k(KEY_J), k(KEY_K), k(KEY_L),
            k(KEY_SEMICOLON), k(KEY_APOSTROPHE),
            wide(KEY_ENTER, 2.25, "Enter"),
        ],
        vec![
            wide(KEY_LSHIFT, 2.25, "Shift"),
            k(KEY_Z), k(KEY_X), k(KEY_C), k(KEY_V), k(KEY_B), k(KEY_N), k(KEY_M),
            k(KEY_COMMA), k(KEY_DOT), k(KEY_SLASH),
            wide(KEY_RSHIFT, 2.75, "Shift"),
        ],
        vec![
            wide(KEY_LCTRL, 1.5, "Ctrl"),
            wide(KEY_LGUI, 1.25, "Win"),
            wide(KEY_LALT, 1.25, "Alt"),
            wide(KEY_SPACE, 5.75, "Space"),
            wide(KEY_RALT, 1.25, "AltGr"),
            wide(KEY_RGUI, 1.25, "Win"),
            wide(KEY_APPLICATION, 1.25, "Menu"),
            wide(KEY_RCTRL, 1.5, "Ctrl"),
        ],
    ]
}

fn nav_rows() -> Vec<(usize, Vec<Cell>)> {
    use keys::*;
    vec![
        (0, vec![k(KEY_PRINTSCREEN), k(KEY_SCROLLLOCK), k(KEY_PAUSE)]),
        (1, vec![k(KEY_INSERT), k(KEY_HOME), k(KEY_PAGEUP)]),
        (2, vec![k(KEY_DELETE), k(KEY_END), k(KEY_PAGEDOWN)]),
        (4, vec![gap(1.0), k(KEY_UP), gap(1.0)]),
        (5, vec![k(KEY_LEFT), k(KEY_DOWN), k(KEY_RIGHT)]),
    ]
}

fn numpad_rows() -> Vec<(usize, Vec<Cell>)> {
    use keys::*;
    vec![
        (1, vec![k(KEY_NUMLOCK), k(KEY_KP_SLASH), k(KEY_KP_ASTERISK), k(KEY_KP_MINUS)]),
        (2, vec![k(KEY_KP_7), k(KEY_KP_8), k(KEY_KP_9), k(KEY_KP_PLUS)]),
        (3, vec![k(KEY_KP_4), k(KEY_KP_5), k(KEY_KP_6)]),
        (4, vec![k(KEY_KP_1), k(KEY_KP_2), k(KEY_KP_3), k(KEY_KP_ENTER)]),
        (5, vec![wide(KEY_KP_0, 2.0, "0"), k(KEY_KP_DOT)]),
    ]
}

pub fn show(app: &mut RustSynapseApp, ui: &mut Ui, id: &DeviceId) {
    let device = match app.device_by_id(id) {
        Some(d) => d.clone(),
        None => return,
    };
    device_header::show(app, ui, &device);

    let caps = app.probe_of(id).and_then(|p| p.caps);
    let perf_avail = caps.map(|c| c.polling).unwrap_or(false);
    let light_avail = caps.map(|c| c.basic_led).unwrap_or(false);

    let mut tab = app.ondevice_ui(id).device_tab;
    let tabs = [
        (DeviceTab::Customize, "Customize", true, ""),
        (DeviceTab::Performance, "Performance", perf_avail, "Not supported by this device"),
        (DeviceTab::Lighting, "Lighting", light_avail, "Not supported by this device"),
    ];
    device_header::show_subbar(app, ui, &device, &mut tab, &tabs);
    app.ondevice_ui_mut(id).device_tab = tab;
    let page_ui = app.ondevice_ui(id);
    let is_huntsman = device.pid == PID_HUNTSMAN_V2;
    let mut layer = page_ui.layer;

    match tab {
        DeviceTab::Performance => {
            performance::show(app, ui, id, &device);
            return;
        }
        DeviceTab::Lighting => {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                lighting::show(app, ui, id);
            });
            return;
        }
        DeviceTab::Customize => {}
    }

    let obm_slot_id: Option<u8> = match &page_ui.active_source {
        Some(ActiveProfileSource::OnDevice(slot)) => Some(*slot),
        Some(ActiveProfileSource::Pc(_)) => None,
        None if is_huntsman || caps.map(|c| c.remap_on_device).unwrap_or(false) => {
            page_ui.profiles.as_ref().and_then(|s| s.active)
        }
        _ => None,
    };
    let lc = layer.code();
    let mut obm_remaps: HashMap<KeyCode, (u8, DeviceAction)> = HashMap::new();
    if obm_slot_id.is_some() {
        for ((l, fw_id), act) in &page_ui.keys_written {
            if *l != lc {
                continue;
            }
            if let Some(kc) = keys::razer_fw_id_to_key(*fw_id) {
                if !ondevice::is_default_keyboard_action(*fw_id, lc, act) {
                    obm_remaps.insert(kc, (*fw_id, act.clone()));
                }
            }
        }
    }
    let keys_reading = page_ui.keys_reading;
    let keys_read_error = page_ui.keys_read_error.clone();
    let remap_error = page_ui.remap_error.clone();
    let game_mode = page_ui.game_mode;
    let game_mode_busy = page_ui.game_mode_busy;

    let rules = app.mappings.get(id).cloned().unwrap_or_default();
    let bound: HashSet<Trigger> = if obm_slot_id.is_some() {
        obm_remaps.keys().map(|&code| Trigger::Key { code }).collect()
    } else {
        rules
            .iter()
            .filter(|r| r.action != rsyn_core::Action::Disabled)
            .map(|r| r.trigger.clone())
            .collect()
    };
    let tooltips: HashMap<KeyCode, String> = if obm_slot_id.is_some() {
        obm_remaps
            .iter()
            .map(|(&kc, (_, act))| {
                (kc, format!("{} -> {}", keys::key_display_name(kc), ondevice::action_label(act)))
            })
            .collect()
    } else {
        rules
            .iter()
            .filter_map(|r| match &r.trigger {
                Trigger::Key { code } => {
                    Some((*code, format!("{} -> {}", keys::key_display_name(*code), app.action_text(&r.action))))
                }
                _ => None,
            })
            .collect()
    };

    let flash = assignments::flash_for(app, id);
    let kbd_tex = if is_huntsman {
        app.assets.get(ui.ctx(), DeviceAsset::HuntsmanV2)
    } else {
        None
    };

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if let Some(p) = app.probe_of(id) {
            if !p.opened {
                widgets::notice(
                    ui,
                    TEXT_DIM,
                    "Limited hardware support — no vendor control channel. Host-level key remapping is active below.",
                );
            }
        }

        let armed = app.identify_device.as_ref() == Some(id);
        let (clicked, stage_rect) = if let Some(tex) = kbd_tex {
            huntsman_photo_stage(ui, &tex, &bound, &tooltips, &flash, armed)
        } else {
            let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), 290.0), Sense::hover());
            widgets::paint_dotted_stage(&ui.painter_at(outer), outer);
            let c = keyboard_vector(ui, outer.shrink(16.0), &bound, &tooltips, &flash);
            (c, outer)
        };
        if widgets::identify_stage_btn(ui, stage_rect, armed).clicked() {
            app.identify_device = if armed { None } else { Some(id.clone()) };
        }

        if let Some(code) = clicked {
            if let Some(slot_id) = obm_slot_id {
                if let Some(fw_id) = keys::key_to_razer_fw_id(code) {
                    let cur = page_ui.keys_written.get(&(lc, fw_id));
                    app.assign = Some(AssignDialog::new_ondevice_key(
                        id.clone(),
                        format!(
                            "Key {} (fw {fw_id} · {} · Slot #{slot_id})",
                            keys::key_display_name(code),
                            ondevice::layer_name(lc)
                        ),
                        slot_id,
                        fw_id,
                        code,
                        layer,
                        cur,
                    ));
                } else {
                    assignments::open_assign(app, id, &Trigger::Key { code });
                }
            } else {
                assignments::open_assign(app, id, &Trigger::Key { code });
            }
        }

        ui.add_space(8.0);
        // Controls strip below keyboard: Standard | Hypershift pill + Gaming Mode + Refresh
        ui.horizontal_wrapped(|ui| {
            let prev_layer = layer;
            let mut is_hyp = layer == ButtonLayer::Hypershift;
            if widgets::pill(ui, !is_hyp, "Standard").clicked() {
                is_hyp = false;
            }
            if widgets::pill(ui, is_hyp, "Hypershift").clicked() {
                is_hyp = true;
            }
            layer = if is_hyp { ButtonLayer::Hypershift } else { ButtonLayer::Normal };
            if layer != prev_layer {
                let mut st = app.ondevice_ui(id);
                st.layer = layer;
                st.hypershift_view = is_hyp;
                app.set_ondevice_ui(id, st);
                if let Some(slot_id) = obm_slot_id {
                    app.trigger_layer_readback(&device, slot_id, layer.code());
                }
            }

            ui.add_space(10.0);
            let hint = if let Some(slot_id) = obm_slot_id {
                format!("On-board Slot #{slot_id} ({}) · click any key to remap · green = remapped", ondevice::layer_name(layer.code()))
            } else {
                "PC profile · click any key on the keyboard to remap · green = remapped".into()
            };
            ui.label(widgets::muted(hint));

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(slot_id) = obm_slot_id {
                    if keys_reading {
                        widgets::spinner(ui);
                    }
                    if widgets::btn_enabled(ui, !keys_reading, Btn::Secondary, "Refresh").clicked() {
                        let mut st = app.ondevice_ui(id);
                        st.keys_loaded_for = None;
                        app.set_ondevice_ui(id, st);
                        app.trigger_layer_readback(&device, slot_id, layer.code());
                    }
                }
                if is_huntsman {
                    let on = game_mode.unwrap_or(false);
                    if game_mode_busy {
                        widgets::spinner(ui);
                    }
                    if widgets::btn_enabled(
                        ui,
                        !game_mode_busy,
                        if on { Btn::Primary } else { Btn::Secondary },
                        if on { "Gaming Mode: ON" } else { "Gaming Mode: OFF" },
                    )
                    .on_hover_text("Toggle Windows-key lock on Huntsman V2 (0x00/0x00)")
                    .clicked()
                    {
                        app.ondevice_ui_mut(id).game_mode_busy = true;
                        bg_worker::spawn_set_game_mode(app.bg_tx(), device.clone(), !on);
                    }
                }
            });
        });

        ui.add_space(12.0);
        widgets::two_columns(
            ui,
            app,
            0.55,
            18.0,
            |app, ui| {
                if let Some(slot_id) = obm_slot_id {
                    draw_obm_key_remaps_card(
                        app,
                        ui,
                        &device,
                        slot_id,
                        layer,
                        &obm_remaps,
                        keys_reading,
                        keys_read_error.as_deref(),
                        remap_error.as_deref(),
                    );
                } else {
                    assignments::panel(app, ui, id, &rules);
                }
            },
            |app, ui| {
                if light_avail {
                    lighting::show(app, ui, id);
                } else {
                    widgets::card(ui, |ui| {
                        widgets::card_header(ui, "Keyboard Info", "Device capabilities", |_| {});
                        ui.label(widgets::dim(format!("{} HID interface(s) detected", device.interfaces.len())));
                    });
                }
            },
        );
    });
}

fn draw_obm_key_remaps_card(
    app: &mut RustSynapseApp,
    ui: &mut Ui,
    device: &rsyn_core::Device,
    slot_id: u8,
    layer: ButtonLayer,
    remaps: &HashMap<KeyCode, (u8, DeviceAction)>,
    reading: bool,
    read_error: Option<&str>,
    remap_error: Option<&str>,
) {
    let lc = layer.code();
    let mut rows: Vec<(KeyCode, u8, DeviceAction)> = remaps
        .iter()
        .map(|(&kc, &(fw, ref act))| (kc, fw, act.clone()))
        .collect();
    rows.sort_by_key(|(kc, _, _)| keys::key_display_name(*kc));

    widgets::card(ui, |ui| {
        widgets::card_header(
            ui,
            &format!("On-board key remaps (Slot #{slot_id} · {})", ondevice::layer_name(lc)),
            "Stored in keyboard hardware memory (0x02/0x8F)",
            |_| {},
        );
        if let Some(e) = read_error {
            ui.label(RichText::new(format!("Read failed: {e}")).size(11.5).color(WARN));
        }
        if let Some(e) = remap_error {
            ui.label(RichText::new(format!("Apply failed: {e}")).size(11.5).color(DANGER));
        }
        if reading && rows.is_empty() {
            ui.horizontal(|ui| {
                widgets::spinner(ui);
                ui.label(widgets::dim("Reading hardware key map..."));
            });
        } else if rows.is_empty() {
            ui.label(widgets::dim(
                "All keys on the ANSI layout are at their factory defaults — click any key above to remap.",
            ));
        } else {
            ui.spacing_mut().item_spacing.y = 4.0;
            for (kc, fw_id, act) in rows {
                let key_name = keys::key_display_name(kc);
                ui.horizontal(|ui| {
                    widgets::chip_mono(ui, Chip::Ok, &key_name);
                    ui.label(RichText::new("->").color(TEXT_MUTED));
                    ui.label(RichText::new(ondevice::action_label(&act)).font(font_semibold(12.5)).color(ACCENT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::btn_small(ui, Btn::Ghost, "Reset").clicked() {
                            let def = if layer == ButtonLayer::Hypershift {
                                DeviceAction::Off
                            } else {
                                keys::default_key_action(fw_id).unwrap_or(DeviceAction::Off)
                            };
                            app.ondevice_ui_mut(&device.id).remap_running = true;
                            bg_worker::spawn_ondevice_apply_key(
                                app.bg_tx(),
                                device.clone(),
                                slot_id,
                                fw_id,
                                lc,
                                def,
                            );
                        }
                        if widgets::btn_small(ui, Btn::Secondary, "Edit").clicked() {
                            app.assign = Some(AssignDialog::new_ondevice_key(
                                device.id.clone(),
                                format!("Key {key_name} (fw {fw_id} · {} · Slot #{slot_id})", ondevice::layer_name(lc)),
                                slot_id,
                                fw_id,
                                kc,
                                layer,
                                Some(&act),
                            ));
                        }
                    });
                });
            }
        }
    });
}

/// Huntsman V2 real photo stage (`huntsman-v2.png` 2190x1020) with transparent
/// aligned clickable keycap overlays (matching `18.33.21.png`).
fn huntsman_photo_stage(
    ui: &mut Ui,
    tex: &egui::TextureHandle,
    bound: &HashSet<Trigger>,
    tooltips: &HashMap<KeyCode, String>,
    flash: &Option<Trigger>,
    _armed: bool,
) -> (Option<KeyCode>, Rect) {
    let stage_h = (ui.available_height() * 0.46).clamp(260.0, 340.0);
    let (stage_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), stage_h), Sense::hover());
    let p = ui.painter_at(stage_rect);
    widgets::paint_dotted_stage(&p, stage_rect);

    let avail = stage_rect.shrink2(vec2(16.0, 10.0));
    let aspect = 2190.0 / 1020.0;
    let w = (avail.width()).min(avail.height() * aspect);
    let h = w / aspect;
    let img_rect = Rect::from_center_size(avail.center(), vec2(w, h));

    render::glow(&p, pos2(img_rect.center().x, img_rect.bottom() - h * 0.14), w * 0.44, h * 0.12, Color32::BLACK, 0.45);
    p.image(tex.id(), img_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);

    // Keycap matrix aligned to huntsman-v2.png pixel measurements:
    // Row 0..5 y centers: [0.275, 0.378, 0.454, 0.531, 0.608, 0.685]
    // Main x0: 0.0935, unit u = 0.0353 * img_w, key_h = 0.066 * img_h
    let u = img_rect.width() * 0.0352;
    let kh = img_rect.height() * 0.068;
    let row_centers = [0.274, 0.378, 0.454, 0.531, 0.608, 0.685];
    let x_main = img_rect.left() + img_rect.width() * 0.094;
    let x_nav = img_rect.left() + img_rect.width() * 0.635;
    let x_pad = img_rect.left() + img_rect.width() * 0.753;

    let mut clicked = None;
    let hover_pos = ui.input(|i| i.pointer.hover_pos());

    let mut draw_row = |ui: &mut Ui, x0: f32, r: usize, cells: &[Cell], fit_units: Option<f32>| {
        let total: f32 = cells.iter().map(|c| c.w).sum();
        let scale = fit_units.map(|f| if total > f { f / total } else { 1.0 }).unwrap_or(1.0);
        let cy = img_rect.top() + img_rect.height() * row_centers[r];
        let mut x = x0;
        for c in cells {
            let cw = c.w * u * scale;
            if c.code != GAP {
                let tall = c.code == keys::KEY_KP_PLUS || c.code == keys::KEY_KP_ENTER;
                let top = cy - kh / 2.0;
                let h_eff = if tall { kh * 2.08 } else { kh };
                let rect = Rect::from_min_size(pos2(x, top), vec2(cw, h_eff)).shrink(2.0);
                let resp = ui.interact(rect, ui.scope_id().with(("hv2_key", c.code)), Sense::click());
                let t = Trigger::Key { code: c.code };
                let hovered = hover_pos.map(|hp| rect.contains(hp)).unwrap_or(false);
                let is_flash = flash.as_ref() == Some(&t);
                let is_bound = bound.contains(&t);

                if is_flash {
                    p.rect(rect, 3.0, ACCENT.gamma_multiply(0.55), Stroke::new(2.0, ACCENT_HOVER), StrokeKind::Inside);
                } else if hovered {
                    p.rect(rect, 3.0, ACCENT.gamma_multiply(0.18), Stroke::new(1.5, ACCENT), StrokeKind::Inside);
                } else if is_bound {
                    p.rect(rect, 3.0, ACCENT.gamma_multiply(0.32), Stroke::new(1.3, ACCENT), StrokeKind::Inside);
                }

                let tip = tooltips
                    .get(&c.code)
                    .cloned()
                    .unwrap_or_else(|| keys::key_display_name(c.code));
                if resp
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(tip)
                    .clicked()
                {
                    clicked = Some(c.code);
                }
            }
            x += cw;
        }
    };

    for (r, row) in grid_rows().iter().enumerate() {
        draw_row(ui, x_main, r, row, Some(15.0));
    }
    for (r, row) in nav_rows() {
        draw_row(ui, x_nav, r, &row, None);
    }
    for (r, row) in numpad_rows() {
        draw_row(ui, x_pad, r, &row, None);
    }

    (clicked, stage_rect)
}

/// Fallback vector keyboard for generic/unmapped Razer keyboards.
fn keyboard_vector(
    ui: &mut Ui,
    outer: Rect,
    bound: &HashSet<Trigger>,
    tooltips: &HashMap<KeyCode, String>,
    flash: &Option<Trigger>,
) -> Option<KeyCode> {
    let total_units = 15.0 + 0.4 + 3.0 + 0.4 + 4.0;
    let u = ((outer.width() - 28.0) / total_units).clamp(22.0, 44.0);
    let row_h = u * 0.94;
    let f_gap = u * 0.35;
    let height = row_h * 6.0 + f_gap + 24.0;
    let width = u * total_units + 24.0;
    let plate = Rect::from_center_size(outer.center(), vec2(width, height));
    let p = ui.painter_at(outer);

    render::glow(&p, pos2(plate.center().x, plate.bottom()), plate.width() * 0.55, 36.0, ACCENT, 0.16);
    let pts = render::rounded_rect_pts(plate, 8.0);
    render::gradient_poly(&p, &pts, pos2(plate.center().x, plate.top()), Color32::from_rgb(0x1C, 0x1C, 0x1C), BG_BASE);
    p.add(egui::Shape::closed_line(pts, Stroke::new(1.0, STROKE_CONTROL)));

    let origin = plate.min + vec2(12.0, 12.0);
    let row_y = |r: usize| origin.y + if r == 0 { 0.0 } else { f_gap + r as f32 * row_h };
    let mut clicked = None;
    let hover_pos = ui.input(|i| i.pointer.hover_pos());

    let mut draw_row = |ui: &mut Ui, x0: f32, r: usize, cells: &[Cell], fit_units: Option<f32>| {
        let total: f32 = cells.iter().map(|c| c.w).sum();
        let scale = fit_units.map(|f| if total > f { f / total } else { 1.0 }).unwrap_or(1.0);
        let mut x = x0;
        for c in cells {
            let w = c.w * u * scale;
            if c.code != GAP {
                let tall = c.code == keys::KEY_KP_PLUS || c.code == keys::KEY_KP_ENTER;
                let h = if tall { row_h * 2.0 } else { row_h };
                let rect = Rect::from_min_size(pos2(x, row_y(r)), vec2(w, h)).shrink(2.0);
                let resp = ui.interact(rect, ui.scope_id().with(("vkey", c.code)), Sense::click());
                let t = Trigger::Key { code: c.code };
                let hovered = hover_pos.map(|hp| rect.contains(hp)).unwrap_or(false);
                keycap(ui, &p, rect, &c.label, flash.as_ref() == Some(&t), bound.contains(&t), hovered);
                let tip = tooltips
                    .get(&c.code)
                    .cloned()
                    .unwrap_or_else(|| keys::key_display_name(c.code));
                if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                    clicked = Some(c.code);
                }
            }
            x += w;
        }
    };

    for (r, row) in grid_rows().iter().enumerate() {
        draw_row(ui, origin.x, r, row, Some(15.0));
    }
    let nav_x = origin.x + u * 15.4;
    for (r, row) in nav_rows() {
        draw_row(ui, nav_x, r, &row, None);
    }
    let pad_x = origin.x + u * 18.8;
    for (r, row) in numpad_rows() {
        draw_row(ui, pad_x, r, &row, None);
    }
    clicked
}

fn keycap(ui: &Ui, p: &egui::Painter, rect: Rect, label: &str, flash: bool, bound: bool, hovered: bool) {
    p.rect_filled(rect, 4.0, BG_BASE);
    let top = Rect::from_min_max(rect.min + vec2(2.5, 1.5), rect.max - vec2(2.5, 4.5));
    let (face, legend, edge) = if flash {
        (ACCENT, BG_BASE, ACCENT_HOVER)
    } else if hovered {
        (BG_RAISED_HI, TEXT_STRONG, ACCENT)
    } else if bound {
        (ACCENT_DARK, ACCENT, ACCENT_DIM)
    } else {
        (BG_RAISED, TEXT, STROKE)
    };
    p.rect(top, 3.0, face, Stroke::new(1.0, edge), StrokeKind::Inside);
    let max_w = top.width() - 4.0;
    let sizes: &[f32] = if label.chars().count() <= 2 { &[11.5, 9.5] } else { &[9.5, 8.5] };
    let fits = |s: f32| ui.painter().layout_no_wrap(label.to_string(), font_semibold(s), Color32::WHITE).size().x <= max_w;
    let size = sizes.iter().copied().find(|s| fits(*s)).unwrap_or(*sizes.last().unwrap());
    let font = font_semibold(size);
    let text = crate::ui::sidebar::elide(ui, label, font.clone(), max_w);
    p.text(top.center(), Align2::CENTER_CENTER, text, font, legend);
}
