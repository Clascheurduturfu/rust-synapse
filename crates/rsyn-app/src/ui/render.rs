//! Synapse-style device "renders": dark, softly shaded silhouettes with a
//! Chroma under-glow, drawn with vertex-colored meshes (egui has no blur or
//! gradients, so soft light = radial alpha fans).

use std::f32::consts::TAU;

use egui::epaint::Mesh;
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

use rsyn_core::DeviceKind;

pub const SHELL_HI: Color32 = Color32::from_rgb(0x2E, 0x2E, 0x2E);
pub const SHELL_LO: Color32 = Color32::from_rgb(0x12, 0x12, 0x12);
pub const SHELL_EDGE: Color32 = Color32::from_rgb(0x3C, 0x3C, 0x3C);

/// Soft elliptical light (alpha falls off to the rim).
pub fn glow(p: &Painter, center: Pos2, rx: f32, ry: f32, color: Color32, strength: f32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color.gamma_multiply(strength));
    let n = 48u32;
    for i in 0..n {
        let a = i as f32 / n as f32 * TAU;
        mesh.colored_vertex(pos2(center.x + rx * a.cos(), center.y + ry * a.sin()), Color32::TRANSPARENT);
    }
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    p.add(Shape::mesh(mesh));
}

/// Fill a star-shaped polygon with a radial gradient from `center`.
pub fn gradient_poly(p: &Painter, pts: &[Pos2], center: Pos2, inner: Color32, outer: Color32) {
    if pts.len() < 3 {
        return;
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, inner);
    for &pt in pts {
        mesh.colored_vertex(pt, outer);
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    p.add(Shape::mesh(mesh));
}

#[allow(dead_code)]
pub fn centroid(pts: &[Pos2]) -> Pos2 {
    let n = pts.len().max(1) as f32;
    let s = pts.iter().fold(vec2(0.0, 0.0), |acc, p| acc + p.to_vec2());
    (s / n).to_pos2()
}

/// Top-down gaming-mouse outline inside `body` (narrow nose, wide palm).
pub fn mouse_outline(body: Rect) -> Vec<Pos2> {
    let c = body.center();
    let a = body.width() / 2.0;
    let b = body.height() / 2.0;
    (0..72)
        .map(|i| {
            let th = i as f32 / 72.0 * TAU;
            let (s, co) = th.sin_cos();
            let y = -b * co.signum() * co.abs().powf(0.85);
            let taper = 0.80 + 0.20 * ((y / b) + 1.0) / 2.0;
            let x = a * s.signum() * s.abs().powf(0.75) * taper;
            pos2(c.x + x, c.y + y)
        })
        .collect()
}

/// Sutherland–Hodgman clip of a polygon against an axis-aligned half-plane.
/// `x_axis`: clip on x (else y); keeps points with coord <= value when
/// `keep_less`, else >= value.
pub fn clip(poly: &[Pos2], x_axis: bool, value: f32, keep_less: bool) -> Vec<Pos2> {
    let coord = |p: &Pos2| if x_axis { p.x } else { p.y };
    let inside = |p: &Pos2| if keep_less { coord(p) <= value } else { coord(p) >= value };
    let mut out = Vec::new();
    for i in 0..poly.len() {
        let cur = poly[i];
        let prev = poly[(i + poly.len() - 1) % poly.len()];
        let (ci, pi) = (inside(&cur), inside(&prev));
        if ci != pi {
            let t = (value - coord(&prev)) / (coord(&cur) - coord(&prev));
            out.push(prev + (cur - prev) * t);
        }
        if ci {
            out.push(cur);
        }
    }
    out
}

#[allow(dead_code)]
pub fn bounds(pts: &[Pos2]) -> Rect {
    let mut r = Rect::NOTHING;
    for p in pts {
        r.extend_with(*p);
    }
    r
}

/// Big decorative render for cards / headers.
pub fn draw_device_render(p: &Painter, rect: Rect, kind: DeviceKind, light: Color32) {
    match kind {
        DeviceKind::Mouse => draw_mouse(p, rect, light),
        DeviceKind::Keyboard => draw_keyboard(p, rect, light),
        DeviceKind::Headset => draw_headset(p, rect, light),
        DeviceKind::Other => draw_other(p, rect, light),
    }
}

fn draw_mouse(p: &Painter, rect: Rect, light: Color32) {
    let h = rect.height() * 0.86;
    let w = (h * 0.58).min(rect.width() * 0.8);
    let body = Rect::from_center_size(rect.center(), vec2(w, h));
    glow(p, pos2(body.center().x, body.bottom() - h * 0.06), w * 0.95, h * 0.22, light, 0.30);
    let outline = mouse_outline(body);
    gradient_poly(p, &outline, pos2(body.center().x, body.top() + h * 0.35), SHELL_HI, SHELL_LO);
    p.add(Shape::closed_line(outline.clone(), Stroke::new(1.2, SHELL_EDGE)));
    let split = body.top() + h * 0.40;
    let cx = body.center().x;
    p.line_segment([pos2(cx, body.top() + 2.0), pos2(cx, split)], Stroke::new(1.6, Color32::from_rgb(0x08, 0x08, 0x08)));
    let left_edge = clip(&outline, false, split, false);
    if let (Some(l), Some(r)) = (
        left_edge.iter().map(|p| p.x).reduce(f32::min),
        left_edge.iter().map(|p| p.x).reduce(f32::max),
    ) {
        p.line_segment([pos2(l + 3.0, split), pos2(r - 3.0, split)], Stroke::new(1.2, Color32::from_rgb(0x0A, 0x0A, 0x0A)));
    }
    let wheel = Rect::from_center_size(pos2(cx, body.top() + h * 0.2), vec2(w * 0.11, h * 0.14));
    p.rect_filled(wheel, w * 0.05, Color32::from_rgb(0x0C, 0x0C, 0x0C));
    p.rect_stroke(wheel, w * 0.05, Stroke::new(1.0, light.gamma_multiply(0.55)), egui::StrokeKind::Inside);
    // Logo light on the palm.
    let logo = pos2(cx, body.top() + h * 0.70);
    glow(p, logo, w * 0.22, w * 0.22, light, 0.45);
    p.circle_stroke(logo, w * 0.07, Stroke::new(1.4, light.gamma_multiply(0.9)));
}

fn draw_keyboard(p: &Painter, rect: Rect, light: Color32) {
    let w = rect.width() * 0.92;
    let h = (w * 0.36).min(rect.height() * 0.8);
    let w = w.min(h / 0.36);
    let plate = Rect::from_center_size(rect.center(), vec2(w, h));
    glow(p, pos2(plate.center().x, plate.bottom()), w * 0.62, h * 0.32, light, 0.28);
    let pts = rounded_rect_pts(plate, h * 0.08);
    gradient_poly(p, &pts, pos2(plate.center().x, plate.top() + h * 0.3), Color32::from_rgb(0x26, 0x26, 0x26), SHELL_LO);
    p.add(Shape::closed_line(pts, Stroke::new(1.2, SHELL_EDGE)));
    let inner = plate.shrink2(vec2(w * 0.035, h * 0.1));
    let rows = 6;
    let cols = 18;
    let kw = inner.width() / cols as f32;
    let kh = inner.height() / rows as f32;
    for r in 0..rows {
        let mut x = inner.left();
        let mut col = 0;
        while col < cols {
            let span = if r == 5 && col == 4 { 6 } else { 1 };
            if !(r == 0 && (col == 1 || col == 14)) {
                let key = Rect::from_min_size(pos2(x, inner.top() + r as f32 * kh), vec2(kw * span as f32, kh)).shrink(kw * 0.09);
                p.rect_filled(key, 1.5, Color32::from_rgb(0x1C, 0x1C, 0x1C));
                p.rect_filled(Rect::from_min_max(key.min, pos2(key.max.x, key.max.y - key.height() * 0.22)), 1.5, Color32::from_rgb(0x29, 0x29, 0x29));
                p.line_segment([key.left_bottom(), key.right_bottom()], Stroke::new(1.0, light.gamma_multiply(0.35)));
            }
            x += kw * span as f32;
            col += span;
        }
    }
}

fn draw_headset(p: &Painter, rect: Rect, light: Color32) {
    let s = rect.width().min(rect.height() * 1.05);
    let c = pos2(rect.center().x, rect.center().y + s * 0.02);
    let r = s * 0.34;
    glow(p, pos2(c.x, c.y + s * 0.34), s * 0.5, s * 0.1, light, 0.25);
    let band = |rad: f32| -> Vec<Pos2> {
        (0..=40)
            .map(|i| {
                let a = std::f32::consts::PI * (1.0 + i as f32 / 40.0);
                pos2(c.x + rad * a.cos(), c.y + rad * a.sin() * 1.08)
            })
            .collect()
    };
    p.add(Shape::line(band(r), Stroke::new(s * 0.075, Color32::from_rgb(0x1E, 0x1E, 0x1E))));
    p.add(Shape::line(band(r), Stroke::new(1.2, SHELL_EDGE)));
    p.add(Shape::line(band(r - s * 0.03), Stroke::new(1.0, Color32::from_rgb(0x30, 0x30, 0x30))));
    for sx in [-1.0f32, 1.0] {
        let cc = pos2(c.x + sx * r, c.y + s * 0.13);
        let cup = Rect::from_center_size(cc, vec2(s * 0.24, s * 0.4));
        let pts = rounded_rect_pts(cup, s * 0.1);
        gradient_poly(p, &pts, cc - vec2(0.0, s * 0.06), SHELL_HI, SHELL_LO);
        p.add(Shape::closed_line(pts, Stroke::new(1.2, SHELL_EDGE)));
        glow(p, cc, s * 0.14, s * 0.2, light, 0.35);
        p.circle_stroke(cc, s * 0.075, Stroke::new(1.6, light.gamma_multiply(0.9)));
    }
}

fn draw_other(p: &Painter, rect: Rect, light: Color32) {
    let s = rect.width().min(rect.height()) * 0.6;
    let r = Rect::from_center_size(rect.center(), vec2(s, s * 0.7));
    glow(p, pos2(r.center().x, r.bottom()), s * 0.7, s * 0.18, light, 0.25);
    let pts = rounded_rect_pts(r, s * 0.1);
    gradient_poly(p, &pts, r.center(), SHELL_HI, SHELL_LO);
    p.add(Shape::closed_line(pts, Stroke::new(1.2, SHELL_EDGE)));
}

/// Polygon approximation of a rounded rectangle (for gradient fills).
pub fn rounded_rect_pts(r: Rect, rad: f32) -> Vec<Pos2> {
    let rad = rad.min(r.width() / 2.0).min(r.height() / 2.0);
    let corners = [
        (pos2(r.right() - rad, r.top() + rad), -0.25),
        (pos2(r.right() - rad, r.bottom() - rad), 0.0),
        (pos2(r.left() + rad, r.bottom() - rad), 0.25),
        (pos2(r.left() + rad, r.top() + rad), 0.5),
    ];
    let mut v = Vec::new();
    for (c, start) in corners {
        for i in 0..=6 {
            let a = (start + i as f32 / 6.0 * 0.25) * TAU;
            v.push(pos2(c.x + rad * a.cos(), c.y + rad * a.sin()));
        }
    }
    v
}
