//! Shared assignment list panel (used by device pages and profile editor).

use egui::{Align2, ScrollArea, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use rsyn_core::{DeviceId, MappingRule, Trigger};

use crate::app::{FLASH_DURATION, RustSynapseApp};
use crate::engine_bridge::Control;
use crate::mappings;
use crate::theme::*;
use crate::ui::assign_dialog::AssignDialog;
use crate::ui::widgets::{self, Btn, Icon};

pub fn panel(app: &mut RustSynapseApp, ui: &mut Ui, id: &DeviceId, rules: &[MappingRule]) {
    widgets::card(ui, |ui| {
        let armed = app.identify_device.as_ref() == Some(id);
        let mut open_new = false;
        widgets::card_header(ui, "Active Assignments", "Host remaps — applied live by the input engine", |ui| {
            if widgets::btn_small(ui, Btn::Secondary, "+ Add mapping").clicked() {
                open_new = true;
            }
        });
        if open_new {
            app.assign = Some(AssignDialog::new(id.clone(), None, None));
        }
        if armed {
            widgets::notice(
                ui,
                WARN,
                &format!("Identify active — press any control on {} to highlight it.", app.device_name(id)),
            );
        }

        if rules.is_empty() {
            ui.add_space(6.0);
            widgets::empty_state_content(
                ui,
                "No active remaps",
                "Click any button or key on the device diagram above, or press + Add mapping.",
                false,
            );
            ui.add_space(6.0);
            return;
        }

        let h = ui.available_height();
        let max_h = if h.is_finite() && h > 180.0 { (h - 24.0).clamp(120.0, 420.0) } else { 260.0 };
        ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let mut remove: Option<Trigger> = None;
            let mut edit: Option<Trigger> = None;
            let flash = flash_for(app, id);
            for r in rules {
                let is_flash = flash.as_ref() == Some(&r.trigger);
                match rule_row(ui, app, r, is_flash) {
                    RowAction::None => {}
                    RowAction::Edit => edit = Some(r.trigger.clone()),
                    RowAction::Delete => remove = Some(r.trigger.clone()),
                }
            }
            if let Some(t) = remove {
                let updated = {
                    let rules_now = app.mappings.entry(id.clone()).or_default();
                    mappings::remove_rule(rules_now, &t);
                    rules_now.clone()
                };
                app.engine.send_control(Control::SetMappings { device: id.clone(), rules: updated });
                app.log_line(format!(
                    "cleared assignment {} on {}",
                    mappings::trigger_long_label(&t),
                    app.device_name(id)
                ));
            }
            if let Some(t) = edit {
                open_assign(app, id, &t);
            }
        });
    });
}

pub enum RowAction {
    None,
    Edit,
    Delete,
}

pub fn rule_row(ui: &mut Ui, app: &RustSynapseApp, r: &MappingRule, highlight: bool) -> RowAction {
    let mut out = RowAction::None;
    let row_h = 36.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
    let p = ui.painter();
    let fill = if highlight {
        ACCENT_DARK.gamma_multiply(0.7)
    } else if resp.hovered() {
        BG_CARD_HOVER
    } else {
        BG_APP
    };
    p.rect(rect, R_CONTROL, fill, Stroke::new(1.0, if highlight { ACCENT } else { STROKE }), StrokeKind::Inside);
    let trig = mappings::trigger_long_label(&r.trigger);
    let action = app.action_text(&r.action);
    let mid = rect.left() + rect.width() * 0.42;
    p.text(pos2(rect.left() + 12.0, rect.center().y), Align2::LEFT_CENTER, &trig, font_semibold(12.5), TEXT_STRONG);

    let ax = mid - 18.0;
    p.line_segment([pos2(ax, rect.center().y), pos2(ax + 10.0, rect.center().y)], Stroke::new(1.2, TEXT_MUTED));
    p.line_segment([pos2(ax + 6.0, rect.center().y - 3.5), pos2(ax + 10.0, rect.center().y)], Stroke::new(1.2, TEXT_MUTED));
    p.line_segment([pos2(ax + 6.0, rect.center().y + 3.5), pos2(ax + 10.0, rect.center().y)], Stroke::new(1.2, TEXT_MUTED));

    let act_col = if r.action == rsyn_core::Action::Disabled { TEXT_DIM } else { ACCENT };
    let act_w = rect.right() - 70.0 - mid;
    let act = crate::ui::sidebar::elide(ui, &action, font_body(12.5), act_w.max(40.0));
    p.text(pos2(mid, rect.center().y), Align2::LEFT_CENTER, act, font_body(12.5), act_col);

    let btns = egui::Rect::from_min_max(pos2(rect.right() - 62.0, rect.top()), rect.max);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(btns).layout(egui::Layout::left_to_right(egui::Align::Center)));
    child.spacing_mut().item_spacing.x = 2.0;
    if widgets::icon_btn(&mut child, Icon::Edit, "Edit assignment").clicked() {
        out = RowAction::Edit;
    }
    if widgets::icon_btn(&mut child, Icon::Delete, "Remove assignment").clicked() {
        out = RowAction::Delete;
    }
    if resp.hovered() && trig.len() > 28 {
        resp.on_hover_text(format!("{trig} -> {action}"));
    }
    out
}

pub fn open_assign(app: &mut RustSynapseApp, id: &DeviceId, trigger: &Trigger) {
    let current = mappings::bound_action(app.mappings.get(id).map(|v| v.as_slice()).unwrap_or(&[]), trigger).cloned();
    app.assign = Some(AssignDialog::new(id.clone(), Some(trigger.clone()), current.as_ref()));
}

pub fn flash_for(app: &RustSynapseApp, id: &DeviceId) -> Option<Trigger> {
    match &app.flash {
        Some((dev, trig, at)) if dev == id && at.elapsed() < FLASH_DURATION => Some(trig.clone()),
        _ => None,
    }
}
