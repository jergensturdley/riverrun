// Colours, type, drawn icons and the handful of controls every view is made of.

use eframe::egui;
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align2, Color32, FontFamily, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

// ---------- palette ----------

/// Green means files are flowing, ochre means they wait, brick means it went wrong.
pub struct Palette {
    pub bg: Color32,
    pub side: Color32,
    /// fields and menus
    pub raised: Color32,
    pub hover: Color32,
    pub selected: Color32,
    /// hairlines between things
    pub line: Color32,
    /// outlines of controls
    pub edge: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub accent_hi: Color32,
    pub on_accent: Color32,
    pub accent_text: Color32,
    /// the river the rules sit on
    pub stream: Color32,
    /// switch that is off
    pub off: Color32,
    pub warn: Color32,
    pub warn_bg: Color32,
    pub bad: Color32,
    pub bad_bg: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

static LIGHT: Palette = Palette {
    bg: rgb(0xFBFCFB),
    side: rgb(0xEDF2EF),
    raised: rgb(0xFFFFFF),
    hover: rgb(0xEEF3F0),
    selected: rgb(0xD5E5DD),
    line: rgb(0xE0E7E3),
    edge: rgb(0xC3CFC9),
    text: rgb(0x14211C),
    dim: rgb(0x43534C),
    faint: rgb(0x54645D),
    accent: rgb(0x0F6A53),
    accent_hi: rgb(0x0B5845),
    on_accent: rgb(0xFFFFFF),
    accent_text: rgb(0x0B5E49),
    stream: rgb(0x9CCBB9),
    off: rgb(0xAEBBB5),
    warn: rgb(0x80540A),
    warn_bg: rgb(0xFAF0DA),
    bad: rgb(0xAE3325),
    bad_bg: rgb(0xFBE9E5),
};

static DARK: Palette = Palette {
    bg: rgb(0x161C19),
    side: rgb(0x1D2522),
    raised: rgb(0x242D29),
    hover: rgb(0x222B27),
    selected: rgb(0x283A33),
    line: rgb(0x2A3430),
    edge: rgb(0x404E48),
    text: rgb(0xE7EDEA),
    dim: rgb(0xB4C0BA),
    faint: rgb(0x9CAAA4),
    accent: rgb(0x62C3A2),
    accent_hi: rgb(0x7AD3B5),
    on_accent: rgb(0x0A1F18),
    accent_text: rgb(0x7AD3B5),
    stream: rgb(0x37705D),
    off: rgb(0x55645D),
    warn: rgb(0xE5B765),
    warn_bg: rgb(0x33291A),
    bad: rgb(0xF28C7F),
    bad_bg: rgb(0x3A2320),
};

static IS_DARK: AtomicBool = AtomicBool::new(false);

/// The palette of the current appearance.
pub fn c() -> &'static Palette {
    if IS_DARK.load(Ordering::Relaxed) {
        &DARK
    } else {
        &LIGHT
    }
}

/// Follow the system appearance; called at the start of every frame.
pub fn follow_theme(ctx: &egui::Context) {
    IS_DARK.store(ctx.theme() == egui::Theme::Dark, Ordering::Relaxed);
}

// ---------- setup ----------

fn semi_family() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, semi_family())
}

/// Page titles: the cut of the system font that is drawn for large sizes.
pub fn title(s: impl Into<String>) -> RichText {
    RichText::new(s).font(FontId::new(22.0, FontFamily::Name("title".into()))).color(c().text)
}

/// The macOS system font: one file, three cuts.
pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut regular = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let (mut semi, mut large) = (regular.clone(), regular.clone());
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        let bytes: &'static [u8] = Box::leak(bytes.into_boxed_slice()); // lives as long as the app
        for (name, weight, optical_size, family) in [
            ("sf", 400.0, 17.0, &mut regular),
            ("sf-semibold", 590.0, 17.0, &mut semi),
            ("sf-title", 620.0, 28.0, &mut large),
        ] {
            let tweak = egui::FontTweak {
                coords: egui::epaint::text::VariationCoords::new([(b"wght", weight), (b"opsz", optical_size)]),
                ..Default::default()
            };
            fonts.font_data.insert(name.into(), Arc::new(egui::FontData::from_static(bytes).tweak(tweak)));
            family.insert(0, name.into());
        }
    }
    fonts.families.insert(FontFamily::Proportional, regular);
    fonts.families.insert(semi_family(), semi);
    fonts.families.insert(FontFamily::Name("title".into()), large);
    ctx.set_fonts(fonts);

    for (theme, p) in [(egui::Theme::Light, &LIGHT), (egui::Theme::Dark, &DARK)] {
        ctx.style_mut_of(theme, |style| apply_style(style, p));
    }
}

fn apply_style(style: &mut egui::Style, p: &Palette) {
    use egui::TextStyle::*;
    style.text_styles = [
        (Body, FontId::proportional(13.0)),
        (Button, FontId::proportional(13.0)),
        (Small, FontId::proportional(11.0)),
        (Heading, semibold(20.0)),
        (Monospace, FontId::monospace(12.0)),
    ]
    .into();
    // clicking a row must not start selecting its text
    style.interaction.selectable_labels = false;
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.menu_margin = egui::Margin::same(5);
    style.spacing.scroll = egui::style::ScrollStyle::thin();

    let v = &mut style.visuals;
    v.panel_fill = p.bg;
    v.window_fill = p.raised;
    v.window_stroke = Stroke::new(1.0, p.edge);
    v.window_corner_radius = 8.0.into();
    v.menu_corner_radius = 8.0.into();
    v.extreme_bg_color = p.raised;
    v.text_edit_bg_color = Some(p.raised);
    v.faint_bg_color = p.hover;
    v.code_bg_color = p.hover;
    v.override_text_color = None;
    v.weak_text_color = Some(p.faint);
    v.selection.bg_fill = p.selected;
    v.selection.stroke = Stroke::new(1.0, p.text);
    v.hyperlink_color = p.accent_text;
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    for (s, fill, edge) in [
        (&mut w.inactive, p.raised, p.edge),
        (&mut w.hovered, p.hover, p.faint),
        (&mut w.active, p.selected, p.accent),
        (&mut w.open, p.hover, p.accent),
    ] {
        s.bg_fill = fill;
        s.weak_bg_fill = fill;
        s.bg_stroke = Stroke::new(1.0, edge);
        s.fg_stroke = Stroke::new(1.0, p.text);
        s.corner_radius = 6.0.into();
        s.expansion = 0.0;
    }
}

// ---------- text ----------

pub fn text(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).size(size).color(color)
}

pub fn bold(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(semibold(size)).color(color)
}

pub fn format(font: FontId, color: Color32) -> TextFormat {
    TextFormat { font_id: font, color, ..Default::default() }
}

/// One line that ends in an ellipsis when it doesn't fit.
pub fn one_line(ui: &egui::Ui, s: &str, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::single_section(s.replace('\n', " "), format(font, color));
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// Paint a galley with its left edge at `x`, centred on `y`. Returns where it ended up.
pub fn put(ui: &egui::Ui, g: Arc<egui::Galley>, x: f32, y: f32) -> Rect {
    let rect = Rect::from_min_size(egui::pos2(x, y - g.size().y / 2.0), g.size());
    ui.painter().galley(rect.min, g, c().text);
    rect
}

// ---------- icons ----------

/// Drawn on a 16-unit grid with one stroke weight.
#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Plus,
    Close,
    Check,
    Down,
    Folder,
    Sliders,
    Play,
    Search,
    More,
    Undo,
    Warn,
    Grip,
    Pencil,
    Copy,
    Trash,
    Up,
    Reveal,
}

pub fn icon(p: &egui::Painter, which: Icon, center: Pos2, size: f32, color: Color32) {
    let k = size / 16.0;
    let at = |x: f32, y: f32| center + Vec2::new((x - 8.0) * k, (y - 8.0) * k);
    let pen = Stroke::new(1.5 * k.max(0.8), color);
    let line = |pts: &[(f32, f32)]| {
        p.add(egui::Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), pen));
    };
    let closed = |pts: &[(f32, f32)]| {
        p.add(egui::Shape::closed_line(pts.iter().map(|&(x, y)| at(x, y)).collect(), pen));
    };
    let dot = |x: f32, y: f32, r: f32| {
        p.circle_filled(at(x, y), r * k, color);
    };
    let ring = |x: f32, y: f32, r: f32| {
        p.circle_stroke(at(x, y), r * k, pen);
    };
    match which {
        Icon::Plus => {
            line(&[(8.0, 3.0), (8.0, 13.0)]);
            line(&[(3.0, 8.0), (13.0, 8.0)]);
        }
        Icon::Close => {
            line(&[(4.0, 4.0), (12.0, 12.0)]);
            line(&[(12.0, 4.0), (4.0, 12.0)]);
        }
        Icon::Check => line(&[(3.0, 8.5), (6.5, 12.0), (13.0, 4.5)]),
        Icon::Down => line(&[(4.0, 6.0), (8.0, 10.0), (12.0, 6.0)]),
        Icon::Up => line(&[(8.0, 13.0), (8.0, 3.5), (4.0, 7.5), (8.0, 3.5), (12.0, 7.5)]),
        Icon::Folder => closed(&[
            (1.8, 3.6),
            (2.6, 2.8),
            (6.0, 2.8),
            (7.6, 4.8),
            (13.4, 4.8),
            (14.2, 5.6),
            (14.2, 12.4),
            (13.4, 13.2),
            (2.6, 13.2),
            (1.8, 12.4),
        ]),
        Icon::Sliders => {
            line(&[(2.0, 5.0), (7.5, 5.0)]);
            line(&[(12.0, 5.0), (14.0, 5.0)]);
            ring(9.8, 5.0, 2.0);
            line(&[(2.0, 11.0), (4.0, 11.0)]);
            line(&[(8.5, 11.0), (14.0, 11.0)]);
            ring(6.2, 11.0, 2.0);
        }
        Icon::Play => closed(&[(5.0, 3.0), (13.0, 8.0), (5.0, 13.0)]),
        Icon::Search => {
            ring(7.0, 7.0, 4.4);
            line(&[(10.3, 10.3), (14.0, 14.0)]);
        }
        Icon::More => [3.0, 8.0, 13.0].iter().for_each(|&x| dot(x, 8.0, 1.4)),
        Icon::Undo => {
            line(&[(6.0, 2.5), (2.8, 5.7), (6.0, 8.9)]);
            let arc = (0..=12).map(|i| {
                let a = std::f32::consts::PI * (i as f32 / 12.0 - 0.5);
                (9.6 + 3.9 * a.cos(), 9.6 + 3.9 * a.sin())
            });
            let mut pts = vec![(2.8, 5.7)];
            pts.extend(arc);
            pts.push((6.0, 13.5));
            line(&pts);
        }
        Icon::Warn => {
            closed(&[(8.0, 2.2), (14.4, 13.4), (1.6, 13.4)]);
            line(&[(8.0, 6.4), (8.0, 9.4)]);
            dot(8.0, 11.4, 0.9);
        }
        Icon::Grip => {
            for y in [4.0, 8.0, 12.0] {
                dot(6.0, y, 1.1);
                dot(10.0, y, 1.1);
            }
        }
        Icon::Pencil => closed(&[(2.6, 13.4), (3.4, 10.2), (10.8, 2.8), (13.2, 5.2), (5.8, 12.6)]),
        Icon::Copy => {
            closed(&[(2.5, 2.5), (10.0, 2.5), (10.0, 10.0), (2.5, 10.0)]);
            line(&[(6.0, 13.5), (13.5, 13.5), (13.5, 6.0)]);
        }
        Icon::Trash => {
            line(&[(2.5, 4.5), (13.5, 4.5)]);
            line(&[(6.0, 4.5), (6.0, 2.5), (10.0, 2.5), (10.0, 4.5)]);
            line(&[(4.0, 4.5), (4.6, 13.5), (11.4, 13.5), (12.0, 4.5)]);
        }
        Icon::Reveal => {
            line(&[(7.0, 3.0), (3.0, 3.0), (3.0, 13.0), (13.0, 13.0), (13.0, 9.0)]);
            line(&[(8.0, 8.0), (13.5, 2.5)]);
            line(&[(9.8, 2.5), (13.5, 2.5), (13.5, 6.2)]);
        }
    }
}

/// An icon that takes up space in the layout.
pub fn icon_ui(ui: &mut egui::Ui, which: Icon, size: f32, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    icon(ui.painter(), which, rect.center(), size, color);
    resp
}

// ---------- controls ----------

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// the one main thing to do here
    Primary,
    Plain,
    /// only text, in line with the text around it; lights up beyond its edges
    Quiet,
}

const HEIGHT: f32 = 28.0;

fn focus_ring(ui: &egui::Ui, resp: &egui::Response, rect: Rect, radius: f32) {
    if resp.has_focus() {
        let pen = Stroke::new(2.0, c().accent);
        ui.painter().rect_stroke(rect.expand(2.0), radius + 2.0, pen, StrokeKind::Outside);
    }
}

pub fn button(ui: &mut egui::Ui, kind: Kind, glyph: Option<Icon>, label: &str) -> egui::Response {
    let p = c();
    let font = if kind == Kind::Primary { semibold(13.0) } else { FontId::proportional(13.0) };
    let galley = ui.painter().layout_no_wrap(label.into(), font, Color32::PLACEHOLDER);
    let icon_w = if glyph.is_some() { 20.0 } else { 0.0 };
    let pad = if kind == Kind::Quiet { 0.0 } else { 12.0 };
    let size = egui::vec2(galley.size().x + icon_w + pad * 2.0, HEIGHT);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let (over, down) = (resp.hovered(), resp.is_pointer_button_down_on());
    let (fill, edge, ink) = match kind {
        Kind::Primary if over || down => (p.accent_hi, p.accent_hi, p.on_accent),
        Kind::Primary => (p.accent, p.accent, p.on_accent),
        _ if down => (p.selected, p.edge, p.text),
        Kind::Plain if over => (p.hover, p.faint, p.text),
        Kind::Plain => (p.raised, p.edge, p.text),
        Kind::Quiet if over => (p.hover, Color32::TRANSPARENT, p.text),
        Kind::Quiet => (Color32::TRANSPARENT, Color32::TRANSPARENT, p.accent_text),
    };
    let face = if kind == Kind::Quiet { rect.expand2(egui::vec2(8.0, 0.0)) } else { rect };
    ui.painter().rect(face, 6.0, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
    if let Some(g) = glyph {
        icon(ui.painter(), g, egui::pos2(rect.left() + pad + 6.0, rect.center().y), 13.0, ink);
    }
    let pos = egui::pos2(rect.left() + pad + icon_w, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, ink);
    focus_ring(ui, &resp, face, 6.0);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A square button with only an icon; `name` is its tooltip and what VoiceOver reads.
pub fn icon_button(ui: &mut egui::Ui, which: Icon, name: &str) -> egui::Response {
    let p = c();
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    let ink = if resp.hovered() || resp.has_focus() { p.text } else { p.faint };
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.selected);
    }
    icon(ui.painter(), which, rect.center(), 14.0, ink);
    focus_ring(ui, &resp, rect, 6.0);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(name)
}

/// Returns true on the frame it is flipped.
pub fn switch(ui: &mut egui::Ui, on: &mut bool, name: &str) -> bool {
    let p = c();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(34.0, 20.0), Sense::click());
    let clicked = resp.clicked();
    if clicked {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
    let track = egui::lerp(egui::Rgba::from(p.off)..=egui::Rgba::from(p.accent), t);
    ui.painter().rect_filled(rect, 10.0, Color32::from(track));
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 8.0, Color32::WHITE);
    focus_ring(ui, &resp, rect, 10.0);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, *on, name));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    clicked
}

/// Text input as wide as `width` allows, outlined in green while it has the keyboard.
pub fn field(ui: &mut egui::Ui, buf: &mut String, hint: &str, width: f32) -> egui::Response {
    boxed(ui, 0, |ui| {
        ui.add(
            egui::TextEdit::singleline(buf)
                .frame(egui::Frame::NONE)
                .align(egui::Align2::LEFT_CENTER)
                .desired_width((width - 18.0).max(40.0))
                .hint_text(text(hint, 13.0, c().faint)),
        )
    })
}

pub fn code_field(ui: &mut egui::Ui, buf: &mut String, hint: &str) -> egui::Response {
    boxed(ui, 6, |ui| {
        ui.add(
            egui::TextEdit::multiline(buf)
                .frame(egui::Frame::NONE)
                .code_editor()
                .desired_width(ui.available_width())
                .desired_rows(4)
                .hint_text(RichText::new(hint).monospace().color(c().faint)),
        )
    })
}

fn boxed(ui: &mut egui::Ui, pad: i8, add: impl FnOnce(&mut egui::Ui) -> egui::Response) -> egui::Response {
    let p = c();
    let out = egui::Frame::NONE
        .fill(p.raised)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(9, pad))
        .show(ui, add);
    let pen = if out.inner.has_focus() { Stroke::new(1.5, p.accent) } else { Stroke::new(1.0, p.edge) };
    ui.painter().rect_stroke(out.response.rect, 6.0, pen, StrokeKind::Inside);
    out.inner
}

pub fn combo(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    current: &str,
    width: f32,
    items: impl FnOnce(&mut egui::Ui),
) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(current)
        .width(width)
        .height(420.0)
        .truncate()
        .icon(|ui, rect, _, _| icon(ui.painter(), Icon::Down, rect.center(), 12.0, c().faint))
        .show_ui(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            quiet_rows(ui);
            items(ui);
        });
}

/// Rows in a popup light up as a whole and have no outline of their own.
fn quiet_rows(ui: &mut egui::Ui) {
    let p = c();
    let w = &mut ui.visuals_mut().widgets;
    for s in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.bg_stroke = Stroke::NONE;
    }
    w.hovered.weak_bg_fill = p.selected;
    w.hovered.bg_fill = p.selected;
}

/// A popup menu under `button`.
pub fn menu(button: &egui::Response, rows: impl FnOnce(&mut egui::Ui)) {
    egui::Popup::menu(button).align(egui::RectAlign::BOTTOM_END).show(|ui| menu_rows(ui, rows));
}

pub fn menu_rows(ui: &mut egui::Ui, rows: impl FnOnce(&mut egui::Ui)) {
    ui.set_min_width(176.0);
    ui.spacing_mut().item_spacing.y = 1.0;
    rows(ui);
}

pub fn menu_item(ui: &mut egui::Ui, which: Icon, label: &str, danger: bool) -> bool {
    let p = c();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(176.0), 26.0), Sense::click());
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect, 5.0, if danger { p.bad_bg } else { p.selected });
    }
    let ink = if danger { p.bad } else { p.text };
    icon(ui.painter(), which, egui::pos2(rect.left() + 15.0, rect.center().y), 13.0, ink);
    let at = egui::pos2(rect.left() + 31.0, rect.center().y);
    ui.painter().text(at, Align2::LEFT_CENTER, label, FontId::proportional(13.0), ink);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    if resp.clicked() {
        ui.close();
    }
    resp.clicked()
}

/// A message that stays until its cause is gone.
pub fn banner(ui: &mut egui::Ui, lines: &[String], bad: bool) {
    let p = c();
    let (fill, ink) = if bad { (p.bad_bg, p.bad) } else { (p.warn_bg, p.warn) };
    egui::Frame::NONE
        .fill(fill)
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.add_space(1.0);
                icon_ui(ui, Icon::Warn, 15.0, ink);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    for l in lines {
                        ui.add(egui::Label::new(text(l, 13.0, ink)).wrap().selectable(true));
                    }
                });
            });
        });
}

pub fn hairline(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, c().line);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f32 {
        let l = egui::Rgba::from(c);
        0.2126 * l.r() + 0.7152 * l.g() + 0.0722 * l.b()
    }

    /// WCAG AA for every text colour on every surface it is used on.
    #[test]
    fn text_is_readable_in_both_appearances() {
        for p in [&LIGHT, &DARK] {
            let surfaces = [p.bg, p.side, p.raised, p.hover, p.selected];
            let mut pairs = vec![(p.on_accent, p.accent), (p.on_accent, p.accent_hi), (p.bg, p.text)];
            pairs.extend([(p.warn, p.warn_bg), (p.bad, p.bad_bg), (p.warn, p.bg), (p.bad, p.side), (p.bad, p.selected)]);
            for s in surfaces {
                pairs.extend([(p.text, s), (p.dim, s), (p.faint, s), (p.accent_text, s)]);
            }
            for (ink, on) in pairs {
                let (a, b) = (luminance(ink) + 0.05, luminance(on) + 0.05);
                let ratio = a.max(b) / a.min(b);
                assert!(ratio >= 4.5, "{:?} on {:?}: {:.2}", ink, on, ratio);
            }
        }
    }
}
