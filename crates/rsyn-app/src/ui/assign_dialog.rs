//! Modal assignment editor: pick a trigger (or it is given — clicked zone /
//! key) and an action (disable / key / mouse / media / macro / launch app /
//! DPI stage). Shared by the device pages and the profile editor.

use egui::{RichText, ScrollArea, Ui};

use rsyn_core::keys::{self, KeyCode};
use rsyn_core::{Action, DeviceId, MediaKey, MouseButton, Trigger};

use crate::app::RustSynapseApp;
use crate::mappings;
use crate::theme::*;
use crate::ui::widgets::{self, Btn};

#[derive(Clone, Debug)]
pub enum ActionDraft {
    Disabled,
    Key { code: KeyCode },
    Mouse { button: MouseButton },
    Media { key: MediaKey },
    Macro { id: String },
    Launch { program: String, args: String },
    DpiStage { index: u8 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DraftKind {
    Disabled,
    Key,
    Mouse,
    Media,
    Macro,
    Launch,
    DpiStage,
}

impl ActionDraft {
    pub fn from_action(a: &Action) -> Self {
        match a {
            Action::Disabled => Self::Disabled,
            Action::Key { code } => Self::Key { code: *code },
            Action::Mouse { button } => Self::Mouse { button: *button },
            Action::Media { key } => Self::Media { key: *key },
            Action::Macro { id } => Self::Macro { id: id.clone() },
            Action::Launch { program, args } => Self::Launch {
                program: program.clone(),
                args: args.clone().unwrap_or_default(),
            },
            Action::DpiStage { index } => Self::DpiStage { index: *index },
        }
    }

    pub fn to_action(&self) -> Action {
        match self {
            Self::Disabled => Action::Disabled,
            Self::Key { code } => Action::Key { code: *code },
            Self::Mouse { button } => Action::Mouse { button: *button },
            Self::Media { key } => Action::Media { key: *key },
            Self::Macro { id } => Action::Macro { id: id.clone() },
            Self::Launch { program, args } => Action::Launch {
                program: program.trim().to_string(),
                args: {
                    let a = args.trim();
                    (!a.is_empty()).then(|| a.to_string())
                },
            },
            Self::DpiStage { index } => Action::DpiStage { index: *index },
        }
    }

    fn kind(&self) -> DraftKind {
        match self {
            Self::Disabled => DraftKind::Disabled,
            Self::Key { .. } => DraftKind::Key,
            Self::Mouse { .. } => DraftKind::Mouse,
            Self::Media { .. } => DraftKind::Media,
            Self::Macro { .. } => DraftKind::Macro,
            Self::Launch { .. } => DraftKind::Launch,
            Self::DpiStage { .. } => DraftKind::DpiStage,
        }
    }
}

pub const MOUSE_BUTTONS: [MouseButton; 9] = [
    MouseButton::Left,
    MouseButton::Right,
    MouseButton::Middle,
    MouseButton::X1,
    MouseButton::X2,
    MouseButton::WheelUp,
    MouseButton::WheelDown,
    MouseButton::TiltLeft,
    MouseButton::TiltRight,
];

pub const MEDIA_KEYS: [MediaKey; 7] = [
    MediaKey::PlayPause,
    MediaKey::Stop,
    MediaKey::Next,
    MediaKey::Prev,
    MediaKey::VolUp,
    MediaKey::VolDown,
    MediaKey::Mute,
];

/// Where a committed assignment goes: the device's live host table, the
/// profile editor draft, or directly to on-board hardware memory.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AssignDest {
    LiveDevice,
    Profile,
    OnDeviceMouse {
        profile_id: u8,
        button_id: u8,
        layer: rsyn_core::ButtonLayer,
    },
    OnDeviceKey {
        profile_id: u8,
        fw_id: u8,
        key_code: KeyCode,
        layer: rsyn_core::ButtonLayer,
    },
}

pub struct AssignDialog {
    pub device: DeviceId,
    /// `None` = new-rule mode (trigger picked inside the dialog).
    pub trigger: Option<Trigger>,
    pub draft: ActionDraft,
    pub obm_trigger_label: String,
    pub obm_draft: crate::ondevice::ActionDraft,
    pub obm_error: Option<String>,
    pub key_filter: String,
    pub trigger_key_filter: String,
    pub dest: AssignDest,
}

enum Outcome {
    Keep,
    Commit(Trigger, Action),
    CommitOnDevice(rsyn_core::DeviceAction),
    Cancel,
}

impl AssignDialog {
    pub fn new(device: DeviceId, trigger: Option<Trigger>, current: Option<&Action>) -> Self {
        Self {
            device,
            trigger,
            draft: current.map(ActionDraft::from_action).unwrap_or(ActionDraft::Disabled),
            obm_trigger_label: String::new(),
            obm_draft: crate::ondevice::ActionDraft::Off,
            obm_error: None,
            key_filter: String::new(),
            trigger_key_filter: String::new(),
            dest: AssignDest::LiveDevice,
        }
    }

    pub fn new_ondevice_mouse(
        device: DeviceId,
        label: impl Into<String>,
        profile_id: u8,
        button_id: u8,
        layer: rsyn_core::ButtonLayer,
        current: Option<&rsyn_core::DeviceAction>,
    ) -> Self {
        Self {
            device,
            trigger: None,
            draft: ActionDraft::Disabled,
            obm_trigger_label: label.into(),
            obm_draft: crate::ondevice::ActionDraft::from_written(current),
            obm_error: None,
            key_filter: String::new(),
            trigger_key_filter: String::new(),
            dest: AssignDest::OnDeviceMouse { profile_id, button_id, layer },
        }
    }

    pub fn new_ondevice_key(
        device: DeviceId,
        label: impl Into<String>,
        profile_id: u8,
        fw_id: u8,
        key_code: KeyCode,
        layer: rsyn_core::ButtonLayer,
        current: Option<&rsyn_core::DeviceAction>,
    ) -> Self {
        Self {
            device,
            trigger: None,
            draft: ActionDraft::Disabled,
            obm_trigger_label: label.into(),
            obm_draft: crate::ondevice::ActionDraft::from_written(current),
            obm_error: None,
            key_filter: String::new(),
            trigger_key_filter: String::new(),
            dest: AssignDest::OnDeviceKey { profile_id, fw_id, key_code, layer },
        }
    }

    fn show_ondevice(&mut self, stored_profile_ids: &[u8], ui: &mut Ui) -> Outcome {
        let mut outcome = Outcome::Keep;

        widgets::section_label(ui, "Trigger");
        ui.add_space(2.0);
        egui::Frame::new()
            .fill(BG_INPUT)
            .corner_radius(R_CONTROL)
            .stroke(egui::Stroke::new(1.0, STROKE_CONTROL))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(&self.obm_trigger_label).font(font_semibold(14.0)).color(TEXT_STRONG));
            });
        ui.add_space(12.0);

        widgets::section_label(ui, "On-Device Action");
        ui.add_space(2.0);
        let current_kind = self.obm_draft.kind();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for kind in crate::ondevice::ActionKind::ALL {
                if widgets::pill(ui, current_kind == kind, kind.label()).clicked() {
                    self.obm_draft = crate::ondevice::switch_kind(Some(&self.obm_draft), kind);
                    self.obm_error = None;
                }
            }
        });
        ui.add_space(10.0);

        egui::Frame::new()
            .fill(BG_APP)
            .corner_radius(R_CONTROL)
            .stroke(egui::Stroke::new(1.0, STROKE))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(180.0);
                ScrollArea::vertical()
                    .id_salt("assign_obm_params")
                    .max_height(240.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        crate::ui::ondevice_page::editor_params(
                            &mut self.key_filter,
                            stored_profile_ids,
                            ui,
                            &mut self.obm_draft,
                        );
                    });
            });

        if let Some(err) = &self.obm_error {
            ui.add_space(6.0);
            ui.label(RichText::new(err).size(12.0).color(DANGER));
        }

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if widgets::btn(ui, Btn::Secondary, "Reset to default").clicked() {
                if let Some(default_act) = default_action_for_dest(&self.dest) {
                    outcome = Outcome::CommitOnDevice(default_act);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::btn(ui, Btn::Primary, "Apply to device").clicked() {
                    match self.obm_draft.to_device_action() {
                        Ok(act) => {
                            let (_, data) = act.encode();
                            if data.len() > crate::ondevice::MAX_FN_DATA {
                                self.obm_error = Some(format!(
                                    "encoded fnData is {} bytes (max {})",
                                    data.len(),
                                    crate::ondevice::MAX_FN_DATA
                                ));
                            } else {
                                outcome = Outcome::CommitOnDevice(act);
                            }
                        }
                        Err(e) => self.obm_error = Some(e),
                    }
                }
                if widgets::btn(ui, Btn::Secondary, "Cancel").clicked() {
                    outcome = Outcome::Cancel;
                }
            });
        });

        outcome
    }

    fn show(&mut self, macros: &[(String, String)], has_dpi: bool, ui: &mut Ui) -> Outcome {
        let mut outcome = Outcome::Keep;

        // Trigger.
        widgets::section_label(ui, "Trigger");
        ui.add_space(2.0);
        match &self.trigger {
            Some(t) => {
                egui::Frame::new()
                    .fill(BG_INPUT)
                    .corner_radius(R_CONTROL)
                    .stroke(egui::Stroke::new(1.0, STROKE_CONTROL))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(mappings::trigger_long_label(t)).font(font_semibold(14.0)).color(TEXT_STRONG));
                    });
            }
            None => {
                ui.label(RichText::new("Pick the control to remap").size(12.5).color(TEXT_DIM));
                self.trigger_picker(ui);
            }
        }
        ui.add_space(12.0);

        // Action type pills.
        widgets::section_label(ui, "Action");
        ui.add_space(2.0);
        let kinds = [
            (DraftKind::Disabled, "Disable"),
            (DraftKind::Key, "Keyboard key"),
            (DraftKind::Mouse, "Mouse button"),
            (DraftKind::Media, "Multimedia"),
            (DraftKind::Macro, "Macro"),
            (DraftKind::Launch, "Launch app"),
            (DraftKind::DpiStage, "DPI stage"),
        ];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for (k, label) in kinds {
                if k == DraftKind::DpiStage && !has_dpi {
                    continue;
                }
                let selected = self.draft.kind() == k;
                if widgets::pill(ui, selected, label).clicked() {
                    self.draft = match k {
                        DraftKind::Disabled => ActionDraft::Disabled,
                        DraftKind::Key => ActionDraft::Key { code: keys::KEY_A },
                        DraftKind::Mouse => ActionDraft::Mouse { button: MouseButton::X1 },
                        DraftKind::Media => ActionDraft::Media { key: MediaKey::PlayPause },
                        DraftKind::Macro => ActionDraft::Macro {
                            id: macros.first().map(|(id, _)| id.clone()).unwrap_or_default(),
                        },
                        DraftKind::Launch => ActionDraft::Launch {
                            program: String::new(),
                            args: String::new(),
                        },
                        DraftKind::DpiStage => ActionDraft::DpiStage { index: 1 },
                    };
                }
            }
        });
        ui.add_space(10.0);

        // Action parameters (fixed-height panel so the dialog doesn't jump).
        egui::Frame::new()
            .fill(BG_APP)
            .corner_radius(R_CONTROL)
            .stroke(egui::Stroke::new(1.0, STROKE))
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(200.0);
                match &mut self.draft {
                    ActionDraft::Disabled => {
                        ui.label(RichText::new("The control will do nothing (suppressed by the engine).").color(TEXT_DIM));
                    }
                    ActionDraft::Key { code } => {
                        ui.horizontal(|ui| {
                            widgets::field_label(ui, "Target key");
                            ui.label(RichText::new(keys::key_display_name(*code)).font(font_semibold(13.0)).color(ACCENT));
                        });
                        ui.add_sized(
                            [ui.available_width(), 28.0],
                            egui::TextEdit::singleline(&mut self.key_filter).hint_text("Search keys…"),
                        );
                        ui.add_space(4.0);
                        let filter = self.key_filter.clone();
                        ScrollArea::vertical().id_salt("assign_key_list").max_height(150.0).auto_shrink([false, true]).show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            for code_opt in mappings::filtered_keys(&filter) {
                                let selected = *code == code_opt;
                                if widgets::list_row(ui, selected, &keys::key_display_name(code_opt)).clicked() {
                                    *code = code_opt;
                                }
                            }
                        });
                    }
                    ActionDraft::Mouse { button } => {
                        ui.horizontal(|ui| {
                            widgets::field_label(ui, "Target button");
                            egui::ComboBox::from_id_salt("assign_target_button")
                                .selected_text(button.display_name())
                                .width(180.0)
                                .show_ui(ui, |ui| {
                                    for b in MOUSE_BUTTONS {
                                        ui.selectable_value(button, b, b.display_name());
                                    }
                                });
                        });
                    }
                    ActionDraft::Media { key } => {
                        ui.horizontal(|ui| {
                            widgets::field_label(ui, "Multimedia key");
                            egui::ComboBox::from_id_salt("assign_media_key")
                                .selected_text(mappings::media_label(*key))
                                .width(180.0)
                                .show_ui(ui, |ui| {
                                    for m in MEDIA_KEYS {
                                        ui.selectable_value(key, m, mappings::media_label(m));
                                    }
                                });
                        });
                    }
                    ActionDraft::Macro { id } => {
                        if macros.is_empty() {
                            ui.label(
                                RichText::new("No macros yet — create one on the Macros page (recordings land there too).")
                                    .color(TEXT_DIM),
                            );
                        } else {
                            widgets::field_label(ui, "Macro");
                            ScrollArea::vertical().id_salt("assign_macro_list").max_height(160.0).auto_shrink([false, true]).show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                for (mid, name) in macros {
                                    if widgets::list_row(ui, mid == id, name).clicked() {
                                        *id = mid.clone();
                                    }
                                }
                            });
                        }
                    }
                    ActionDraft::Launch { program, args } => {
                        egui::Grid::new("assign_launch").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                            widgets::field_label(ui, "Program");
                            ui.add(egui::TextEdit::singleline(program).desired_width(300.0).hint_text(r"C:\Program Files\App\app.exe"))
                                .on_hover_text("Full path or command name");
                            ui.end_row();
                            widgets::field_label(ui, "Arguments");
                            ui.add(egui::TextEdit::singleline(args).desired_width(300.0).hint_text("--minimized (optional)"));
                            ui.end_row();
                        });
                    }
                    ActionDraft::DpiStage { index } => {
                        ui.horizontal(|ui| {
                            widgets::field_label(ui, "Switch to DPI stage");
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for i in 1..=5u8 {
                                widgets::pill_value(ui, index, i, &i.to_string());
                            }
                        });
                    }
                }
            });

        // Footer.
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if self.trigger.is_none() {
                ui.label(RichText::new("Pick a trigger first").size(12.0).color(TEXT_DIM));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::btn_enabled(ui, self.trigger.is_some(), Btn::Primary, "Assign").clicked() {
                    if let Some(t) = self.trigger.clone() {
                        let action = self.draft.to_action();
                        outcome = Outcome::Commit(t, action);
                    }
                }
                if widgets::btn(ui, Btn::Secondary, "Cancel").clicked() {
                    outcome = Outcome::Cancel;
                }
            });
        });

        outcome
    }

    fn trigger_picker(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            widgets::field_label(ui, "Mouse button");
            egui::ComboBox::from_id_salt("pick_mouse_trigger")
                .selected_text("Choose…")
                .width(160.0)
                .show_ui(ui, |ui| {
                    for b in MOUSE_BUTTONS {
                        let t = Trigger::Mouse { button: b };
                        if ui.selectable_label(false, b.display_name()).clicked() {
                            self.trigger = Some(t);
                        }
                    }
                });
        });
        ui.add_space(2.0);
        widgets::field_label(ui, "or a key");
        ui.add_sized(
            [ui.available_width(), 28.0],
            egui::TextEdit::singleline(&mut self.trigger_key_filter).hint_text("Search keys…"),
        );
        egui::Frame::new()
            .fill(BG_INPUT)
            .corner_radius(R_CONTROL)
            .inner_margin(egui::Margin::same(4))
            .show(ui, |ui| {
                ScrollArea::vertical().id_salt("trigger_key_list").max_height(120.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let filter = self.trigger_key_filter.clone();
                    for code in mappings::filtered_keys(&filter) {
                        let t = Trigger::Key { code };
                        if widgets::list_row(ui, false, &keys::key_display_name(code)).clicked() {
                            self.trigger = Some(t);
                        }
                    }
                });
            });
    }
}

pub fn default_action_for_dest(dest: &AssignDest) -> Option<rsyn_core::DeviceAction> {
    use rsyn_core::{ButtonLayer, DeviceAction};
    match dest {
        AssignDest::OnDeviceKey { fw_id, layer, .. } => {
            if *layer == ButtonLayer::Hypershift {
                Some(DeviceAction::Off)
            } else {
                Some(keys::default_key_action(*fw_id).unwrap_or(DeviceAction::Off))
            }
        }
        AssignDest::OnDeviceMouse { button_id, layer, .. } => {
            Some(crate::ondevice::default_mouse_action(*button_id, *layer))
        }
        _ => None,
    }
}

pub fn show_modal(app: &mut RustSynapseApp, ctx: &egui::Context) {
    let mut commit: Option<(DeviceId, Trigger, Action)> = None;
    let mut commit_obm: Option<(DeviceId, AssignDest, rsyn_core::DeviceAction)> = None;
    let mut close = false;

    if app.assign.is_some() {
        let macros: Vec<(String, String)> = app
            .macros
            .iter()
            .map(|m| (m.id.clone(), m.name.clone()))
            .collect();
        let device = app.assign.as_ref().unwrap().device.clone();
        let device_name = app.device_name(&device);
        let has_dpi = app
            .device_by_id(&device)
            .map(|dev| dev.kind == rsyn_core::DeviceKind::Mouse)
            .unwrap_or(false);
        let stored_profile_ids: Vec<u8> = app
            .ondevice_ui
            .get(&device)
            .and_then(|st| st.profiles.as_ref())
            .map(|s| s.ids.clone())
            .unwrap_or_default();
        let d = app.assign.as_mut().unwrap();
        let is_obm = matches!(
            d.dest,
            AssignDest::OnDeviceMouse { .. } | AssignDest::OnDeviceKey { .. }
        );
        let title = if is_obm || d.trigger.is_some() { "Assign control" } else { "New mapping" };
        let dest_note = match &d.dest {
            AssignDest::Profile => "profile rule — save the profile to persist",
            AssignDest::LiveDevice => "applied live to the host remap table",
            AssignDest::OnDeviceMouse { profile_id, .. }
            | AssignDest::OnDeviceKey { profile_id, .. } => {
                let _ = profile_id;
                "written directly to on-board hardware memory"
            }
        };
        let shadow = ctx.global_style().visuals.window_shadow;

        let modal = egui::Modal::new(egui::Id::unique("rsyn_assign_dialog"))
            .backdrop_color(egui::Color32::from_black_alpha(170))
            .frame(
                egui::Frame::new()
                    .fill(BG_DEEP)
                    .corner_radius(R_CARD)
                    .stroke(egui::Stroke::new(1.0, STROKE_STRONG))
                    .inner_margin(egui::Margin::same(22))
                    .shadow(shadow),
            )
            .show(ctx, |ui| {
                ui.set_width(if is_obm { 540.0 } else { 500.0 });
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(title.to_uppercase())
                                .font(font_heading(19.0))
                                .extra_letter_spacing(0.8)
                                .color(TEXT_STRONG),
                        );
                        ui.label(RichText::new(format!("{device_name} · {dest_note}")).size(12.0).color(TEXT_DIM));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        if widgets::icon_btn(ui, widgets::Icon::Close, "Close").clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(8.0);
                let out = if is_obm {
                    d.show_ondevice(&stored_profile_ids, ui)
                } else {
                    d.show(&macros, has_dpi, ui)
                };
                match out {
                    Outcome::Keep => {}
                    Outcome::Commit(t, a) => commit = Some((device.clone(), t, a)),
                    Outcome::CommitOnDevice(act) => {
                        commit_obm = Some((device.clone(), d.dest.clone(), act));
                    }
                    Outcome::Cancel => close = true,
                }
            });
        if modal.should_close() {
            close = true;
        }
    }

    if let Some((dev_id, dest, action)) = commit_obm {
        if let Some(dev) = app.device_by_id(&dev_id).cloned() {
            app.ondevice_ui_mut(&dev_id).remap_running = true;
            match dest {
                AssignDest::OnDeviceMouse { profile_id, button_id, layer } => {
                    crate::bg_worker::spawn_ondevice_apply_buttons(
                        app.bg_tx(),
                        dev,
                        Some(profile_id),
                        vec![(button_id, layer.code(), action)],
                    );
                }
                AssignDest::OnDeviceKey { profile_id, fw_id, key_code: _, layer } => {
                    crate::bg_worker::spawn_ondevice_apply_key(
                        app.bg_tx(),
                        dev,
                        profile_id,
                        fw_id,
                        layer.code(),
                        action,
                    );
                }
                _ => {}
            }
        }
        app.assign = None;
        return;
    }

    match commit {
        Some((dev, t, a)) => {
            match app.assign.as_ref().map(|d| &d.dest) {
                Some(AssignDest::Profile) => {
                    if let Some(profile) = app.profiles_ui.editing.as_mut() {
                        mappings::upsert_rule(&mut profile.mappings, t.clone(), a.clone());
                        app.profiles_ui.dirty = true;
                        app.log_line(format!(
                            "profile rule: {} -> {} (save the profile to persist)",
                            mappings::trigger_long_label(&t),
                            app.action_text(&a)
                        ));
                    }
                }
                _ => app.commit_assignment(&dev, t, a),
            }
            app.assign = None;
        }
        None if close => app.assign = None,
        None => {}
    }
}
