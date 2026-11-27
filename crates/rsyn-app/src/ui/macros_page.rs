//! Macros page: library list + frames table editor (add/remove rows, delay
//! editing) + record button (asks the engine via `StartMacroRecord`) +
//! delete.

use egui::{Align2, CursorIcon, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use rsyn_core::DeviceId;

use crate::app::RustSynapseApp;
use crate::engine_bridge::{Control, MacroAction, MacroFrame};
use crate::macros_store::{self, MacroDef};
use crate::theme::*;
use crate::ui::widgets::{self, Btn, Icon, empty_state, notice};

#[derive(Default)]
pub struct MacrosUi {
    pub selected: Option<usize>,
}

pub fn show(app: &mut RustSynapseApp, ui: &mut Ui) {
    widgets::page_header(ui, "Macros", "Record, edit and assign host-side macros", |_| {});

    widgets::two_columns(
        ui,
        app,
        0.36,
        20.0,
        |app, ui| library(app, ui),
        |app, ui| editor(app, ui),
    );

    let obm_macro_dev = app
        .razer_devices()
        .into_iter()
        .find(|d| {
            app.probe_of(&d.id)
                .and_then(|p| p.caps)
                .map(|c| c.macro_on_device)
                .unwrap_or(false)
        })
        .cloned();
    if let Some(dev) = obm_macro_dev {
        ui.add_space(12.0);
        let id = dev.id.clone();
        let mut st = app.ondevice_ui(&id);
        if !st.macros_queried && !st.macros_loading {
            st.macros_loading = true;
            crate::bg_worker::spawn_ondevice_macro_storage(app.bg_tx(), dev.clone());
        }
        crate::ui::ondevice_page::macro_storage_card(app, ui, &id, &Some(dev), &mut st);
        app.set_ondevice_ui(&id, st);
    }
}

fn library(app: &mut RustSynapseApp, ui: &mut Ui) {
    widgets::card(ui, |ui| {
        widgets::card_header(ui, "Library", &format!("{} macro(s)", app.macros.len()), |_| {});

        let mut select: Option<usize> = None;
        if app.macros.is_empty() {
            ui.label(RichText::new("No macros yet").font(font_semibold(13.0)).color(TEXT));
            ui.label(widgets::dim("Record one, or start from an empty macro."));
        } else {
            let h = (ui.available_height() - 120.0).clamp(120.0, 420.0);
            ScrollArea::vertical().id_salt("macro_library").max_height(h).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for (i, m) in app.macros.iter().enumerate() {
                    let selected = app.macros_ui.selected == Some(i);
                    if macro_row(ui, selected, m).clicked() {
                        select = Some(i);
                    }
                }
            });
        }
        if let Some(i) = select {
            app.macros_ui.selected = Some(i);
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            // Record: engine answers with MacroRecorded.
            match app.recording.clone() {
                Some((_, started)) => {
                    widgets::spinner(ui);
                    ui.label(RichText::new(format!("Recording… {}s", started.elapsed().as_secs())).font(font_semibold(12.5)).color(DANGER));
                    if widgets::btn_small(ui, Btn::Secondary, "Cancel recording").clicked() {
                        app.send_engine_control(Control::CancelMacroRecord, "cancel macro record");
                        app.recording = None;
                    }
                }
                None => {
                    if widgets::btn_small(ui, Btn::Primary, "● Record").clicked() {
                        // Recordings are attributed to the first Razer device.
                        let dev = app
                            .razer_devices()
                            .first()
                            .map(|d| d.id.clone())
                            .or_else(|| app.devices.first().map(|d| d.id.clone()));
                        if let Some(dev) = dev {
                            start_record(app, dev);
                        } else {
                            notice(ui, WARN, "Connect a device first (recordings are per-device).");
                        }
                    }
                }
            }
            if widgets::btn_small(ui, Btn::Secondary, "New empty macro").clicked() {
                let id = macros_store::next_macro_id(&app.macros);
                app.macros.push(MacroDef {
                    id,
                    name: format!("Macro #{}", app.macros.len() + 1),
                    frames: Vec::new(),
                });
                app.macros_ui.selected = Some(app.macros.len() - 1);
                app.persist_macros();
                let new_id = app.macros.last().unwrap().id.clone();
                app.sync_macro_to_engine(&new_id);
            }
            if let Some(i) = app.macros_ui.selected {
                if i < app.macros.len() {
                    let name = app.macros[i].name.clone();
                    if widgets::btn_small(ui, Btn::Danger, "Delete").clicked() {
                        app.macros.remove(i);
                        app.macros_ui.selected = None;
                        app.log_line(format!("deleted macro '{name}'"));
                        app.persist_macros();
                    }
                }
            }
        });
    });
}

fn macro_row(ui: &mut Ui, selected: bool, m: &MacroDef) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
    let p = ui.painter();
    let fill = if selected {
        ACCENT_DARK.gamma_multiply(0.55)
    } else if resp.hovered() {
        BG_CARD_HOVER
    } else {
        BG_APP
    };
    p.rect(rect, R_CONTROL, fill, Stroke::new(1.0, if selected { ACCENT } else { STROKE }), StrokeKind::Inside);
    if selected {
        p.rect_filled(egui::Rect::from_min_size(rect.min, vec2(3.0, rect.height())), 0.0, ACCENT);
    }
    let name = crate::ui::sidebar::elide(ui, &m.name, font_semibold(13.5), rect.width() - 24.0);
    p.text(pos2(rect.left() + 14.0, rect.top() + 15.0), Align2::LEFT_CENTER, name, font_semibold(13.5), if selected { TEXT_STRONG } else { TEXT });
    p.text(
        pos2(rect.left() + 14.0, rect.top() + 32.0),
        Align2::LEFT_CENTER,
        format!("{} frames · {} ms", m.frames.len(), m.duration_ms()),
        font_body(11.5),
        TEXT_MUTED,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn start_record(app: &mut RustSynapseApp, dev: DeviceId) {
    app.recording = Some((dev.clone(), std::time::Instant::now()));
    app.engine.send_control(Control::StartMacroRecord { device: dev });
    app.log_line("engine control: macro recording armed — press the trigger, record, then Esc or re-press to finish");
}

fn editor(app: &mut RustSynapseApp, ui: &mut Ui) {
    // Snapshot pattern again (frames are edited on a clone).
    let Some(idx) = app.macros_ui.selected else {
        empty_state(ui, "No macro selected", "Pick a macro in the library to edit its frames.");
        return;
    };
    if idx >= app.macros.len() {
        app.macros_ui.selected = None;
        return;
    }
    let mut macro_snap = app.macros[idx].clone();
    let mut remove: Option<usize> = None;
    let mut frames = macro_snap.frames.clone();

    widgets::card(ui, |ui| {
        widgets::card_header(ui, "Macro editor", "Frames play top to bottom; each delay runs before its action", |_| {});

        ui.horizontal(|ui| {
            widgets::field_label(ui, "Name");
            let before = macro_snap.name.clone();
            if ui
                .add(egui::TextEdit::singleline(&mut macro_snap.name).desired_width(220.0))
                .changed()
                && macro_snap.name != before
            {
                app.macros[idx].name = macro_snap.name.clone();
                app.persist_macros();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::chip(ui, widgets::Chip::Muted, &format!("{} ms total", macro_snap.duration_ms()));
                widgets::chip(ui, widgets::Chip::Muted, &format!("{} frames", macro_snap.frames.len()));
            });
        });
        ui.add_space(10.0);

        // Table header.
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            let hdr = |ui: &mut Ui, w: f32, t: &str| {
                ui.add_sized([w, 16.0], egui::Label::new(RichText::new(t).font(font_semibold(10.5)).extra_letter_spacing(1.0).color(TEXT_MUTED)));
            };
            hdr(ui, 34.0, "#");
            hdr(ui, (ui.available_width() - 190.0).max(120.0), "ACTION");
            hdr(ui, 120.0, "DELAY BEFORE");
        });

        if frames.is_empty() {
            ui.add_space(6.0);
            ui.label(widgets::dim("Empty macro — add frames below."));
        }

        let h = (ui.available_height() - 70.0).clamp(140.0, 520.0);
        ScrollArea::vertical().id_salt("frames_table").max_height(h).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            for (i, f) in frames.iter_mut().enumerate() {
                egui::Frame::new()
                    .fill(if i % 2 == 0 { egui::Color32::from_rgb(0x1A, 0x1A, 0x1A) } else { egui::Color32::from_rgb(0x1E, 0x1E, 0x1E) })
                    .corner_radius(R_CONTROL)
                    .inner_margin(egui::Margin::symmetric(10, 3))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.add_sized([34.0, 26.0], egui::Label::new(RichText::new(format!("{:02}", i + 1)).monospace().size(11.5).color(TEXT_MUTED)));
                            let w = (ui.available_width() - 160.0).max(120.0);
                            ui.add_sized(
                                [w, 26.0],
                                egui::Label::new(RichText::new(MacroDef::frame_summary(f)).font(font_semibold(12.5)).color(TEXT_STRONG)).truncate(),
                            );
                            let mut delay = f.delay_ms;
                            if ui
                                .add(egui::DragValue::new(&mut delay).range(0..=10_000).suffix(" ms").speed(1.0))
                                .changed()
                            {
                                f.delay_ms = delay;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if widgets::icon_btn(ui, Icon::Delete, "Remove frame").clicked() {
                                    remove = Some(i);
                                }
                            });
                        });
                    });
            }
        });

        if let Some(i) = remove {
            frames.remove(i);
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if widgets::btn_small(ui, Btn::Secondary, "+ Key down / up").clicked() {
                frames.push(MacroFrame { action: MacroAction::KeyDown(rsyn_core::keys::KEY_A), delay_ms: 50 });
                frames.push(MacroFrame { action: MacroAction::KeyUp(rsyn_core::keys::KEY_A), delay_ms: 50 });
            }
            if widgets::btn_small(ui, Btn::Secondary, "+ Mouse down / up").clicked() {
                frames.push(MacroFrame { action: MacroAction::MouseDown(rsyn_core::MouseButton::Left), delay_ms: 50 });
                frames.push(MacroFrame { action: MacroAction::MouseUp(rsyn_core::MouseButton::Left), delay_ms: 50 });
            }
        });
    });

    // Persist edits back.
    let mut changed = false;
    if let Some(m) = app.macros.get_mut(idx) {
        if m.frames != frames {
            m.frames = frames;
            changed = true;
        }
    }
    if changed {
        let name = app.macros[idx].name.clone();
        let id = app.macros[idx].id.clone();
        app.log_line(format!("macro '{name}' frames updated"));
        app.persist_macros();
        app.sync_macro_to_engine(&id);
    }
}
