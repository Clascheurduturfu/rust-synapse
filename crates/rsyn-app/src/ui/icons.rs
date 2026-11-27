//! Monochrome line icons (sidebar, headers) — painter-drawn, no icon font.

use egui::{Color32, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

use rsyn_core::DeviceKind;

/// Device line icon centered in `rect`.
pub fn device_icon(p: &egui::Painter, rect: Rect, kind: DeviceKind, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let st = Stroke::new((s / 13.0).clamp(1.2, 2.2), color);
    match kind {
        DeviceKind::Mouse => {
            let body = Rect::from_center_size(c, vec2(s * 0.56, s * 0.9));
            p.rect_stroke(body, body.width() / 2.0, st, StrokeKind::Middle);
            let split = body.top() + body.height() * 0.42;
            p.line_segment([pos2(c.x, body.top()), pos2(c.x, split)], st);
            p.line_segment([pos2(body.left() + 1.0, split), pos2(body.right() - 1.0, split)], Stroke::new(st.width * 0.8, color));
        }
        DeviceKind::Keyboard => {
            let body = Rect::from_center_size(c, vec2(s * 0.98, s * 0.6));
            p.rect_stroke(body, s * 0.1, st, StrokeKind::Middle);
            let kx = body.width() / 6.0;
            for row in 0..2 {
                for col in 0..5 {
                    let x = body.left() + kx * (col as f32 + 1.0);
                    let y = body.top() + body.height() * (0.3 + row as f32 * 0.22);
                    p.circle_filled(pos2(x, y), st.width * 0.7, color);
                }
            }
            let y = body.top() + body.height() * 0.76;
            p.line_segment([pos2(body.left() + kx * 1.6, y), pos2(body.right() - kx * 1.6, y)], st);
        }
        DeviceKind::Headset => {
            let r = s * 0.36;
            let hc = pos2(c.x, c.y + s * 0.04);
            let arc: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let a = std::f32::consts::PI * (1.0 + i as f32 / 24.0);
                    pos2(hc.x + r * a.cos(), hc.y + r * a.sin())
                })
                .collect();
            p.add(Shape::line(arc, st));
            for sx in [-1.0, 1.0] {
                let cup = Rect::from_center_size(pos2(hc.x + sx * r, hc.y + s * 0.14), vec2(s * 0.2, s * 0.36));
                p.rect_stroke(cup, s * 0.07, st, StrokeKind::Middle);
            }
        }
        DeviceKind::Other => {
            let body = Rect::from_center_size(c, vec2(s * 0.7, s * 0.7));
            p.rect_stroke(body, s * 0.12, st, StrokeKind::Middle);
            p.circle_filled(c, st.width * 1.2, color);
        }
    }
}

/// Icons for the fixed (non-device) pages.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(dead_code)]
pub enum NavIcon {
    Dashboard,
    Macros,
    Profiles,
    About,
}

pub fn nav_icon(p: &egui::Painter, rect: Rect, which: NavIcon, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let st = Stroke::new((s / 13.0).clamp(1.2, 2.0), color);
    match which {
        NavIcon::Dashboard => {
            let cell = s * 0.36;
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let r = Rect::from_center_size(pos2(c.x + dx * cell * 0.62, c.y + dy * cell * 0.62), vec2(cell, cell));
                p.rect_stroke(r, 2.0, st, StrokeKind::Middle);
            }
        }
        NavIcon::Macros => {
            // Keycap with an "M" trace.
            let r = Rect::from_center_size(c, vec2(s * 0.84, s * 0.76));
            p.rect_stroke(r, s * 0.12, st, StrokeKind::Middle);
            let m = r.shrink2(vec2(r.width() * 0.26, r.height() * 0.3));
            p.add(Shape::line(
                vec![m.left_bottom(), m.left_top(), pos2(m.center().x, m.center().y + 1.0), m.right_top(), m.right_bottom()],
                st,
            ));
        }
        NavIcon::Profiles => {
            // Stacked cards.
            let back = Rect::from_center_size(pos2(c.x + s * 0.1, c.y - s * 0.12), vec2(s * 0.62, s * 0.5));
            let front = Rect::from_center_size(pos2(c.x - s * 0.08, c.y + s * 0.1), vec2(s * 0.62, s * 0.5));
            p.line_segment([pos2(back.left() + 2.0, back.top()), pos2(back.right(), back.top())], st);
            p.line_segment([pos2(back.right(), back.top()), pos2(back.right(), back.bottom() - 2.0)], st);
            p.rect_stroke(front, 2.5, st, StrokeKind::Middle);
        }
        NavIcon::About => {
            p.circle_stroke(c, s * 0.42, st);
            p.circle_filled(pos2(c.x, c.y - s * 0.17), st.width * 0.9, color);
            p.line_segment([pos2(c.x, c.y - s * 0.04), pos2(c.x, c.y + s * 0.22)], st);
        }
    }
}

/// Painter-drawn micro-SD / on-board memory chip icon inside `rect`.
pub fn sd_card_icon(p: &egui::Painter, rect: Rect, color: Color32) {
    let r = rect.shrink(1.0);
    let w = r.width();
    let h = r.height();
    let st = Stroke::new((w.min(h) / 10.5).clamp(1.0, 1.6), color);
    let cut_x = r.left() + w * 0.28;
    let cut_y = r.top() + h * 0.24;
    let pts = vec![
        pos2(cut_x, r.top()),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        pos2(r.left(), cut_y),
    ];
    p.add(Shape::closed_line(pts, st));
    // Two tiny contact pins near the top-right edge.
    let pin_top = r.top() + h * 0.22;
    let pin_bot = r.top() + h * 0.48;
    for frac in [0.56, 0.76] {
        let x = r.left() + w * frac;
        p.line_segment([pos2(x, pin_top), pos2(x, pin_bot)], st);
    }
}

/// Painter-drawn PC monitor icon inside `rect` (PC profile indicator).
pub fn pc_icon(p: &egui::Painter, rect: Rect, color: Color32) {
    let r = rect.shrink(1.0);
    let st = Stroke::new((r.width().min(r.height()) / 10.5).clamp(1.0, 1.5), color);
    let screen = Rect::from_min_max(r.min, pos2(r.right(), r.top() + r.height() * 0.72));
    p.rect_stroke(screen, 1.5, st, StrokeKind::Middle);
    let mid = r.center().x;
    p.line_segment(
        [pos2(mid, screen.bottom()), pos2(mid, r.bottom())],
        st,
    );
    p.line_segment(
        [pos2(mid - r.width() * 0.28, r.bottom()), pos2(mid + r.width() * 0.28, r.bottom())],
        st,
    );
}
