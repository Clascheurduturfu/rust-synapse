//! Synapse-style widget kit: buttons, pill tabs, pills, list rows,
//! chips, cards, dotted stage, toggles, sliders.

use egui::{
    Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, RichText, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::theme::*;

// ---------------------------------------------------------------------------
// Text helpers
// ---------------------------------------------------------------------------

pub fn section_label(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text.to_uppercase())
            .font(font_semibold(11.0))
            .extra_letter_spacing(1.2)
            .color(TEXT_MUTED),
    );
}

pub fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text).size(12.0).color(TEXT_DIM)
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text).size(11.5).color(TEXT_MUTED)
}

pub fn mono(text: impl Into<String>) -> RichText {
    RichText::new(text).monospace().size(11.5).color(TEXT_DIM)
}

pub fn field_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.5).color(TEXT_DIM));
}

// ---------------------------------------------------------------------------
// Dotted Synapse stage backdrop (seen in 18.32.39.png & 18.33.21.png)
// ---------------------------------------------------------------------------

pub fn paint_dotted_stage(p: &egui::Painter, rect: Rect) {
    p.rect_filled(rect, R_CARD, BG_DEEP);
    let step = 22.0;
    let dot_col = Color32::from_rgb(0x24, 0x24, 0x24);
    let mut y = rect.top() + 14.0;
    while y < rect.bottom() - 8.0 {
        let mut x = rect.left() + 14.0;
        while x < rect.right() - 8.0 {
            p.circle_filled(pos2(x, y), 1.0, dot_col);
            x += step;
        }
        y += step;
    }
    p.rect_stroke(rect, R_CARD, Stroke::new(1.0, STROKE), StrokeKind::Inside);
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Btn {
    Primary,
    Secondary,
    Danger,
    Warn,
    Ghost,
}

pub fn btn(ui: &mut Ui, kind: Btn, text: &str) -> Response {
    button_ex(ui, true, kind, text, false)
}

pub fn btn_enabled(ui: &mut Ui, enabled: bool, kind: Btn, text: &str) -> Response {
    button_ex(ui, enabled, kind, text, false)
}

pub fn btn_small(ui: &mut Ui, kind: Btn, text: &str) -> Response {
    button_ex(ui, true, kind, text, true)
}

pub fn button_ex(ui: &mut Ui, enabled: bool, kind: Btn, text: &str, small: bool) -> Response {
    let font = font_semibold(if small { 11.5 } else { 12.5 });
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, Color32::WHITE);
    let pad = if small { vec2(10.0, 4.0) } else { vec2(16.0, 7.0) };
    let min_w = if small || kind == Btn::Ghost { 0.0 } else { 84.0 };
    let size = vec2(
        (galley.size().x + pad.x * 2.0).max(min_w),
        (galley.size().y + pad.y * 2.0).max(if small { 22.0 } else { 30.0 }),
    );
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    if ui.is_rect_visible(rect) {
        let hovered = enabled && resp.hovered();
        let pressed = enabled && resp.is_pointer_button_down_on();
        let (fill, stroke, text_col) = button_colors(kind, enabled, hovered, pressed);
        let p = ui.painter();
        p.rect(rect, R_CONTROL, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
        let pos = rect.center() - galley.size() / 2.0;
        p.galley_with_override_text_color(pos, galley, text_col);
    }
    if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
}

fn button_colors(kind: Btn, enabled: bool, hovered: bool, pressed: bool) -> (Color32, Color32, Color32) {
    if !enabled {
        return match kind {
            Btn::Ghost => (Color32::TRANSPARENT, Color32::TRANSPARENT, TEXT_MUTED),
            _ => (BG_DEEP, STROKE, TEXT_MUTED),
        };
    }
    match kind {
        Btn::Primary => {
            let f = if pressed { ACCENT_PRESSED } else if hovered { ACCENT_HOVER } else { ACCENT };
            (f, f, BG_BASE)
        }
        Btn::Secondary => {
            if pressed {
                (BG_DEEP, ACCENT, ACCENT)
            } else if hovered {
                (BG_RAISED_HI, ACCENT, TEXT_STRONG)
            } else {
                (BG_RAISED, STROKE_STRONG, TEXT)
            }
        }
        Btn::Danger => {
            if pressed {
                (DANGER_DARK, DANGER_DARK, TEXT_STRONG)
            } else if hovered {
                (DANGER, DANGER, BG_BASE)
            } else {
                (Color32::TRANSPARENT, DANGER_DARK, DANGER)
            }
        }
        Btn::Warn => {
            if hovered || pressed {
                (WARN, WARN, BG_BASE)
            } else {
                (WARN.gamma_multiply(0.14), WARN, WARN)
            }
        }
        Btn::Ghost => {
            if hovered || pressed {
                (BG_RAISED, Color32::TRANSPARENT, TEXT_STRONG)
            } else {
                (Color32::TRANSPARENT, Color32::TRANSPARENT, TEXT_DIM)
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Edit,
    Delete,
    Close,
}

pub fn icon_btn(ui: &mut Ui, icon: Icon, tooltip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let danger = icon == Icon::Delete;
        let p = ui.painter();
        if hovered {
            p.rect_filled(rect, R_CONTROL, if danger { DANGER.gamma_multiply(0.18) } else { BG_RAISED_HI });
        }
        let col = match (hovered, danger) {
            (true, true) => DANGER,
            (true, false) => TEXT_STRONG,
            _ => TEXT_DIM,
        };
        paint_icon(p, rect.shrink(7.0), icon, col);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tooltip)
}

fn paint_icon(p: &egui::Painter, r: Rect, icon: Icon, col: Color32) {
    let s = Stroke::new(1.5, col);
    match icon {
        Icon::Edit => {
            let a = pos2(r.left() + 2.0, r.bottom() - 2.0);
            let b = pos2(r.right() - 1.0, r.top() + 1.0);
            p.line_segment([a, b], Stroke::new(3.0, col));
            p.line_segment([pos2(r.left(), r.bottom()), a], s);
            p.line_segment([pos2(r.left() + 1.0, r.bottom() + 0.5), pos2(r.center().x - 1.0, r.bottom() + 0.5)], Stroke::new(1.0, col));
        }
        Icon::Delete | Icon::Close => {
            p.line_segment([r.left_top(), r.right_bottom()], s);
            p.line_segment([r.right_top(), r.left_bottom()], s);
        }
    }
}

// ---------------------------------------------------------------------------
// Tabs, pills, list rows
// ---------------------------------------------------------------------------

/// Synapse 4 sub-tab strip: centered green pill for active tab (`CUSTOMIZE`),
/// plain uppercase text for inactive tabs (matching `18.32.39.png` & `18.32.59.png`).
pub fn tab_strip<T: PartialEq + Copy>(ui: &mut Ui, current: &mut T, tabs: &[(T, &str, bool, &str)]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (value, label, enabled, why) in tabs {
            let active = *current == *value;
            let text = label.to_uppercase();
            let galley = ui.painter().layout_no_wrap(text, font_semibold(11.5), Color32::WHITE);
            let size = vec2(galley.size().x + 28.0, 26.0);
            let (rect, resp) = ui.allocate_exact_size(size, if *enabled { Sense::click() } else { Sense::hover() });
            if ui.is_rect_visible(rect) {
                let p = ui.painter();
                let hovered = *enabled && resp.hovered();
                if active {
                    p.rect_filled(rect, R_PILL, if hovered { ACCENT_HOVER } else { ACCENT });
                    p.galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, BG_BASE);
                } else {
                    if hovered {
                        p.rect_filled(rect, R_PILL, BG_RAISED);
                    }
                    let col = if !*enabled {
                        TEXT_MUTED.gamma_multiply(0.6)
                    } else if hovered {
                        TEXT_STRONG
                    } else {
                        TEXT_DIM
                    };
                    p.galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, col);
                }
            }
            let resp = if *enabled {
                resp.on_hover_cursor(CursorIcon::PointingHand)
            } else if !why.is_empty() {
                resp.on_hover_text(*why)
            } else {
                resp
            };
            if *enabled && resp.clicked() && !active {
                *current = *value;
                changed = true;
            }
        }
    });
    changed
}

/// Rounded "pill" option (14 px radius): selected = solid green with dark text.
pub fn pill(ui: &mut Ui, selected: bool, text: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), font_semibold(12.0), Color32::WHITE);
    let size = vec2(galley.size().x + 24.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let (fill, stroke, col) = if selected {
            (if hovered { ACCENT_HOVER } else { ACCENT }, Color32::TRANSPARENT, BG_BASE)
        } else if hovered {
            (BG_RAISED, STROKE_STRONG, TEXT_STRONG)
        } else {
            (BG_DEEP, STROKE_CONTROL, TEXT)
        };
        let p = ui.painter();
        p.rect(rect, R_PILL, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
        p.galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, col);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn pill_value<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: &str) -> Response {
    let mut r = pill(ui, *current == value, text);
    if r.clicked() && *current != value {
        *current = value;
        r.mark_changed();
    }
    r
}

pub fn list_row(ui: &mut Ui, selected: bool, text: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if resp.hovered() {
            p.rect_filled(rect, R_CONTROL, BG_RAISED);
        } else if selected {
            p.rect_filled(rect, R_CONTROL, ACCENT_DARK.gamma_multiply(0.65));
        }
        let col = if selected { ACCENT } else if resp.hovered() { TEXT_STRONG } else { TEXT };
        p.text(pos2(rect.left() + 10.0, rect.center().y), Align2::LEFT_CENTER, text, font_body(13.0), col);
        if selected {
            paint_check(p, Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), Vec2::splat(10.0)), ACCENT);
        }
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn paint_check(p: &egui::Painter, r: Rect, col: Color32) {
    p.add(Shape::line(
        vec![
            pos2(r.left(), r.center().y),
            pos2(r.left() + r.width() * 0.38, r.bottom()),
            pos2(r.right(), r.top()),
        ],
        Stroke::new(2.0, col),
    ));
}

pub fn checkbox(ui: &mut Ui, value: &mut bool, text: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), font_body(12.5), Color32::WHITE);
    let size = vec2(16.0 + 6.0 + galley.size().x, 22.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *value = !*value;
        resp.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let b = Rect::from_min_size(pos2(rect.left(), rect.center().y - 8.0), Vec2::splat(16.0));
        if *value {
            p.rect_filled(b, 2.0, if resp.hovered() { ACCENT_HOVER } else { ACCENT });
            paint_check(p, b.shrink(4.0), BG_BASE);
        } else {
            p.rect(b, 2.0, BG_INPUT, Stroke::new(1.0, if resp.hovered() { ACCENT } else { STROKE_STRONG }), StrokeKind::Inside);
        }
        p.galley_with_override_text_color(
            pos2(b.right() + 6.0, rect.center().y - galley.size().y / 2.0),
            galley,
            if resp.hovered() { TEXT_STRONG } else { TEXT },
        );
    }
    resp
}

pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.15);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let off_col = if resp.hovered() { STROKE_STRONG } else { Color32::from_rgb(0x44, 0x44, 0x44) };
        let fill = lerp_color(off_col, if resp.hovered() { ACCENT_HOVER } else { ACCENT }, t);
        p.rect_filled(rect, 10.0, fill);
        let x = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), t);
        p.circle_filled(pos2(x, rect.center().y), 7.0, BG_BASE);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub fn slider(ui: &mut Ui, s: egui::Slider<'_>) -> Response {
    ui.scope(|ui| {
        let w = (ui.available_width() - 72.0).clamp(80.0, 240.0);
        ui.spacing_mut().slider_width = w;
        let v = ui.visuals_mut();
        v.selection.bg_fill = ACCENT;
        v.widgets.inactive.bg_fill = Color32::from_rgb(0x3A, 0x3A, 0x3A);
        v.widgets.inactive.fg_stroke = Stroke::new(2.0, ACCENT);
        v.widgets.hovered.bg_fill = STROKE_STRONG;
        v.widgets.hovered.fg_stroke = Stroke::new(2.0, ACCENT);
        v.widgets.active.bg_fill = BG_RAISED_HI;
        v.widgets.active.fg_stroke = Stroke::new(2.0, ACCENT);
        ui.add(s.trailing_fill(true))
    })
    .inner
}

pub fn spinner(ui: &mut Ui) -> Response {
    ui.add(egui::Spinner::new().size(14.0).color(ACCENT))
}

// ---------------------------------------------------------------------------
// Chips & dots
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(dead_code)]
pub enum Chip {
    Ok,
    Muted,
    Error,
    Warn,
    Info,
}

impl Chip {
    pub fn color(self) -> Color32 {
        match self {
            Chip::Ok => ACCENT,
            Chip::Muted => TEXT_DIM,
            Chip::Error => DANGER,
            Chip::Warn => WARN,
            Chip::Info => TEXT,
        }
    }
}

pub fn chip(ui: &mut Ui, kind: Chip, text: &str) -> Response {
    chip_ex(ui, kind, text, false)
}

pub fn chip_mono(ui: &mut Ui, kind: Chip, text: &str) -> Response {
    chip_ex(ui, kind, text, true)
}

fn chip_ex(ui: &mut Ui, kind: Chip, text: &str, mono: bool) -> Response {
    let col = kind.color();
    let font = if mono { FontId::monospace(11.0) } else { font_semibold(11.0) };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, col);
    let size = vec2(galley.size().x + 26.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let fill = if kind == Chip::Muted { BG_RAISED } else { col.gamma_multiply(0.13) };
        let stroke = if kind == Chip::Muted { STROKE_CONTROL } else { col.gamma_multiply(0.45) };
        p.rect(rect, 11.0, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
        p.circle_filled(pos2(rect.left() + 10.0, rect.center().y), 3.0, col);
        let tc = if kind == Chip::Muted { TEXT_DIM } else { col };
        p.galley_with_override_text_color(pos2(rect.left() + 17.0, rect.center().y - galley.size().y / 2.0), galley, tc);
    }
    resp
}

pub fn dot(ui: &mut Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(6.0, 8.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 2.0, color);
}

/// Subtle `#999999` status indicator with at most a 4px dot (obeys green budget).
pub fn status_dot_text(ui: &mut Ui, dot_color: Color32, text: &str, clickable: bool) -> Response {
    let font = font_body(12.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, TEXT_DIM);
    let size = vec2(12.0 + galley.size().x + 6.0, 22.0);
    let sense = if clickable { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.circle_filled(pos2(rect.left() + 4.0, rect.center().y), 2.0, dot_color);
        let col = if clickable && resp.hovered() { TEXT_STRONG } else { TEXT_DIM };
        p.galley_with_override_text_color(
            pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0),
            galley,
            col,
        );
    }
    if clickable {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Small crosshair/target identify icon button placed near a device render.
pub fn identify_stage_btn(ui: &mut Ui, stage_rect: Rect, armed: bool) -> Response {
    let btn_rect = Rect::from_min_size(pos2(stage_rect.right() - 40.0, stage_rect.top() + 12.0), vec2(28.0, 28.0));
    let resp = ui.interact(btn_rect, ui.scope_id().with("stage_identify_btn"), Sense::click());
    if ui.is_rect_visible(btn_rect) {
        let p = ui.painter();
        let hovered = resp.hovered();
        let (fill, stroke, icon_col) = if armed {
            (WARN.gamma_multiply(0.18), WARN, WARN)
        } else if hovered {
            (BG_RAISED_HI, STROKE_STRONG, TEXT_STRONG)
        } else {
            (BG_RAISED, STROKE_CONTROL, TEXT_DIM)
        };
        p.rect(btn_rect, R_CONTROL, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
        let c = btn_rect.center();
        let r = 6.0;
        p.circle_stroke(c, r, Stroke::new(1.3, icon_col));
        p.circle_filled(c, 1.8, icon_col);
        for (dx, dy) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
            p.line_segment(
                [pos2(c.x + dx * (r - 1.5), c.y + dy * (r - 1.5)), pos2(c.x + dx * (r + 2.5), c.y + dy * (r + 2.5))],
                Stroke::new(1.3, icon_col),
            );
        }
        if armed {
            let tag = "Press any control…";
            let g = p.layout_no_wrap(tag.into(), font_body(11.0), WARN);
            let tr = Rect::from_min_size(pos2(btn_rect.left() - g.size().x - 18.0, btn_rect.top() + 3.0), vec2(g.size().x + 12.0, 22.0));
            p.rect(tr, R_CONTROL, BG_DEEP, Stroke::new(1.0, WARN.gamma_multiply(0.6)), StrokeKind::Inside);
            p.galley(tr.center() - g.size() / 2.0, g, WARN);
        }
    }
    let tip = if armed {
        "Identifying active — press any physical button/key on this device, or click to stop"
    } else {
        "Press to identify — highlight whichever physical button or key you press"
    };
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}

// ---------------------------------------------------------------------------
// Containers
// ---------------------------------------------------------------------------

pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_DEEP)
        .corner_radius(R_CARD)
        .inner_margin(egui::Margin::same(18))
        .stroke(Stroke::new(1.0, STROKE))
}

pub fn card<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    card_frame()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui)
        })
        .inner
}

/// Card header: crisp uppercase title, optional subtitle below, right-aligned actions.
pub fn card_header(ui: &mut Ui, title: &str, subtitle: &str, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title.to_uppercase())
                .font(font_heading(14.5))
                .extra_letter_spacing(0.8)
                .color(TEXT_STRONG),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
    if !subtitle.is_empty() {
        ui.label(RichText::new(subtitle).size(12.0).color(TEXT_DIM));
    }
    ui.add_space(8.0);
}

pub fn page_header(ui: &mut Ui, title: &str, subtitle: &str, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new(title.to_uppercase())
                    .font(font_heading(22.0))
                    .extra_letter_spacing(1.0)
                    .color(TEXT_STRONG),
            );
            ui.add_space(-2.0);
            ui.label(RichText::new(subtitle).size(12.5).color(TEXT_DIM));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
    ui.add_space(12.0);
}

pub fn notice(ui: &mut Ui, color: Color32, text: &str) {
    let resp = egui::Frame::new()
        .fill(BG_DEEP)
        .corner_radius(R_CONTROL)
        .inner_margin(egui::Margin { left: 34, right: 12, top: 8, bottom: 8 })
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(text).size(12.5).color(TEXT)).wrap());
        })
        .response;
    let r = resp.rect;
    let p = ui.painter();
    p.rect_filled(
        Rect::from_min_size(r.min, vec2(3.0, r.height())),
        egui::CornerRadius { nw: R_CONTROL, sw: R_CONTROL, ne: 0, se: 0 },
        color,
    );
    let c = pos2(r.left() + 18.0, r.top() + 17.0);
    p.circle_stroke(c, 7.0, Stroke::new(1.4, color));
    p.text(c, Align2::CENTER_CENTER, if color == DANGER || color == WARN { "!" } else { "i" }, font_semibold(10.5), color);
    ui.add_space(4.0);
}

pub fn empty_state(ui: &mut Ui, title: &str, body: &str) {
    empty_state_ex(ui, title, body, false);
}

pub fn loading_state(ui: &mut Ui, title: &str, body: &str) {
    empty_state_ex(ui, title, body, true);
}

pub fn empty_state_content(ui: &mut Ui, title: &str, body: &str, loading: bool) {
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        let p = ui.painter();
        if loading {
            let t = ui.input(|i| i.time) as f32;
            p.circle_stroke(r.center(), 16.0, Stroke::new(2.0, STROKE));
            let pts: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = t * 4.0 + i as f32 / 16.0 * 1.6;
                    pos2(r.center().x + 16.0 * a.cos(), r.center().y + 16.0 * a.sin())
                })
                .collect();
            p.add(Shape::line(pts, Stroke::new(2.0, ACCENT)));
            ui.ctx().request_repaint();
        } else {
            p.circle_stroke(r.center(), 16.0, Stroke::new(1.5, STROKE_STRONG));
            p.line_segment([r.center() + vec2(-6.0, 0.0), r.center() + vec2(6.0, 0.0)], Stroke::new(1.5, STROKE_STRONG));
        }
        ui.add_space(6.0);
        ui.label(RichText::new(title).font(font_semibold(15.0)).color(TEXT_STRONG));
        ui.label(RichText::new(body).size(12.5).color(TEXT_DIM));
    });
}

fn empty_state_ex(ui: &mut Ui, title: &str, body: &str, loading: bool) {
    egui::Frame::new()
        .fill(BG_DEEP)
        .corner_radius(R_CARD)
        .inner_margin(egui::Margin::symmetric(24, 28))
        .stroke(Stroke::new(1.0, STROKE))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            empty_state_content(ui, title, body, loading);
        });
}

pub fn two_columns<T>(
    ui: &mut Ui,
    state: &mut T,
    left_frac: f32,
    gap: f32,
    left: impl FnOnce(&mut T, &mut Ui),
    right: impl FnOnce(&mut T, &mut Ui),
) {
    let avail = ui.available_rect_before_wrap();
    let lw = ((avail.width() - gap) * left_frac).floor();
    let rw = avail.width() - gap - lw;
    let lrect = Rect::from_min_size(avail.min, vec2(lw, avail.height()));
    let rrect = Rect::from_min_size(pos2(avail.min.x + lw + gap, avail.min.y), vec2(rw, avail.height()));
    let layout = egui::Layout::top_down(egui::Align::Min);
    let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(lrect).layout(layout));
    lui.set_width(lw);
    left(state, &mut lui);
    let mut rui = ui.new_child(egui::UiBuilder::new().max_rect(rrect).layout(layout));
    rui.set_width(rw);
    right(state, &mut rui);
    let h = lui.min_rect().height().max(rui.min_rect().height());
    ui.advance_cursor_after_rect(Rect::from_min_size(avail.min, vec2(avail.width(), h)));
}

pub fn form_row(ui: &mut Ui, label: &str, body: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(96.0, 28.0), Sense::hover());
        ui.painter().text(pos2(r.left(), r.center().y), Align2::LEFT_CENTER, label, font_body(12.5), TEXT_DIM);
        body(ui);
    });
}

pub fn kv(ui: &mut Ui, k: &str, v: RichText) {
    ui.label(RichText::new(k).size(12.0).color(TEXT_DIM));
    ui.label(v);
    ui.end_row();
}
