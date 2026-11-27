//! Razer Synapse 4 look & feel — faithful palette from `docs/ref/00-colors.md`
//! and the five original Synapse reference screenshots:
//! - `#202020` main canvas surface (47–85% of every screenshot)
//! - `#101010` deep panels, cards, sub-headers, and input wells
//! - `#242424`–`#2C2C2C` elevated / hover surfaces
//! - `#000000` top navigation bar and dropdown voids
//! - `#44D62C` Razer green (`#55E73D` hover, `#3CBF27` pressed)
//! - `#CCCCCC` / `#999999` / `#707070` / `#FFFFFF` text ramp
//! - `#5D5D5D` / `#4A4A4A` control borders, `#FD8611` warn, `#FD4949` error
//! - 3 px control radius, 5 px card radius, 14 px pills.

use std::sync::Arc;

use egui::epaint::text::{FontData, FontDefinitions, FontTweak, VariationCoords};
use egui::{Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, Style, TextStyle};

// --- Razer green ------------------------------------------------------------
pub const ACCENT: Color32 = Color32::from_rgb(0x44, 0xD6, 0x2C);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0x55, 0xE7, 0x3D);
pub const ACCENT_PRESSED: Color32 = Color32::from_rgb(0x3C, 0xBF, 0x27);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(0x3E, 0xBD, 0x29);
pub const ACCENT_DARK: Color32 = Color32::from_rgb(0x20, 0x4C, 0x19);

// --- Surfaces (canonical Synapse hierarchy) ---------------------------------
/// Top module bar, dropdown menus, deepest void.
pub const BG_BASE: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);
/// Deep panels, cards, device stage, and input wells (#101010).
pub const BG_DEEP: Color32 = Color32::from_rgb(0x10, 0x10, 0x10);
/// Main page background (#202020 — the dominant Synapse canvas).
pub const BG_APP: Color32 = Color32::from_rgb(0x20, 0x20, 0x20);
/// Card / stage / well surface (#101010).
pub const BG_CARD: Color32 = Color32::from_rgb(0x10, 0x10, 0x10);
/// Hover / elevated surface (#242424).
pub const BG_CARD_HOVER: Color32 = Color32::from_rgb(0x24, 0x24, 0x24);
/// Raised controls (buttons, keycaps, pills — #242424 / #2C2C2C).
pub const BG_RAISED: Color32 = Color32::from_rgb(0x24, 0x24, 0x24);
pub const BG_RAISED_HI: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x2C);
/// Inputs sit in deep wells (#101010).
pub const BG_INPUT: Color32 = Color32::from_rgb(0x10, 0x10, 0x10);

// --- Lines -----------------------------------------------------------------
/// Card borders & hairlines (1px #2C2C2C).
pub const STROKE: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x2C);
/// Control borders (#5D5D5D).
pub const STROKE_CONTROL: Color32 = Color32::from_rgb(0x5D, 0x5D, 0x5D);
/// Canonical Synapse `#5D5D5D` border.
pub const STROKE_STRONG: Color32 = Color32::from_rgb(0x5D, 0x5D, 0x5D);
/// Hairline callout leader lines (#3A3A3A).
pub const STROKE_HAIRLINE: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x3A);

// --- Text -------------------------------------------------------------------
pub const TEXT_STRONG: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const TEXT: Color32 = Color32::from_rgb(0xCC, 0xCC, 0xCC);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x99, 0x99, 0x99);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x70, 0x70, 0x70);

// --- Status -----------------------------------------------------------------
pub const DANGER: Color32 = Color32::from_rgb(0xFD, 0x49, 0x49);
pub const DANGER_DARK: Color32 = Color32::from_rgb(0xC8, 0x32, 0x3C);
pub const WARN: Color32 = Color32::from_rgb(0xFD, 0x86, 0x11);

// --- Geometry ---------------------------------------------------------------
pub const R_CONTROL: u8 = 3;
pub const R_CARD: u8 = 5;
pub const R_PILL: u8 = 14;

// --- Font families ----------------------------------------------------------
pub const FAMILY_HEADING: &str = "rs-heading";
pub const FAMILY_SEMIBOLD: &str = "rs-semibold";

pub fn heading_family() -> FontFamily {
    FontFamily::Name(FAMILY_HEADING.into())
}
pub fn semibold_family() -> FontFamily {
    FontFamily::Name(FAMILY_SEMIBOLD.into())
}
/// Squared display face (titles, section headers) — Synapse's RazerF5 role.
pub fn font_heading(size: f32) -> FontId {
    FontId::new(size, heading_family())
}
/// Semibold UI text (names, buttons, tabs).
pub fn font_semibold(size: f32) -> FontId {
    FontId::new(size, semibold_family())
}
pub fn font_body(size: f32) -> FontId {
    FontId::proportional(size)
}

fn corner(n: u8) -> CornerRadius {
    n.into()
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        *style = synapse_style(style.clone());
    });
}

fn install_fonts(ctx: &egui::Context) {
    let mut defs = FontDefinitions::default();
    let dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
        .join("Fonts");
    let read = |file: &str| std::fs::read(dir.join(file)).ok();
    let with_axes = |bytes: Vec<u8>, axes: &[(&str, f32)]| -> Arc<FontData> {
        let tweak = FontTweak {
            coords: VariationCoords::new(axes.iter().copied()),
            ..Default::default()
        };
        Arc::new(FontData::from_owned(bytes).tweak(tweak))
    };

    let defaults_prop = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let defaults_mono = defs.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();

    let mut body: Vec<String> = Vec::new();
    let mut semi: Vec<String> = Vec::new();
    let mut head: Vec<String> = Vec::new();
    let mut mono: Vec<String> = Vec::new();

    if let Some(bytes) = read("SegUIVar.ttf") {
        defs.font_data.insert("rs-ui".into(), with_axes(bytes.clone(), &[("wght", 400.0), ("opsz", 10.5)]));
        defs.font_data.insert("rs-ui-semi".into(), with_axes(bytes, &[("wght", 600.0), ("opsz", 10.5)]));
        body.push("rs-ui".into());
        semi.push("rs-ui-semi".into());
    } else {
        if let Some(bytes) = read("segoeui.ttf") {
            defs.font_data.insert("rs-ui".into(), Arc::new(FontData::from_owned(bytes)));
            body.push("rs-ui".into());
        }
        if let Some(bytes) = read("seguisb.ttf").or_else(|| read("segoeuib.ttf")) {
            defs.font_data.insert("rs-ui-semi".into(), Arc::new(FontData::from_owned(bytes)));
            semi.push("rs-ui-semi".into());
        }
    }
    if let Some(bytes) = read("bahnschrift.ttf") {
        defs.font_data.insert("rs-display".into(), with_axes(bytes, &[("wght", 600.0), ("wdth", 100.0)]));
        head.push("rs-display".into());
    }
    if let Some(bytes) = read("CascadiaMono.ttf").or_else(|| read("consola.ttf")) {
        defs.font_data.insert("rs-mono".into(), Arc::new(FontData::from_owned(bytes)));
        mono.push("rs-mono".into());
    }

    let chain = |first: &[String], then: &[String], tail: &[String]| -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for n in first.iter().chain(then).chain(tail) {
            if !v.contains(n) {
                v.push(n.clone());
            }
        }
        v
    };
    defs.families.insert(FontFamily::Proportional, chain(&body, &[], &defaults_prop));
    defs.families.insert(semibold_family(), chain(&semi, &body, &defaults_prop));
    defs.families.insert(heading_family(), chain(&head, &semi, &chain(&body, &[], &defaults_prop)));
    defs.families.insert(FontFamily::Monospace, chain(&mono, &[], &defaults_mono));

    ctx.set_fonts(defs);
}

pub fn synapse_style(mut style: Style) -> Style {
    style.text_styles = [
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Body, FontId::proportional(13.5)),
        (TextStyle::Button, FontId::proportional(13.0)),
        (TextStyle::Heading, font_heading(20.0)),
        (TextStyle::Monospace, FontId::monospace(12.0)),
    ]
    .into();

    let v = &mut style.visuals;
    v.dark_mode = true;
    v.override_text_color = None;
    v.window_fill = BG_APP;
    v.panel_fill = BG_APP;
    v.extreme_bg_color = BG_INPUT;
    v.faint_bg_color = BG_CARD_HOVER;
    v.code_bg_color = BG_INPUT;
    v.window_stroke = Stroke::new(1.0, STROKE);
    v.window_corner_radius = corner(R_CARD);
    v.menu_corner_radius = corner(R_CONTROL);
    v.window_shadow = egui::epaint::Shadow {
        offset: [0, 10],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(210),
    };
    v.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(180),
    };
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARN;
    v.error_fg_color = DANGER;
    v.slider_trailing_fill = true;
    v.text_cursor.stroke = Stroke::new(2.0, ACCENT);
    v.striped = false;
    v.indent_has_left_vline = false;

    let set = |w: &mut egui::style::WidgetVisuals, bg: Color32, weak: Color32, stroke: Color32, fg: Color32| {
        w.bg_fill = bg;
        w.weak_bg_fill = weak;
        w.bg_stroke = Stroke::new(1.0, stroke);
        w.fg_stroke = Stroke::new(1.0, fg);
        w.corner_radius = corner(R_CONTROL);
        w.expansion = 0.0;
    };
    set(&mut v.widgets.noninteractive, BG_CARD, BG_CARD, STROKE, TEXT);
    set(&mut v.widgets.inactive, BG_INPUT, BG_RAISED, STROKE_CONTROL, TEXT);
    set(&mut v.widgets.hovered, BG_CARD_HOVER, BG_RAISED_HI, STROKE_STRONG, TEXT_STRONG);
    set(&mut v.widgets.active, BG_DEEP, BG_RAISED_HI, ACCENT, ACCENT);
    set(&mut v.widgets.open, BG_DEEP, BG_RAISED_HI, ACCENT, TEXT_STRONG);

    v.selection.bg_fill = ACCENT_DARK;
    v.selection.stroke = Stroke::new(1.0, ACCENT);

    let s = &mut style.spacing;
    s.item_spacing = egui::vec2(8.0, 7.0);
    s.button_padding = egui::vec2(12.0, 5.0);
    s.interact_size = egui::vec2(40.0, 28.0);
    s.window_margin = Margin::same(18);
    s.menu_margin = Margin::same(6);
    s.icon_width = 16.0;
    s.icon_width_inner = 9.0;
    s.icon_spacing = 6.0;
    s.indent = 18.0;
    s.slider_width = 180.0;
    s.combo_width = 140.0;
    s.scroll = egui::style::ScrollStyle::thin();

    style.interaction.tooltip_delay = 0.25;
    style
}
