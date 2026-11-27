//! Mouse device page — faithful copy of Synapse's Customization view (`18.32.39.png`)
//! using Razer's production artwork for Naga Trinity (top + 2/7/12-button side plates)
//! and Viper Mini, plus Performance, Lighting, and On-device tabs.

use std::collections::BTreeMap;

use egui::{Align2, Color32, CursorIcon, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, TextureHandle, Ui, pos2, vec2};

use rsyn_core::keys::{self, KeyCode};
use rsyn_core::registry::{PID_NAGA_TRINITY, PID_VIPER_MINI};
use rsyn_core::{ButtonLayer, DeviceAction, DeviceId, MappingRule, MouseButton, ScrollWheelAction, Trigger};

use crate::app::RustSynapseApp;
use crate::assets::DeviceAsset;
use crate::mappings;
use crate::ondevice::{self, ActiveProfileSource, DeviceTab, SidePlate};
use crate::theme::*;
use crate::ui::assign_dialog::AssignDialog;
use crate::ui::assignments::{self, flash_for, open_assign};
use crate::ui::{device_header, lighting, performance, render};
use crate::ui::widgets::{self, Btn, Chip};

pub fn mouse_button_to_bx(btn: MouseButton) -> Option<u8> {
    match btn {
        MouseButton::Left => Some(1),
        MouseButton::Right => Some(2),
        MouseButton::Middle => Some(3),
        MouseButton::X1 => Some(4),
        MouseButton::X2 => Some(5),
        MouseButton::WheelUp => Some(9),
        MouseButton::WheelDown => Some(10),
        MouseButton::TiltLeft => Some(52),
        MouseButton::TiltRight => Some(53),
    }
}

pub fn is_default_mouse_action(button_id: u8, layer_code: u8, act: &DeviceAction) -> bool {
    if layer_code == ButtonLayer::Hypershift.code() {
        return matches!(act, DeviceAction::Off);
    }
    match button_id {
        1..=5 => matches!(act, DeviceAction::ButtonCode { button } if button.id() == button_id),
        9 => {
            matches!(act, DeviceAction::ButtonCode { button } if button.id() == 9)
                || matches!(act, DeviceAction::ScrollWheel(ScrollWheelAction::Up))
        }
        10 => {
            matches!(act, DeviceAction::ButtonCode { button } if button.id() == 10)
                || matches!(act, DeviceAction::ScrollWheel(ScrollWheelAction::Down))
        }
        b @ 64..=75 => {
            let idx = (b - 64) as usize;
            matches!(act, DeviceAction::KeyCode { modifiers: 0, key } if *key == TRINITY_12_KEYS[idx])
        }
        _ => matches!(act, DeviceAction::Off),
    }
}

struct ObmBindCtx<'a> {
    layer_code: u8,
    written: &'a BTreeMap<(u8, u8), DeviceAction>,
}

enum StageAction {
    HostTrigger(Trigger),
    ObmButton { button_id: u8, label: String },
}

pub fn show(app: &mut RustSynapseApp, ui: &mut Ui, id: &DeviceId) {
    let device = match app.device_by_id(id) {
        Some(d) => d.clone(),
        None => return,
    };
    device_header::show(app, ui, &device);

    let caps = app.probe_of(id).and_then(|p| p.caps);
    let perf_avail = caps.map(|c| c.dpi || c.polling).unwrap_or(false);
    let light_avail = caps.map(|c| c.basic_led).unwrap_or(false);

    let mut tab = app.ondevice_ui(id).device_tab;
    let tabs: Vec<(DeviceTab, &str, bool, &str)> = vec![
        (DeviceTab::Customize, "Customize", true, ""),
        (DeviceTab::Performance, "Performance", perf_avail, "Not supported by this device"),
        (DeviceTab::Lighting, "Lighting", light_avail, "Not supported by this device"),
    ];

    device_header::show_subbar(app, ui, &device, &mut tab, &tabs);
    app.ondevice_ui_mut(id).device_tab = tab;
    let page_ui = app.ondevice_ui(id);
    let mut plate = page_ui.side_plate;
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
        None if caps.map(|c| c.remap_on_device).unwrap_or(false) => {
            page_ui.profiles.as_ref().and_then(|s| s.active)
        }
        _ => None,
    };
    let obm_written = page_ui.written.clone();
    let buttons_reading = page_ui.buttons_reading;
    let read_error = page_ui.read_error.clone();
    let remap_running = page_ui.remap_running;
    let remap_error = page_ui.remap_error.clone();

    let rules = app.mappings.get(id).cloned().unwrap_or_default();
    let flash = flash_for(app, id);
    let is_trinity = device.pid == PID_NAGA_TRINITY;
    let is_viper = device.pid == PID_VIPER_MINI;
    let armed = app.identify_device.as_ref() == Some(id);

    let obm_ctx = obm_slot_id.map(|_| ObmBindCtx {
        layer_code: layer.code(),
        written: &obm_written,
    });

    let stage_h = (ui.available_height() - 210.0).clamp(370.0, 435.0);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if let Some(p) = app.probe_of(id) {
            if !p.opened {
                widgets::notice(
                    ui,
                    TEXT_DIM,
                    "Limited hardware support — no vendor control channel on Windows. Host-level remapping is active below.",
                );
            }
        }

        let mut action_req: Option<StageAction> = None;

        if is_trinity {
            let top_tex = app.assets.get(ui.ctx(), DeviceAsset::NagaTop);
            let overlay_tex = app.assets.get(
                ui.ctx(),
                match plate {
                    SidePlate::Two => DeviceAsset::NagaBtn2Overlay,
                    SidePlate::Seven => DeviceAsset::NagaBtn7Overlay,
                    SidePlate::Twelve => DeviceAsset::NagaBtn12Overlay,
                },
            );
            let thumb2 = app.assets.get(ui.ctx(), DeviceAsset::NagaSide2);
            let thumb7 = app.assets.get(ui.ctx(), DeviceAsset::NagaSide7);
            let thumb12 = app.assets.get(ui.ctx(), DeviceAsset::NagaSide12);

            let (stage_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), stage_h), Sense::hover());
            widgets::paint_dotted_stage(&ui.painter_at(stage_rect), stage_rect);

            let stage_inner = stage_rect.shrink2(vec2(20.0, 10.0));
            let footer_h = 104.0;
            let hero_rect = Rect::from_min_max(stage_inner.min, pos2(stage_inner.right(), stage_inner.bottom() - footer_h));

            if let Some(req) = draw_naga_top_stage(
                ui,
                app,
                hero_rect,
                top_tex.as_ref(),
                overlay_tex.as_ref(),
                &rules,
                flash.as_ref(),
                obm_ctx.as_ref(),
            ) {
                action_req = Some(req);
            }

            if widgets::identify_stage_btn(ui, stage_rect, armed).clicked() {
                app.identify_device = if armed { None } else { Some(id.clone()) };
            }

            let footer_rect = Rect::from_min_max(
                pos2(stage_inner.left(), hero_rect.bottom() + 4.0),
                stage_inner.max,
            );
            let prev_layer = layer;
            let mut hypershift_view = layer == ButtonLayer::Hypershift;
            draw_naga_footer(
                ui,
                footer_rect,
                &mut plate,
                &mut hypershift_view,
                [thumb2.as_ref(), thumb7.as_ref(), thumb12.as_ref()],
            );
            layer = if hypershift_view {
                ButtonLayer::Hypershift
            } else {
                ButtonLayer::Normal
            };

            let mut st_upd = app.ondevice_ui(id);
            st_upd.side_plate = plate;
            st_upd.hypershift_view = hypershift_view;
            st_upd.layer = layer;
            app.set_ondevice_ui(id, st_upd);

            if layer != prev_layer {
                if let Some(slot_id) = obm_slot_id {
                    app.trigger_layer_readback(&device, slot_id, layer.code());
                }
            }
        } else if is_viper {
            let viper_tex = app.assets.get(ui.ctx(), DeviceAsset::ViperMini);
            let (stage_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), stage_h), Sense::hover());
            widgets::paint_dotted_stage(&ui.painter_at(stage_rect), stage_rect);
            if let Some(t) = draw_viper_stage(ui, app, stage_rect.shrink2(vec2(24.0, 14.0)), viper_tex.as_ref(), &rules, flash.as_ref()) {
                action_req = Some(StageAction::HostTrigger(t));
            }
            if widgets::identify_stage_btn(ui, stage_rect, armed).clicked() {
                app.identify_device = if armed { None } else { Some(id.clone()) };
            }
        } else {
            let (stage_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), stage_h), Sense::hover());
            widgets::paint_dotted_stage(&ui.painter_at(stage_rect), stage_rect);
            if let Some(t) = draw_generic_mouse_stage(ui, app, stage_rect.shrink2(vec2(24.0, 14.0)), &rules, flash.as_ref()) {
                action_req = Some(StageAction::HostTrigger(t));
            }
            if widgets::identify_stage_btn(ui, stage_rect, armed).clicked() {
                app.identify_device = if armed { None } else { Some(id.clone()) };
            }
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let note = if let Some(slot_id) = obm_slot_id {
                format!(
                    "Editing on-board Slot #{slot_id} ({}) · Click any button or tile to remap · green = remapped",
                    ondevice::layer_name(layer.code())
                )
            } else {
                "Editing PC profile · Click any button or callout label to remap · green = remapped".into()
            };
            ui.label(widgets::muted(note));
            if buttons_reading || remap_running {
                widgets::spinner(ui);
            }
        });

        if is_trinity {
            ui.add_space(12.0);
            if let Some(req) = draw_naga_side_plate_card(
                ui,
                app,
                plate,
                &rules,
                flash.as_ref(),
                obm_ctx.as_ref(),
            ) {
                action_req = Some(req);
            }
        }

        match action_req {
            Some(StageAction::HostTrigger(trig)) => {
                open_assign(app, id, &trig);
            }
            Some(StageAction::ObmButton { button_id, label }) => {
                if let Some(slot_id) = obm_slot_id {
                    let cur = obm_written.get(&(layer.code(), button_id));
                    let full_lbl = format!(
                        "{label} (button {button_id} · {} · Slot #{slot_id})",
                        ondevice::layer_name(layer.code())
                    );
                    app.assign = Some(AssignDialog::new_ondevice_mouse(
                        id.clone(),
                        full_lbl,
                        slot_id,
                        button_id,
                        layer,
                        cur,
                    ));
                }
            }
            None => {}
        }

        ui.add_space(12.0);
        if let Some(slot_id) = obm_slot_id {
            draw_obm_bindings_card(
                app,
                ui,
                &device,
                slot_id,
                layer,
                &obm_written,
                buttons_reading,
                read_error.as_deref(),
                remap_error.as_deref(),
            );
        } else {
            assignments::panel(app, ui, id, &rules);
        }
    });
}

fn draw_obm_bindings_card(
    app: &mut RustSynapseApp,
    ui: &mut Ui,
    device: &rsyn_core::Device,
    slot_id: u8,
    layer: ButtonLayer,
    written: &BTreeMap<(u8, u8), DeviceAction>,
    reading: bool,
    read_error: Option<&str>,
    remap_error: Option<&str>,
) {
    let lc = layer.code();
    let custom: Vec<(u8, &DeviceAction)> = written
        .iter()
        .filter_map(|((l, b), act)| {
            (*l == lc && !is_default_mouse_action(*b, lc, act)).then_some((*b, act))
        })
        .collect();

    widgets::card(ui, |ui| {
        widgets::card_header(
            ui,
            &format!("On-board bindings (Slot #{slot_id} · {})", ondevice::layer_name(lc)),
            "Stored inside mouse hardware memory",
            |ui| {
                if reading {
                    widgets::spinner(ui);
                }
                if widgets::btn_enabled(ui, !reading, Btn::Secondary, "Refresh from device").clicked() {
                    let mut st = app.ondevice_ui(&device.id);
                    st.buttons_loaded_for = None;
                    app.set_ondevice_ui(&device.id, st);
                    app.trigger_layer_readback(device, slot_id, lc);
                }
            },
        );
        if let Some(e) = read_error {
            ui.label(RichText::new(format!("Read failed: {e}")).size(11.5).color(WARN));
        }
        if let Some(e) = remap_error {
            ui.label(RichText::new(format!("Apply failed: {e}")).size(11.5).color(DANGER));
        }
        if custom.is_empty() {
            ui.label(widgets::dim(
                "All inspected buttons are at their factory defaults for this layer — click any button above to remap.",
            ));
        } else {
            ui.spacing_mut().item_spacing.y = 4.0;
            for (btn_id, act) in custom {
                let name = button_display_name(btn_id);
                ui.horizontal(|ui| {
                    widgets::chip_mono(ui, Chip::Ok, &name);
                    ui.label(RichText::new("->").color(TEXT_MUTED));
                    ui.label(RichText::new(ondevice::action_label(act)).font(font_semibold(12.5)).color(ACCENT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::btn_small(ui, Btn::Secondary, "Edit").clicked() {
                            app.assign = Some(AssignDialog::new_ondevice_mouse(
                                device.id.clone(),
                                format!("{name} (button {btn_id} · {} · Slot #{slot_id})", ondevice::layer_name(lc)),
                                slot_id,
                                btn_id,
                                layer,
                                Some(act),
                            ));
                        }
                    });
                });
            }
        }
    });
}

pub fn button_display_name(btn_id: u8) -> String {
    if (64..=75).contains(&btn_id) {
        return format!("Side {}", btn_id - 63);
    }
    ondevice::standard_buttons()
        .iter()
        .find(|(_, id)| *id == btn_id)
        .map(|(n, _)| (*n).to_string())
        .unwrap_or_else(|| match btn_id {
            52 => "Tilt Left".into(),
            53 => "Tilt Right".into(),
            _ => format!("Button {btn_id}"),
        })
}

// ---------------------------------------------------------------------------
// Naga Trinity Top View (prd-3x + overlay + Synapse leader-line callouts)
// ---------------------------------------------------------------------------

struct TopCallout {
    button: MouseButton,
    label: &'static str,
    /// Normalized point inside the 900x1020 PNG canvas.
    norm: (f32, f32),
    left_side: bool,
}

const NAGA_TOP_CALLOUTS: [TopCallout; 7] = [
    TopCallout { button: MouseButton::Left, label: "Left Click", norm: (0.405, 0.255), left_side: true },
    TopCallout { button: MouseButton::Middle, label: "Scroll Click", norm: (0.498, 0.295), left_side: true },
    TopCallout { button: MouseButton::TiltLeft, label: "Tilt Left", norm: (0.480, 0.295), left_side: true },
    TopCallout { button: MouseButton::Right, label: "Right Click", norm: (0.595, 0.255), left_side: false },
    TopCallout { button: MouseButton::WheelUp, label: "Scroll Up", norm: (0.498, 0.255), left_side: false },
    TopCallout { button: MouseButton::TiltRight, label: "Tilt Right", norm: (0.516, 0.295), left_side: false },
    TopCallout { button: MouseButton::WheelDown, label: "Scroll Down", norm: (0.498, 0.326), left_side: false },
];

/// Tight UV crop around the Naga top render + all 3 side plate overlays (900x1020 -> 558x887).
const NAGA_UV_MIN: (f32, f32) = (0.20, 0.01);
const NAGA_UV_MAX: (f32, f32) = (0.82, 0.88);

fn draw_naga_top_stage(
    ui: &mut Ui,
    app: &RustSynapseApp,
    area: Rect,
    top_tex: Option<&TextureHandle>,
    overlay_tex: Option<&TextureHandle>,
    rules: &[MappingRule],
    flash: Option<&Trigger>,
    obm: Option<&ObmBindCtx<'_>>,
) -> Option<StageAction> {
    let crop_w = (NAGA_UV_MAX.0 - NAGA_UV_MIN.0) * 900.0;
    let crop_h = (NAGA_UV_MAX.1 - NAGA_UV_MIN.1) * 1020.0;
    let aspect = crop_w / crop_h;

    let img_h = (area.height() - 6.0).clamp(240.0, 325.0);
    let img_w = img_h * aspect;
    let img_rect = Rect::from_center_size(pos2(area.center().x, area.center().y - 2.0), vec2(img_w, img_h));

    let p = ui.painter_at(area);
    render::glow(&p, pos2(img_rect.center().x, img_rect.bottom() - 6.0), img_w * 0.46, img_h * 0.075, Color32::BLACK, 0.65);
    render::glow(&p, pos2(img_rect.center().x, img_rect.center().y + img_h * 0.06), img_w * 0.42, img_h * 0.44, Color32::BLACK, 0.28);

    let uv = Rect::from_min_max(pos2(NAGA_UV_MIN.0, NAGA_UV_MIN.1), pos2(NAGA_UV_MAX.0, NAGA_UV_MAX.1));
    if let Some(tex) = top_tex {
        p.image(tex.id(), img_rect, uv, Color32::WHITE);
    }
    if let Some(ov) = overlay_tex {
        p.image(ov.id(), img_rect, uv, Color32::WHITE);
    }

    let mut action_req: Option<StageAction> = None;
    let mut hovered_btn: Option<MouseButton> = None;

    let mut anchors: Vec<(MouseButton, Pos2)> = Vec::new();
    for c in &NAGA_TOP_CALLOUTS {
        let nx = (c.norm.0 - NAGA_UV_MIN.0) / (NAGA_UV_MAX.0 - NAGA_UV_MIN.0);
        let ny = (c.norm.1 - NAGA_UV_MIN.1) / (NAGA_UV_MAX.1 - NAGA_UV_MIN.1);
        let pt = pos2(img_rect.left() + img_rect.width() * nx, img_rect.top() + img_rect.height() * ny);
        anchors.push((c.button, pt));
        let hit = Rect::from_center_size(pt, vec2(26.0, 26.0));
        let resp = ui.interact(hit, ui.scope_id().with(("naga_top_pt", c.button.display_name())), Sense::click());
        if resp.hovered() {
            hovered_btn = Some(c.button);
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            action_req = if obm.is_some() {
                mouse_button_to_bx(c.button).map(|button_id| StageAction::ObmButton {
                    button_id,
                    label: c.label.to_string(),
                })
            } else {
                Some(StageAction::HostTrigger(Trigger::Mouse { button: c.button }))
            };
        }
    }

    let left_items: Vec<&TopCallout> = NAGA_TOP_CALLOUTS.iter().filter(|c| c.left_side).collect();
    let right_items: Vec<&TopCallout> = NAGA_TOP_CALLOUTS.iter().filter(|c| !c.left_side).collect();
    let col_w = ((area.width() - img_w) * 0.34).clamp(130.0, 195.0);

    let mut label_rects: Vec<(MouseButton, Rect, bool, &'static str)> = Vec::new();
    let place_col = |items: &[&TopCallout], left: bool, out: &mut Vec<(MouseButton, Rect, bool, &'static str)>| {
        let step = 52.0;
        let total = (items.len().saturating_sub(1)) as f32 * step;
        let y0 = img_rect.center().y - total / 2.0 - 12.0;
        for (i, c) in items.iter().enumerate() {
            let y = y0 + i as f32 * step;
            let x = if left {
                (img_rect.left() - col_w - 76.0).max(area.left() + 10.0)
            } else {
                (img_rect.right() + 76.0).min(area.right() - col_w - 10.0)
            };
            out.push((c.button, Rect::from_min_size(pos2(x, y - 16.0), vec2(col_w, 32.0)), left, c.label));
        }
    };
    place_col(&left_items, true, &mut label_rects);
    place_col(&right_items, false, &mut label_rects);

    for (btn, r, _, label) in &label_rects {
        let resp = ui.interact(*r, ui.scope_id().with(("naga_top_lbl", btn.display_name())), Sense::click());
        if resp.hovered() {
            hovered_btn = Some(*btn);
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            action_req = if obm.is_some() {
                mouse_button_to_bx(*btn).map(|button_id| StageAction::ObmButton {
                    button_id,
                    label: (*label).to_string(),
                })
            } else {
                Some(StageAction::HostTrigger(Trigger::Mouse { button: *btn }))
            };
        }
    }

    for (btn, r, left, default_name) in &label_rects {
        let trig = Trigger::Mouse { button: *btn };
        let bound_text: Option<String> = if let Some(ctx) = obm {
            mouse_button_to_bx(*btn).and_then(|bx| {
                ctx.written
                    .get(&(ctx.layer_code, bx))
                    .filter(|a| !is_default_mouse_action(bx, ctx.layer_code, a))
                    .map(ondevice::action_label)
            })
        } else {
            mappings::bound_action(rules, &trig).map(|a| app.action_text(a))
        };
        let fl = flash == Some(&trig);
        let hov = hovered_btn == Some(*btn);
        let anchor = anchors.iter().find(|(b, _)| b == btn).map(|(_, p)| *p).unwrap_or(r.center());

        let line_col = if fl || hov {
            ACCENT
        } else if bound_text.is_some() {
            ACCENT_DIM
        } else {
            STROKE_HAIRLINE
        };
        let edge_x = if *left { r.right() } else { r.left() };
        let elbow_x = if *left { edge_x + 26.0 } else { edge_x - 26.0 };
        p.add(Shape::line(vec![anchor, pos2(elbow_x, r.center().y), pos2(edge_x, r.center().y)], Stroke::new(1.0, line_col)));
        if fl || hov {
            p.circle_stroke(anchor, 7.5, Stroke::new(1.4, ACCENT));
        }

        if hov {
            p.rect(*r, R_CONTROL, BG_CARD_HOVER, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        } else if bound_text.is_some() || fl {
            p.rect(*r, R_CONTROL, BG_DEEP, Stroke::new(1.0, ACCENT.gamma_multiply(0.5)), StrokeKind::Inside);
        }

        let align = if *left { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };
        let tx = if *left { r.right() - 8.0 } else { r.left() + 8.0 };
        if let Some(act) = bound_text {
            p.text(pos2(tx, r.top() + 9.0), align, *default_name, font_body(10.5), TEXT_DIM);
            let act_el = crate::ui::sidebar::elide(ui, &act, font_semibold(11.5), r.width() - 14.0);
            p.text(pos2(tx, r.top() + 23.0), align, act_el, font_semibold(11.5), ACCENT);
        } else {
            let label_col = if hov { TEXT_STRONG } else { TEXT_DIM };
            p.text(pos2(tx, r.center().y), align, *default_name, font_body(12.5), label_col);
        }
    }

    action_req
}

// ---------------------------------------------------------------------------
// Naga Trinity Side Plate Card (outside stage, standard #101010 card chrome)
// ---------------------------------------------------------------------------

/// Standard Naga Trinity 12-button side plate triggers (keys 1..9, 0, -, = on MI_02).
pub const TRINITY_12_KEYS: [KeyCode; 12] = [
    keys::KEY_1,
    keys::KEY_2,
    keys::KEY_3,
    keys::KEY_4,
    keys::KEY_5,
    keys::KEY_6,
    keys::KEY_7,
    keys::KEY_8,
    keys::KEY_9,
    keys::KEY_0,
    keys::KEY_MINUS,
    keys::KEY_EQUAL,
];

fn draw_naga_side_plate_card(
    ui: &mut Ui,
    app: &RustSynapseApp,
    plate: SidePlate,
    rules: &[MappingRule],
    flash: Option<&Trigger>,
    obm: Option<&ObmBindCtx<'_>>,
) -> Option<StageAction> {
    let items: Vec<(String, u8, Trigger)> = match plate {
        SidePlate::Twelve => TRINITY_12_KEYS
            .iter()
            .enumerate()
            .map(|(i, code)| (format!("Side {}", i + 1), 64 + i as u8, Trigger::Key { code: *code }))
            .collect(),
        SidePlate::Seven => TRINITY_12_KEYS[..7]
            .iter()
            .enumerate()
            .map(|(i, code)| (format!("Side {}", i + 1), 64 + i as u8, Trigger::Key { code: *code }))
            .collect(),
        SidePlate::Two => vec![
            ("Side 1 (Fwd)".into(), 4, Trigger::Mouse { button: MouseButton::X1 }),
            ("Side 2 (Back)".into(), 5, Trigger::Mouse { button: MouseButton::X2 }),
        ],
    };

    let (title, subtitle) = if let Some(ctx) = obm {
        let base = match plate {
            SidePlate::Twelve => "12-Button Thumb Grid",
            SidePlate::Seven => "7-Button Hex Wheel",
            SidePlate::Two => "2-Button Standard Grip",
        };
        (
            base,
            if ctx.layer_code == ButtonLayer::Hypershift.code() {
                "On-board Hypershift bindings — click any tile to assign"
            } else {
                "On-board Standard bindings — click any tile to remap"
            },
        )
    } else {
        match plate {
            SidePlate::Twelve => ("12-Button Thumb Grid", "Click any thumb button tile to assign a host remap"),
            SidePlate::Seven => ("7-Button Hex Wheel", "Click any hex wheel button tile to assign a host remap"),
            SidePlate::Two => ("2-Button Standard Grip", "Click a side button tile to assign a host remap"),
        }
    };

    let mut action_req: Option<StageAction> = None;
    widgets::card(ui, |ui| {
        widgets::card_header(ui, title, subtitle, |_| {});
        let avail_w = ui.available_width();
        let cols = match plate {
            SidePlate::Twelve => if avail_w >= 720.0 { 6 } else { 4 },
            SidePlate::Seven => if avail_w >= 720.0 { 7 } else { 4 },
            SidePlate::Two => 2,
        };
        let gap = 8.0;
        let tile_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).max(80.0);
        let tile_h = 52.0;

        egui::Grid::new(("naga_plate_card_grid", plate as u8))
            .spacing([gap, gap])
            .show(ui, |ui| {
                for (idx, (label, btn_id, trig)) in items.iter().enumerate() {
                    let fl = flash == Some(trig);
                    let (is_remapped, sub_text) = if let Some(ctx) = obm {
                        match ctx.written.get(&(ctx.layer_code, *btn_id)) {
                            Some(act) => {
                                let is_def = is_default_mouse_action(*btn_id, ctx.layer_code, act);
                                (!is_def, ondevice::action_label(act))
                            }
                            None => {
                                let def = if ctx.layer_code == ButtonLayer::Hypershift.code() {
                                    "Off".to_string()
                                } else {
                                    mappings::trigger_label(trig)
                                };
                                (false, def)
                            }
                        }
                    } else {
                        match mappings::bound_action(rules, trig) {
                            Some(a) => (true, app.action_text(a)),
                            None => (false, mappings::trigger_label(trig)),
                        }
                    };
                    let (rect, resp) = ui.allocate_exact_size(vec2(tile_w, tile_h), Sense::click());
                    if ui.is_rect_visible(rect) {
                        let p = ui.painter();
                        let hov = resp.hovered();
                        let fill = if fl {
                            ACCENT_DARK
                        } else if hov {
                            BG_CARD_HOVER
                        } else {
                            BG_APP
                        };
                        let border = if fl || hov || is_remapped { ACCENT } else { STROKE };
                        p.rect(rect, R_CONTROL, fill, Stroke::new(if fl || hov || is_remapped { 1.4 } else { 1.0 }, border), StrokeKind::Inside);

                        p.text(
                            pos2(rect.left() + 10.0, rect.top() + 15.0),
                            Align2::LEFT_CENTER,
                            label.to_uppercase(),
                            font_semibold(10.0),
                            TEXT_DIM,
                        );
                        let col = if is_remapped {
                            ACCENT
                        } else if hov {
                            TEXT_STRONG
                        } else {
                            TEXT
                        };
                        let sub_el = crate::ui::sidebar::elide(ui, &sub_text, font_semibold(12.0), rect.width() - 18.0);
                        p.text(pos2(rect.left() + 10.0, rect.top() + 34.0), Align2::LEFT_CENTER, sub_el, font_semibold(12.0), col);
                    }
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        action_req = if obm.is_some() {
                            Some(StageAction::ObmButton {
                                button_id: *btn_id,
                                label: label.clone(),
                            })
                        } else {
                            Some(StageAction::HostTrigger(trig.clone()))
                        };
                    }
                    if idx % cols == cols - 1 {
                        ui.end_row();
                    }
                }
            });
    });
    action_req
}

fn draw_naga_footer(
    ui: &mut Ui,
    rect: Rect,
    plate: &mut SidePlate,
    hypershift_view: &mut bool,
    thumbs: [Option<&TextureHandle>; 3],
) {
    let p = ui.painter_at(rect);
    let plates = [
        (SidePlate::Two, thumbs[0], "2-Button"),
        (SidePlate::Seven, thumbs[1], "7-Button"),
        (SidePlate::Twelve, thumbs[2], "12-Button"),
    ];
    let thumb_sz = 52.0;
    let gap = 16.0;
    let total_thumb_w = plates.len() as f32 * thumb_sz + (plates.len() - 1) as f32 * gap;
    let start_x = (rect.center().x - total_thumb_w / 2.0).max(rect.left());
    let thumb_top = rect.top() + 2.0;

    // Tight UV crop onto the side-plate buttons inside prd-sideview-{1,2,3}-3x.png
    let plate_uv = Rect::from_min_max(pos2(0.37, 0.36), pos2(0.69, 0.65));

    for (i, (pl, tex, caption)) in plates.iter().enumerate() {
        let r = Rect::from_min_size(pos2(start_x + i as f32 * (thumb_sz + gap), thumb_top), vec2(thumb_sz, thumb_sz));
        let hit_r = Rect::from_min_size(r.min, vec2(thumb_sz, thumb_sz + 18.0));
        let resp = ui.interact(hit_r, ui.scope_id().with(("plate_thumb", i)), Sense::click());
        let selected = *plate == *pl;
        p.rect(
            r,
            R_CONTROL,
            BG_APP,
            Stroke::new(if selected { 1.5 } else { 1.0 }, if selected { ACCENT } else if resp.hovered() { STROKE_STRONG } else { STROKE }),
            StrokeKind::Inside,
        );
        if let Some(t) = tex {
            p.image(t.id(), r.shrink(3.0), plate_uv, Color32::WHITE);
        } else {
            p.text(r.center(), Align2::CENTER_CENTER, pl.label(), font_semibold(10.0), TEXT);
        }
        if selected {
            let chk = pos2(r.right() - 8.0, r.bottom() - 8.0);
            p.circle_filled(chk, 5.5, ACCENT);
            widgets::paint_check(&p, Rect::from_center_size(chk, vec2(5.5, 5.5)), BG_BASE);
        }
        let cap_col = if selected { TEXT_STRONG } else if resp.hovered() { TEXT } else { TEXT_DIM };
        p.text(
            pos2(r.center().x, r.bottom() + 10.0),
            Align2::CENTER_CENTER,
            *caption,
            font_body(10.5),
            cap_col,
        );
        if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!("Switch to {caption} side plate")).clicked() {
            *plate = *pl;
        }
    }

    // Standard / Hypershift pill directly below the thumbnails+captions
    let pill_w = 180.0;
    let pill_rect = Rect::from_min_size(pos2(rect.center().x - pill_w / 2.0, thumb_top + thumb_sz + 24.0), vec2(pill_w, 28.0));
    p.rect(pill_rect, R_PILL, BG_DEEP, Stroke::new(1.0, STROKE_CONTROL), StrokeKind::Inside);
    let left_half = Rect::from_min_size(pill_rect.min, vec2(pill_w / 2.0, 28.0));
    let right_half = Rect::from_min_size(pos2(pill_rect.center().x, pill_rect.top()), vec2(pill_w / 2.0, 28.0));
    let r_std = ui.interact(left_half, ui.scope_id().with("naga_std"), Sense::click());
    let r_hyp = ui.interact(right_half, ui.scope_id().with("naga_hyp"), Sense::click());

    if r_std.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        *hypershift_view = false;
    }
    if r_hyp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Switch to Hypershift layer").clicked() {
        *hypershift_view = true;
    }

    if !*hypershift_view {
        p.rect_filled(left_half, R_PILL, ACCENT);
        p.text(left_half.center(), Align2::CENTER_CENTER, "Standard", font_semibold(11.5), BG_BASE);
        p.text(right_half.center(), Align2::CENTER_CENTER, "Hypershift", font_semibold(11.5), TEXT_DIM);
    } else {
        p.rect_filled(right_half, R_PILL, ACCENT);
        p.text(left_half.center(), Align2::CENTER_CENTER, "Standard", font_semibold(11.5), TEXT_DIM);
        p.text(right_half.center(), Align2::CENTER_CENTER, "Hypershift", font_semibold(11.5), BG_BASE);
    }
}

// ---------------------------------------------------------------------------
// Viper Mini Stage (real viper-mini.png + 7 button leader-line callouts)
// ---------------------------------------------------------------------------

const VIPER_CALLOUTS: [TopCallout; 7] = [
    TopCallout { button: MouseButton::Left, label: "Left Click", norm: (0.40, 0.25), left_side: true },
    TopCallout { button: MouseButton::X1, label: "Mouse Button 5 (Fwd)", norm: (0.31, 0.42), left_side: true },
    TopCallout { button: MouseButton::X2, label: "Mouse Button 4 (Back)", norm: (0.31, 0.51), left_side: true },
    TopCallout { button: MouseButton::Right, label: "Right Click", norm: (0.60, 0.25), left_side: false },
    TopCallout { button: MouseButton::WheelUp, label: "Scroll Up", norm: (0.50, 0.22), left_side: false },
    TopCallout { button: MouseButton::Middle, label: "Scroll Click", norm: (0.50, 0.26), left_side: false },
    TopCallout { button: MouseButton::WheelDown, label: "Scroll Down", norm: (0.50, 0.30), left_side: false },
];

fn draw_viper_stage(
    ui: &mut Ui,
    app: &RustSynapseApp,
    area: Rect,
    tex: Option<&TextureHandle>,
    rules: &[MappingRule],
    flash: Option<&Trigger>,
) -> Option<Trigger> {
    draw_single_mouse_with_callouts(ui, app, area, tex, &VIPER_CALLOUTS, rules, flash)
}

fn draw_generic_mouse_stage(
    ui: &mut Ui,
    app: &RustSynapseApp,
    area: Rect,
    rules: &[MappingRule],
    flash: Option<&Trigger>,
) -> Option<Trigger> {
    draw_single_mouse_with_callouts(ui, app, area, None, &VIPER_CALLOUTS, rules, flash)
}

fn draw_single_mouse_with_callouts(
    ui: &mut Ui,
    app: &RustSynapseApp,
    area: Rect,
    tex: Option<&TextureHandle>,
    callouts: &[TopCallout],
    rules: &[MappingRule],
    flash: Option<&Trigger>,
) -> Option<Trigger> {
    let img_h = area.height().min(430.0);
    let img_w = img_h * (900.0 / 1020.0);
    let img_rect = Rect::from_center_size(area.center(), vec2(img_w, img_h));
    let p = ui.painter_at(area);

    render::glow(&p, pos2(img_rect.center().x, img_rect.bottom() - 8.0), img_w * 0.45, img_h * 0.08, Color32::BLACK, 0.65);
    if let Some(t) = tex {
        p.image(t.id(), img_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        render::draw_device_render(&p, img_rect.shrink(16.0), rsyn_core::DeviceKind::Mouse, ACCENT);
    }

    let mut clicked: Option<Trigger> = None;
    let mut hovered_btn: Option<MouseButton> = None;
    let mut anchors: Vec<(MouseButton, Pos2)> = Vec::new();

    for c in callouts {
        let pt = pos2(img_rect.left() + img_rect.width() * c.norm.0, img_rect.top() + img_rect.height() * c.norm.1);
        anchors.push((c.button, pt));
        let hit = Rect::from_center_size(pt, vec2(28.0, 28.0));
        let resp = ui.interact(hit, ui.scope_id().with(("mouse_pt", c.button.display_name())), Sense::click());
        if resp.hovered() {
            hovered_btn = Some(c.button);
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = Some(Trigger::Mouse { button: c.button });
        }
    }

    let left_items: Vec<&TopCallout> = callouts.iter().filter(|c| c.left_side).collect();
    let right_items: Vec<&TopCallout> = callouts.iter().filter(|c| !c.left_side).collect();
    let col_w = ((area.width() - img_w) * 0.44).clamp(130.0, 210.0);

    let mut label_rects: Vec<(MouseButton, Rect, bool, &'static str)> = Vec::new();
    let place = |items: &[&TopCallout], left: bool, out: &mut Vec<(MouseButton, Rect, bool, &'static str)>| {
        let step = 58.0;
        let total = (items.len().saturating_sub(1)) as f32 * step;
        let y0 = area.center().y - total / 2.0;
        for (i, c) in items.iter().enumerate() {
            let y = y0 + i as f32 * step;
            let x = if left {
                (img_rect.left() - col_w - 48.0).max(area.left() + 8.0)
            } else {
                (img_rect.right() + 48.0).min(area.right() - col_w - 8.0)
            };
            out.push((c.button, Rect::from_min_size(pos2(x, y - 18.0), vec2(col_w, 38.0)), left, c.label));
        }
    };
    place(&left_items, true, &mut label_rects);
    place(&right_items, false, &mut label_rects);

    for (btn, r, _, _) in &label_rects {
        let resp = ui.interact(*r, ui.scope_id().with(("mouse_lbl", btn.display_name())), Sense::click());
        if resp.hovered() {
            hovered_btn = Some(*btn);
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = Some(Trigger::Mouse { button: *btn });
        }
    }

    for (btn, r, left, default_name) in &label_rects {
        let trig = Trigger::Mouse { button: *btn };
        let bound = mappings::bound_action(rules, &trig);
        let fl = flash == Some(&trig);
        let hov = hovered_btn == Some(*btn);
        let anchor = anchors.iter().find(|(b, _)| b == btn).map(|(_, p)| *p).unwrap_or(r.center());

        let line_col = if fl || hov { ACCENT } else if bound.is_some() { ACCENT_DIM } else { STROKE_HAIRLINE };
        let edge_x = if *left { r.right() } else { r.left() };
        let elbow_x = if *left { edge_x + 22.0 } else { edge_x - 22.0 };
        p.add(Shape::line(vec![anchor, pos2(elbow_x, r.center().y), pos2(edge_x, r.center().y)], Stroke::new(1.0, line_col)));
        if hov || fl {
            p.circle_stroke(anchor, 8.0, Stroke::new(1.3, ACCENT));
        }

        if hov {
            p.rect(*r, R_CONTROL, BG_CARD_HOVER, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        } else if bound.is_some() || fl {
            p.rect(*r, R_CONTROL, BG_DEEP, Stroke::new(1.0, ACCENT.gamma_multiply(0.5)), StrokeKind::Inside);
        }

        let align = if *left { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };
        let tx = if *left { r.right() - 10.0 } else { r.left() + 10.0 };
        if let Some(a) = bound {
            p.text(pos2(tx, r.top() + 11.0), align, *default_name, font_body(10.5), TEXT_DIM);
            let act = crate::ui::sidebar::elide(ui, &app.action_text(a), font_semibold(12.0), r.width() - 18.0);
            p.text(pos2(tx, r.top() + 26.0), align, act, font_semibold(12.0), ACCENT);
        } else {
            p.text(pos2(tx, r.center().y), align, *default_name, font_body(13.0), if hov { TEXT_STRONG } else { TEXT_DIM });
        }
    }

    clicked
}
