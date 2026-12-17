// The whole UI. One window: folders sidebar, rules list, tabs, editor, settings.

use crate::engine;
use crate::engine::shellexpand;
use crate::model::*;
use eframe::egui;
use egui::{Align2, Color32, FontId, RichText, Stroke, StrokeKind};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// ---------- palette ----------

pub const ACCENT: Color32 = Color32::from_rgb(10, 132, 255);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(32, 84, 148);
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(120, 180, 255);
const BG_APP: Color32 = Color32::from_rgb(15, 16, 20);
const BG_SIDEBAR: Color32 = Color32::from_rgb(19, 20, 25);
const BG_CARD: Color32 = Color32::from_rgb(27, 28, 35);
const BG_CARD_HI: Color32 = Color32::from_rgb(35, 37, 45);
const BG_SUNKEN: Color32 = Color32::from_rgb(20, 21, 27);
const BG_SELECTED: Color32 = Color32::from_rgb(22, 38, 62);
const BORDER: Color32 = Color32::from_rgb(41, 43, 53);
const BORDER_SOFT: Color32 = Color32::from_rgb(33, 35, 43);
const TEXT: Color32 = Color32::from_rgb(232, 234, 237);
const TEXT_DIM: Color32 = Color32::from_rgb(168, 174, 186);
const TEXT_FAINT: Color32 = Color32::from_rgb(150, 156, 168);
pub const OK: Color32 = Color32::from_rgb(63, 200, 108);
pub const WARN: Color32 = Color32::from_rgb(233, 168, 78);
pub const BAD: Color32 = Color32::from_rgb(233, 96, 96);

// ---------- small widgets ----------

/// 256x256 RGBA rendered by `tools/make_icon.py`; no image-decoding dependency.
const ICON_RGBA: &[u8] = include_bytes!("../assets/icon-tight.rgba");

fn icon_texture(ctx: &egui::Context) -> egui::TextureHandle {
    ctx.load_texture(
        "riverrun-icon",
        egui::ColorImage::from_rgba_unmultiplied([256, 256], ICON_RGBA),
        egui::TextureOptions::LINEAR,
    )
}

fn icon_mark(ui: &mut egui::Ui, side: f32, tex: Option<&egui::TextureHandle>) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    if let Some(t) = tex {
        ui.painter().image(
            t.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}

/// iOS-style toggle. Returns true on the frame it is clicked.
fn switch_ui(ui: &mut egui::Ui, on: &mut bool) -> bool {
    let size = egui::vec2(34.0, 19.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let clicked = resp.clicked();
    if clicked {
        *on = !*on;
        ui.ctx().request_repaint();
    }
    let hovered = resp.hovered();
    let track = if *on {
        if hovered {
            Color32::from_rgb(30, 148, 255)
        } else {
            ACCENT
        }
    } else if hovered {
        Color32::from_rgb(78, 82, 92)
    } else {
        Color32::from_rgb(62, 65, 74)
    };
    ui.painter().rect_filled(rect, 9.5, track);
    let knob_x = if *on { rect.right() - 9.0 } else { rect.left() + 9.0 };
    ui.painter()
        .circle_filled(egui::pos2(knob_x, rect.center().y), 7.5, Color32::WHITE);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    clicked
}

fn folder_mark(ui: &mut egui::Ui, side: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let p = ui.painter();
    let r = rect.width() * 0.10;
    // tab, then body: one silhouette
    p.rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(rect.left() + r, rect.top() + r),
            egui::pos2(rect.left() + rect.width() * 0.54, rect.top() + rect.height() * 0.34),
        ),
        egui::CornerRadius {
            nw: 2,
            ne: 2,
            sw: 0,
            se: 0,
        },
        color,
    );
    p.rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(rect.left() + r, rect.top() + rect.height() * 0.26),
            egui::pos2(rect.right() - r, rect.bottom() - r),
        ),
        2.5,
        color,
    );
}

/// Drag grip: two columns of dots. Returns its rect so a drag sense can be attached.
fn grip(ui: &mut egui::Ui) -> egui::Rect {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(12.0, 22.0), egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    for i in 0..3 {
        let y = c.y - 5.0 + i as f32 * 5.0;
        p.circle_filled(egui::pos2(c.x - 2.5, y), 1.1, TEXT_FAINT);
        p.circle_filled(egui::pos2(c.x + 2.5, y), 1.1, TEXT_FAINT);
    }
    resp.on_hover_text("Drag to reorder");
    rect
}

/// Uppercase pill used for condition/action kinds.
fn chip(ui: &mut egui::Ui, text: &str, tone: Color32) {
    let text = text.to_uppercase();
    let galley = ui.painter().layout_no_wrap(
        text,
        FontId::proportional(9.5),
        Color32::from_rgb(226, 232, 240),
    );
    let pad = egui::vec2(7.0, 2.0);
    let (rect, _) = ui.allocate_exact_size(galley.size() + pad * 2.0, egui::Sense::hover());
    ui.painter().rect_filled(
        rect,
        4.0,
        Color32::from_rgba_unmultiplied(tone.r(), tone.g(), tone.b(), 40),
    );
    ui.painter()
        .galley(rect.min + pad, galley, Color32::from_rgb(226, 232, 240));
}

fn soft_pill(ui: &mut egui::Ui, text: &str) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), FontId::proportional(10.0), TEXT_DIM);
    let pad = egui::vec2(7.0, 2.0);
    let (rect, _) = ui.allocate_exact_size(galley.size() + pad * 2.0, egui::Sense::hover());
    ui.painter().rect_filled(rect, 8.0, BG_CARD_HI);
    ui.painter().galley(rect.min + pad, galley, TEXT_DIM);
}

fn ghost(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(11.5).color(TEXT_DIM))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(6.0)
            .min_size(egui::vec2(0.0, 22.0)),
    )
}

fn ghost_danger(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let r = ui.add(
        egui::Button::new(RichText::new(text).size(11.5).color(BAD))
            .fill(Color32::from_rgb(52, 32, 34))
            .stroke(Stroke::new(1.0, Color32::from_rgb(92, 52, 52)))
            .corner_radius(6.0)
            .min_size(egui::vec2(0.0, 22.0)),
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn primary(ui: &mut egui::Ui, text: &str, width: f32) -> egui::Response {
    let r = ui.add(
        egui::Button::new(RichText::new(text).size(12.5).strong())
            .fill(ACCENT)
            .corner_radius(8.0)
            .min_size(egui::vec2(width, 28.0)),
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn secondary(ui: &mut egui::Ui, text: &str, width: f32) -> egui::Response {
    let r = ui.add(
        egui::Button::new(RichText::new(text).size(12.5).color(Color32::from_rgb(238, 240, 244)))
            .fill(BG_CARD_HI)
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(8.0)
            .min_size(egui::vec2(width, 28.0)),
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Text input with a real border so it reads as a field, not as text.
fn field(ui: &mut egui::Ui, buf: &mut String, hint: &str, width: f32) {
    egui::Frame::NONE
        .fill(BG_CARD_HI)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(buf)
                    .frame(egui::Frame::NONE)
                    .desired_width(width)
                    .hint_text(hint),
            );
        });
}

fn section_label(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text.to_uppercase())
            .size(10.0)
            .strong()
            .color(TEXT_FAINT),
    );
}

fn status_dot(ui: &mut egui::Ui, color: Color32, radius: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(radius * 2.0, radius * 2.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), radius, color);
}

// ---------- core state ----------

pub struct Core {
    pub store: Mutex<Store>,
    pub status: Mutex<String>,
    pub seen: Mutex<HashSet<String>>,
    pub watcher_running: Mutex<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Rules,
    Preview,
    History,
}

struct Toast {
    text: String,
    at: Instant,
    bad: bool,
}

pub struct CaptureState {
    pub path: String,
    pub done: bool,
    pub requested: bool,
    pub started: Instant,
}

/// Ids of the macOS status-bar menu items (built in main).
#[derive(Clone)]
pub struct MenuIds {
    pub pause: tray_icon::menu::MenuId,
    pub run: tray_icon::menu::MenuId,
    pub show: tray_icon::menu::MenuId,
    pub settings: tray_icon::menu::MenuId,
    pub quit: tray_icon::menu::MenuId,
    pub pause_item: tray_icon::menu::CheckMenuItem,
}

#[derive(Default)]
struct RuleIntent {
    edit: Option<String>,
    duplicate: Option<String>,
    delete: Option<String>,
    toggle: Option<(String, bool)>,
    collapse: Option<String>,
    reorder: Option<(String, usize)>,
}

pub struct App {
    pub core: Arc<Core>,
    pub selected_folder: Option<String>,
    pub tab: Tab,
    pub editing: Option<Rule>,
    pub editing_is_new: bool,
    pub validation: Vec<String>,
    pub settings_open: bool,
    pub preview: Vec<engine::RunResult>,
    pub preview_scanned: usize,
    pub preview_truncated: bool,
    toasts: Vec<Toast>,
    pub capture: Option<CaptureState>,
    pub frame_no: u32,
    pub menu_ids: Option<MenuIds>,
    pub collapsed_rules: HashSet<String>,
    pub start_hidden: bool,
    icon: Option<egui::TextureHandle>,
    last_saved: String,
    last_save_check: Instant,
    saved_at: Option<Instant>,
}

impl App {
    pub fn with_core_and_capture(
        core: Arc<Core>,
        capture: Option<CaptureState>,
        menu_ids: Option<MenuIds>,
        start_hidden: bool,
    ) -> Self {
        let selected = core
            .store
            .lock()
            .unwrap()
            .folders_sorted()
            .first()
            .map(|f| f.id.clone());
        let last_saved = std::fs::read_to_string(crate::store_path()).unwrap_or_default();
        let is_shot = capture.is_some();
        let mut app = App {
            core,
            selected_folder: selected,
            tab: Tab::Rules,
            editing: None,
            editing_is_new: false,
            validation: vec![],
            settings_open: false,
            preview: vec![],
            preview_scanned: 0,
            preview_truncated: false,
            toasts: vec![],
            capture,
            frame_no: 0,
            menu_ids,
            collapsed_rules: Default::default(),
            start_hidden,
            icon: None,
            last_saved,
            last_save_check: Instant::now(),
            saved_at: None,
        };
        // screenshot helper: RIVERRUN_SHOT_VIEW=editor|settings|preview
        if is_shot {
            if let Ok(view) = std::env::var("RIVERRUN_SHOT_VIEW") {
                let folder_id = app
                    .core
                    .store
                    .lock()
                    .unwrap()
                    .folders_sorted()
                    .first()
                    .map(|f| f.id.clone());
                match view.as_str() {
                    "editor" => {
                        if let Some(fid) = folder_id {
                            app.start_new_rule(&fid);
                            if let Some(rule) = app.editing.as_mut() {
                                rule.name = "Sort invoices".into();
                                rule.mandatory = vec![Condition {
                                    id: new_id(),
                                    kind: "extension".into(),
                                    operator: "is".into(),
                                    value: "pdf".into(),
                                }];
                                rule.optional = vec![Condition {
                                    id: new_id(),
                                    kind: "contents".into(),
                                    operator: "contains".into(),
                                    value: "invoice".into(),
                                }];
                                rule.actions = vec![Action {
                                    id: new_id(),
                                    kind: "move_to_folder".into(),
                                    params: [
                                        ("destination".to_string(), "~/Documents/Invoices/{year}".to_string()),
                                        ("conflict".to_string(), "rename".to_string()),
                                    ]
                                    .into_iter()
                                    .collect(),
                                    position: 0,
                                }];
                            }
                        }
                    }
                    "settings" => app.settings_open = true,
                    "preview" => {
                        app.tab = Tab::Preview;
                        app.preview_scanned = 812;
                        let mk = |path: &str, rule: &str, out: engine::Outcome, act: &str| {
                            engine::RunResult {
                                path: path.into(),
                                rule_id: "r".into(),
                                rule_name: rule.into(),
                                condition_preview: vec![
                                    (r#"MUST Extension is "pdf""#.to_string(), true),
                                    (r#"ANY Contents contains "invoice""#.to_string(), true),
                                ],
                                action_summary: vec![act.into()],
                                outcome: out,
                                undo: None,
                                final_path: None,
                                copies: vec![],
                            }
                        };
                        app.preview = vec![
                            mk(
                                "/Users/me/Downloads/ACME invoice 2041.pdf",
                                "Sort invoices",
                                engine::Outcome::WouldRun,
                                "Move to /Users/me/Documents/Invoices/2026",
                            ),
                            mk(
                                "/Users/me/Downloads/scan_0007.pdf",
                                "Sort invoices",
                                engine::Outcome::WouldSkip,
                                "Skip — a file already exists there",
                            ),
                        ];
                    }
                    _ => {}
                }
            }
        }
        app
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.push_toast(msg.into(), false);
    }

    fn toast_err(&mut self, msg: impl Into<String>) {
        self.push_toast(msg.into(), true);
    }

    fn push_toast(&mut self, text: String, bad: bool) {
        self.toasts.push(Toast {
            text,
            at: Instant::now(),
            bad,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    /// Write the store when it differs from what is on disk (throttled).
    fn autosave(&mut self, force: bool) {
        // screenshot runs use a throw-away demo store: never write it to disk
        if self.capture.is_some() {
            return;
        }
        let now = Instant::now();
        if !force && now.duration_since(self.last_save_check) < Duration::from_millis(500) {
            return;
        }
        self.last_save_check = now;
        let json = {
            let store = self.core.store.lock().unwrap();
            serde_json::to_string_pretty(&*store).ok()
        };
        let Some(json) = json else { return };
        if json == self.last_saved {
            return;
        }
        match std::fs::write(crate::store_path(), &json) {
            Ok(_) => {
                self.last_saved = json;
                self.saved_at = Some(now);
            }
            Err(e) => self.toast_err(format!("Could not save: {}", e)),
        }
    }

    fn poll_menu(&mut self, ctx: &egui::Context) {
        let Some(ids) = self.menu_ids.clone() else {
            return;
        };
        let paused = self.core.store.lock().unwrap().settings.watching_paused;
        ids.pause_item.set_checked(paused);
        use egui::ViewportCommand;
        while let Ok(ev) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            if ev.id == ids.pause {
                let mut store = self.core.store.lock().unwrap();
                store.settings.watching_paused = !store.settings.watching_paused;
                let now_paused = store.settings.watching_paused;
                drop(store);
                self.toast(if now_paused {
                    "Paused — rules only run with Run Now"
                } else {
                    "Watching folders again"
                });
            } else if ev.id == ids.run {
                let core = self.core.clone();
                std::thread::spawn(move || crate::run_now_all(&core));
                self.toast("Run Now started from the menu bar");
            } else if ev.id == ids.show {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            } else if ev.id == ids.settings {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                self.settings_open = true;
            } else if ev.id == ids.quit {
                self.autosave(true);
                std::process::exit(0);
            }
        }
    }

    fn runs_for(&self, rule_id: &str, days: u64) -> usize {
        let store = self.core.store.lock().unwrap();
        let cutoff = now_secs().saturating_sub(days * 86400);
        store
            .history
            .iter()
            .filter(|h| h.rule_id.as_deref() == Some(rule_id) && h.created_at >= cutoff)
            .count()
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // runs even when the window is hidden: status-bar menu + watcher stay live
        if self.start_hidden {
            self.start_hidden = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        self.poll_menu(ctx);
        ctx.request_repaint_after(Duration::from_millis(400));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frame_no += 1;
        if self.frame_no == 1 {
            ctx.all_styles_mut(|style| {
                let v = &mut style.visuals;
                v.dark_mode = true;
                v.panel_fill = BG_APP;
                v.window_fill = BG_CARD;
                v.extreme_bg_color = BG_SUNKEN;
                v.faint_bg_color = Color32::from_additive_luminance(4);
                v.code_bg_color = BG_SUNKEN;
                v.selection.bg_fill = ACCENT_DIM;
                v.override_text_color = Some(TEXT);
                v.widgets.noninteractive.bg_stroke = Stroke::NONE;
                v.widgets.inactive.bg_fill = BG_CARD_HI;
                v.widgets.inactive.weak_bg_fill = BG_CARD_HI;
                v.widgets.hovered.bg_fill = Color32::from_rgb(45, 48, 58);
                v.widgets.hovered.weak_bg_fill = Color32::from_rgb(45, 48, 58);
                v.widgets.active.bg_fill = Color32::from_rgb(52, 56, 68);
                v.widgets.active.weak_bg_fill = Color32::from_rgb(52, 56, 68);
                style.spacing.item_spacing = egui::vec2(8.0, 6.0);
                style.spacing.scroll = egui::style::ScrollStyle::thin();
                style.spacing.scroll.bar_width = 6.0;
                style.spacing.scroll.floating = true;
                style.spacing.button_padding = egui::vec2(9.0, 4.0);
            });
        }
        if self.frame_no == 1 {
            self.icon = Some(icon_texture(&ctx));
        }
        if self.frame_no == 2 {
            let dock = self.core.store.lock().unwrap().settings.show_dock_icon;
            crate::set_dock_icon_visible(dock);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.editing.is_some() {
                self.cancel_editor();
            } else if self.settings_open {
                self.settings_open = false;
            }
        }
        // keep frames advancing while a screenshot is pending (egui idles without events)
        if matches!(&self.capture, Some(c) if !c.done) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        self.chrome(ui);
        self.sidebar(ui);
        // the rule editor is its own panel so it never squeezes the list
        if self.editing.is_some() && !self.settings_open {
            egui::Panel::right("editor")
                .resizable(false)
                .exact_size(440.0)
                .frame(
                    egui::Frame::NONE
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0, BORDER)),
                )
                .show(ui, |ui| self.show_editor(ui));
        }
        self.main_panel(ui);
        self.toasts_ui(&ctx);
        self.capture_frame(&ctx);
        self.autosave(false);
    }
}

impl App {
    // ---------- window chrome ----------

    fn chrome(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::Panel::top("chrome")
            .exact_size(30.0)
            .frame(egui::Frame::NONE.fill(BG_SIDEBAR))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(13.0);
                    let colors = [
                        (Color32::from_rgb(255, 95, 86), "close"),
                        (Color32::from_rgb(255, 189, 46), "min"),
                        (Color32::from_rgb(40, 200, 64), "zoom"),
                    ];
                    for (color, action) in colors {
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::click());
                        let painted = if resp.hovered() {
                            color.gamma_multiply(0.85)
                        } else {
                            color
                        };
                        ui.painter().circle_filled(rect.center(), 6.0, painted);
                        if resp.clicked() {
                            use egui::ViewportCommand;
                            match action {
                                // close hides the window; watching continues in the menu bar
                                "close" => ctx.send_viewport_cmd(ViewportCommand::Visible(false)),
                                "min" => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                                _ => {
                                    let full = ctx
                                        .input(|i| i.viewport().fullscreen.unwrap_or(false));
                                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!full));
                                }
                            }
                        }
                    }
                    // drag anywhere in the empty strip
                    let avail = ui.available_size();
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(avail.x, 26.0), egui::Sense::drag());
                    if resp.dragged() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        "Riverrun",
                        FontId::proportional(10.5),
                        TEXT_FAINT,
                    );
                });
            });
    }

    // ---------- sidebar ----------

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("folders")
            .resizable(false)
            .exact_size(238.0)
            .frame(egui::Frame::NONE.fill(BG_SIDEBAR).inner_margin(egui::Margin {
                left: 16,
                right: 14,
                top: 14,
                bottom: 12,
            }))
            .show(ui, |ui| {
                // identity
                ui.horizontal(|ui| {
                    icon_mark(ui, 28.0, self.icon.as_ref());
                    ui.add_space(3.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Riverrun").size(16.0).strong().color(TEXT));
                        ui.label(RichText::new("File automation").size(10.0).color(TEXT_FAINT));
                    });
                });
                ui.add_space(14.0);

                // watching card
                let paused = self.core.store.lock().unwrap().settings.watching_paused;
                egui::Frame::NONE
                    .fill(BG_CARD)
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::symmetric(11, 9))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            status_dot(
                                ui,
                                if paused { WARN } else { OK },
                                4.0,
                            );
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(if paused { "Paused" } else { "Watching" })
                                        .size(13.0)
                                        .strong()
                                        .color(TEXT),
                                );
                                ui.label(
                                    RichText::new(if paused {
                                        "Rules wait for Run Now"
                                    } else {
                                        "Rules run automatically"
                                    })
                                    .size(10.0)
                                    .color(if paused { WARN } else { TEXT_DIM }),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let mut on = !paused;
                                    if switch_ui(ui, &mut on) {
                                        let mut s = self.core.store.lock().unwrap();
                                        s.settings.watching_paused = !on;
                                        drop(s);
                                        self.toast(if on {
                                            "Watching folders again"
                                        } else {
                                            "Paused — rules only run with Run Now"
                                        });
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(16.0);

                // folders header
                ui.horizontal(|ui| {
                    section_label(ui, "Watched folders");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let add = ui.add(
                            egui::Button::new(RichText::new("+").size(13.0).color(TEXT))
                                .fill(BG_CARD_HI)
                                .corner_radius(6.0)
                                .min_size(egui::vec2(24.0, 22.0)),
                        );
                        if add.on_hover_text("Watch another folder").clicked() {
                            self.pick_folder();
                        }
                    });
                });
                ui.add_space(6.0);

                let folders: Vec<Folder> = {
                    let store = self.core.store.lock().unwrap();
                    store.folders_sorted().into_iter().cloned().collect()
                };
                if folders.is_empty() {
                    ui.label(
                        RichText::new("No folders yet. Press + to pick one.")
                            .size(11.0)
                            .color(TEXT_FAINT),
                    );
                }
                let mut select: Option<String> = None;
                let mut toggles: Vec<(String, bool)> = vec![];
                let mut remove: Option<String> = None;
                let mut reveal: Option<String> = None;
                egui::ScrollArea::vertical()
                    .id_salt("folder_scroll")
                    .auto_shrink([false, false])
                    .max_height((ui.available_height() - 54.0).max(80.0))
                    .show(ui, |ui| {
                        for f in &folders {
                            let selected = self.selected_folder.as_deref() == Some(f.id.as_str());
                            let name = last_component(&f.path);
                            let full = shellexpand(&f.path);
                            let mut on = f.enabled;
                            let inner = egui::Frame::NONE
                                .fill(if selected {
                                    Color32::from_rgb(24, 30, 42)
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .corner_radius(9.0)
                                .inner_margin(egui::Margin::symmetric(8, 7))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        folder_mark(
                                            ui,
                                            18.0,
                                            if selected { ACCENT } else { ACCENT_DIM },
                                        );
                                        let controls = 34.0 + ui.spacing().item_spacing.x * 2.0;
                                        let text_w =
                                            (ui.available_width() - controls).max(60.0);
                                        ui.vertical(|ui| {
                                            ui.set_width(text_w);
                                            let missing = !std::path::Path::new(&full).is_dir();
                                            ui.horizontal(|ui| {
                                                if missing {
                                                    status_dot(ui, BAD, 3.0);
                                                }
                                                let name_resp = ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&name)
                                                            .size(13.0)
                                                            .strong()
                                                            .color(if selected {
                                                                TEXT
                                                            } else {
                                                                TEXT_DIM
                                                            }),
                                                    )
                                                    .truncate(),
                                                );
                                                if missing {
                                                    name_resp.on_hover_text(format!(
                                                        "Folder not found: {}",
                                                        full
                                                    ));
                                                }
                                            });
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&full)
                                                        .size(9.0)
                                                        .color(TEXT_FAINT),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&full);
                                        });
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if switch_ui(ui, &mut on) {
                                                    toggles.push((f.id.clone(), on));
                                                }
                                            },
                                        );
                                    });
                                });
                            let resp = ui.interact(
                                inner.response.rect,
                                egui::Id::unique(("folder", &f.id)),
                                egui::Sense::click(),
                            );
                            if resp.hovered() && !selected {
                                ui.painter().rect_filled(
                                    inner.response.rect,
                                    9.0,
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 6),
                                );
                            }
                            if resp.clicked() {
                                select = Some(f.id.clone());
                            }
                            resp.context_menu(|ui| {
                                if ui.button("Reveal in Finder").clicked() {
                                    reveal = Some(f.path.clone());
                                }
                                if ui.button("Remove folder").clicked() {
                                    remove = Some(f.id.clone());
                                }
                            });
                            ui.add_space(2.0);
                        }
                    });

                for (id, on) in toggles {
                    if let Some(f) = self.core.store.lock().unwrap().folders.iter_mut().find(|f| f.id == id) {
                        f.enabled = on;
                    }
                }
                if let Some(sel) = select {
                    self.selected_folder = Some(sel);
                    self.preview.clear();
                }
                if let Some(path) = reveal {
                    let _ = std::process::Command::new("/usr/bin/open")
                        .arg("-R")
                        .arg(shellexpand(&path))
                        .spawn();
                }
                if let Some(id) = remove {
                    let (name, n_rules) = {
                        let store = self.core.store.lock().unwrap();
                        let name = store
                            .folders
                            .iter()
                            .find(|f| f.id == id)
                            .map(|f| last_component(&f.path))
                            .unwrap_or_default();
                        let n = store.rules.iter().filter(|r| r.folder_id == id).count();
                        (name, n)
                    };
                    {
                        let mut store = self.core.store.lock().unwrap();
                        store.folders.retain(|f| f.id != id);
                        store.rules.retain(|r| r.folder_id != id);
                    }
                    if self.selected_folder.as_deref() == Some(id.as_str()) {
                        self.selected_folder = self
                            .core
                            .store
                            .lock()
                            .unwrap()
                            .folders_sorted()
                            .first()
                            .map(|f| f.id.clone());
                    }
                    self.autosave(true);
                    self.toast(format!("Removed {} and its {} rule(s)", name, n_rules));
                }

                // footer
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(6.0);
                    let saved = self
                        .saved_at
                        .map(|t| t.elapsed().as_secs() < 3)
                        .unwrap_or(false);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if saved { "Saved" } else { "" })
                                .size(9.5)
                                .color(TEXT_FAINT),
                        );
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                let label = "Settings";
                                let w = ui.available_width();
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(label).size(12.0).color(TEXT),
                                        )
                                        .fill(BG_CARD)
                                        .stroke(Stroke::new(1.0, BORDER))
                                        .corner_radius(8.0)
                                        .min_size(egui::vec2(w, 28.0)),
                                    )
                                    .clicked()
                                {
                                    self.settings_open = !self.settings_open;
                                }
                            },
                        );
                    });
                });
            });
    }

    // ---------- main area ----------

    fn main_panel(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(BG_APP).inner_margin(egui::Margin {
                left: 22,
                right: 22,
                top: 16,
                bottom: 14,
            }))
            .show(ui, |ui| {
                if self.settings_open {
                    self.show_settings(ui);
                    return;
                }
                let Some(folder) = self.current_folder() else {
                    empty_state(
                        ui,
                        "No folder selected",
                        "Add a watched folder in the sidebar, then give it rules.",
                    );
                    return;
                };
                self.header(ui, &folder);
                ui.add_space(12.0);
                match self.tab {
                    Tab::Rules => self.show_rules(ui, &folder.id),
                    Tab::Preview => self.show_preview(ui),
                    Tab::History => self.show_history(ui, &folder.id),
                }
            });
    }

    fn current_folder(&self) -> Option<Folder> {
        let id = self.selected_folder.clone()?;
        self.core
            .store
            .lock()
            .unwrap()
            .folders
            .iter()
            .find(|f| f.id == id)
            .cloned()
    }

    fn header(&mut self, ui: &mut egui::Ui, folder: &Folder) {
        ui.horizontal(|ui| {
            folder_mark(ui, 22.0, ACCENT_DIM);
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(last_component(&folder.path))
                        .size(19.0)
                        .strong()
                        .color(TEXT),
                );
                ui.label(
                    RichText::new(shellexpand(&folder.path))
                        .size(10.0)
                        .color(TEXT_FAINT),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let st = self.core.status.lock().unwrap().clone();
                if !st.is_empty() {
                    ui.label(RichText::new(st).size(10.5).color(TEXT_FAINT));
                }
            });
        });
        ui.add_space(12.0);

        let rule_count = self
            .core
            .store
            .lock()
            .unwrap()
            .rules
            .iter()
            .filter(|r| r.folder_id == folder.id)
            .count();

        ui.horizontal(|ui| {
            // segmented tabs
            egui::Frame::NONE
                .fill(BG_CARD)
                .corner_radius(9.0)
                .inner_margin(egui::Margin::same(3))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (t, label, count) in [
                            (Tab::Rules, "Rules", Some(rule_count)),
                            (Tab::Preview, "Preview", None),
                            (Tab::History, "History", None),
                        ] {
                            let sel = self.tab == t;
                            let btn = egui::Button::new(
                                RichText::new(label)
                                    .size(12.0)
                                    .color(if sel { TEXT } else { TEXT_DIM }),
                            )
                            .fill(if sel { BG_CARD_HI } else { Color32::TRANSPARENT })
                            .stroke(Stroke::NONE)
                            .corner_radius(7.0)
                            .min_size(egui::vec2(92.0, 24.0));
                            let r = ui.add(btn);
                            if let Some(n) = count {
                                let pos = r.rect.right_center() - egui::vec2(9.0, 0.0);
                                ui.painter().text(
                                    pos,
                                    Align2::RIGHT_CENTER,
                                    n.to_string(),
                                    FontId::proportional(9.5),
                                    TEXT_FAINT,
                                );
                            }
                            if r.clicked() {
                                self.tab = t;
                            }
                        }
                    });
                });
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary(ui, "Dry run", 84.0).clicked() {
                    self.tab = Tab::Preview;
                    self.run_now(&folder.id, true);
                }
                if secondary(ui, "Run now", 84.0).clicked() {
                    self.run_now(&folder.id, false);
                }
                if primary(ui, "+  New rule", 104.0).clicked() {
                    self.start_new_rule(&folder.id);
                }
            });
        });
        ui.add_space(10.0);
    }

    fn start_new_rule(&mut self, folder_id: &str) {
        let mut rule = Rule::new(folder_id, 0);
        rule.name = "New rule".into();
        rule.recursion_depth = u32::MAX;
        self.editing = Some(rule);
        self.editing_is_new = true;
        self.validation.clear();
        self.tab = Tab::Rules;
    }

    fn cancel_editor(&mut self) {
        self.editing = None;
        self.editing_is_new = false;
        self.validation.clear();
    }

    fn pick_folder(&mut self) {
        let Some(path) = pick_folder_dialog() else {
            return;
        };
        let path = path.trim_end_matches('/').to_string();
        let duplicate = {
            let store = self.core.store.lock().unwrap();
            store
                .folders
                .iter()
                .any(|f| shellexpand(&f.path) == path)
        };
        if duplicate {
            self.toast("That folder is already watched");
            return;
        }
        let id = {
            let mut store = self.core.store.lock().unwrap();
            let priority = store.folders.len() as u64;
            let id = new_id();
            store.folders.push(Folder {
                id: id.clone(),
                path: path.clone(),
                enabled: true,
                priority,
                created_at: now_secs(),
            });
            id
        };
        // everything already in the folder counts as seen, so adding a folder
        // never re-processes the files that were already there
        if let Ok(mut seen) = self.core.seen.lock() {
            for p in engine::walk(&PathBuf::from(&path), u32::MAX) {
                seen.insert(crate::fingerprint(&p));
            }
        }
        self.selected_folder = Some(id);
        self.autosave(true);
        self.toast(format!("Watching {}", last_component(&path)));
    }

    // ---------- rules ----------

    fn show_rules(&mut self, ui: &mut egui::Ui, folder_id: &str) {
        let rules: Vec<Rule> = {
            let store = self.core.store.lock().unwrap();
            let mut v: Vec<Rule> = store
                .rules
                .iter()
                .filter(|r| r.folder_id == folder_id)
                .cloned()
                .collect();
            v.sort_by_key(|r| (r.priority, r.created_at));
            v
        };
        if rules.is_empty() {
            empty_state(
                ui,
                "No rules yet",
                "A rule has conditions (which files) and actions (what happens). Press New rule to start.",
            );
            return;
        }
        let mut intent = RuleIntent::default();
        egui::ScrollArea::vertical()
            .id_salt("rules_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                ui.add_space(2.0);
                for (i, rule) in rules.iter().enumerate() {
                    let runs = self.runs_for(&rule.id, 30);
                    let editing_this = self
                        .editing
                        .as_ref()
                        .map(|e| e.id == rule.id)
                        .unwrap_or(false);
                    let collapsed = self.collapsed_rules.contains(&rule.id);
                    let drop_resp =
                        rule_card(ui, rule, runs, collapsed, editing_this, i, &mut intent);
                    let _ = drop_resp;
                    ui.add_space(8.0);
                }
                ui.add_space(14.0);
            });
        self.apply_intent(intent, folder_id);
    }

    fn apply_intent(&mut self, intent: RuleIntent, folder_id: &str) {
        if let Some(id) = intent.collapse {
            if !self.collapsed_rules.remove(&id) {
                self.collapsed_rules.insert(id);
            }
        }
        if let Some((id, on)) = intent.toggle {
            if let Some(r) = self
                .core
                .store
                .lock()
                .unwrap()
                .rules
                .iter_mut()
                .find(|r| r.id == id)
            {
                r.enabled = on;
            }
        }
        if let Some(id) = intent.edit {
            if let Some(rule) = self
                .core
                .store
                .lock()
                .unwrap()
                .rules
                .iter()
                .find(|r| r.id == id)
                .cloned()
            {
                self.editing = Some(rule);
                self.editing_is_new = false;
                self.validation.clear();
            }
        }
        if let Some(id) = intent.duplicate {
            let mut store = self.core.store.lock().unwrap();
            if let Some(orig) = store.rules.iter().find(|r| r.id == id).cloned() {
                let mut copy = orig;
                copy.id = new_id();
                copy.name = format!("{} copy", copy.name);
                copy.priority = store.next_rule_priority(folder_id);
                copy.created_at = now_secs();
                for c in copy.mandatory.iter_mut().chain(copy.optional.iter_mut()) {
                    c.id = new_id();
                }
                for a in copy.actions.iter_mut() {
                    a.id = new_id();
                }
                store.rules.push(copy);
            }
        }
        if let Some(id) = intent.delete {
            let mut store = self.core.store.lock().unwrap();
            store.rules.retain(|r| r.id != id);
            if self.editing.as_ref().map(|e| e.id == id).unwrap_or(false) {
                self.editing = None;
            }
        }
        if let Some((src, target)) = intent.reorder {
            let mut order: Vec<String> = {
                let store = self.core.store.lock().unwrap();
                let mut v: Vec<&Rule> = store
                    .rules
                    .iter()
                    .filter(|r| r.folder_id == folder_id)
                    .collect();
                v.sort_by_key(|r| (r.priority, r.created_at));
                v.iter().map(|r| r.id.clone()).collect()
            };
            if let Some(from) = order.iter().position(|id| *id == src) {
                let moved = order.remove(from);
                let to = target.min(order.len());
                order.insert(to, moved);
                let mut store = self.core.store.lock().unwrap();
                for (i, id) in order.iter().enumerate() {
                    if let Some(r) = store.rules.iter_mut().find(|r| &r.id == id) {
                        r.priority = i as u64;
                    }
                }
            }
        }
    }

    /// Run (or dry-run) one folder's rules, then record the outcome.
    fn run_now(&mut self, folder_id: &str, dry: bool) {
        let (mut results, scanned) = {
            let store = self.core.store.lock().unwrap();
            let Some(folder) = store.folders.iter().find(|f| f.id == folder_id) else {
                return;
            };
            let rules: Vec<Rule> = store.rules_for(folder_id).into_iter().cloned().collect();
            let root = PathBuf::from(shellexpand(&folder.path));
            let max_depth = rules
                .iter()
                .filter(|r| dry || r.enabled)
                .map(|r| r.max_depth())
                .max()
                .unwrap_or(0);
            let files = engine::walk(&root, max_depth);
            let out = engine::run_rules(&rules, &root, &files, &new_id(), dry, true);
            (out, files.len())
        };
        let limit = self
            .core
            .store
            .lock()
            .unwrap()
            .settings
            .preview_limit
            .max(1);

        if dry {
            let matched = results.len();
            self.preview_truncated = matched > limit;
            results.truncate(limit);
            self.preview = results;
            self.preview_scanned = scanned;
            *self.core.status.lock().unwrap() = format!(
                "Dry run: {} match{} in {} file{}",
                matched,
                if matched == 1 { "" } else { "es" },
                scanned,
                if scanned == 1 { "" } else { "s" }
            );
            self.toast(format!(
                "Dry run finished — {} match{} (nothing changed)",
                matched,
                if matched == 1 { "" } else { "es" }
            ));
            return;
        }

        let applied = results
            .iter()
            .filter(|r| r.outcome == engine::Outcome::Applied)
            .count();
        let failed = results
            .iter()
            .filter(|r| matches!(r.outcome, engine::Outcome::Failed(_)))
            .count();
        let skipped = results
            .iter()
            .filter(|r| matches!(r.outcome, engine::Outcome::Skipped(_)))
            .count();
        {
            let mut store = self.core.store.lock().unwrap();
            let batch = new_id();
            for r in &results {
                store.history.push(HistoryEntry {
                    id: new_id(),
                    batch_id: batch.clone(),
                    rule_id: Some(r.rule_id.clone()),
                    rule_name: r.rule_name.clone(),
                    action_kind: r.action_summary.first().cloned().unwrap_or_default(),
                    original_path: r.path.clone(),
                    result_path: r.final_path.clone().unwrap_or_default(),
                    undo: r.undo.clone(),
                    reversible: r.undo.is_some(),
                    status: r.outcome.status().into(),
                    message: r.action_summary.first().cloned(),
                    created_at: now_secs(),
                });
            }
            store.prune_history(now_secs());
        }
        *self.core.status.lock().unwrap() = if results.is_empty() {
            "Run finished: no matching files".to_string()
        } else {
            format!(
                "Run finished: {} applied · {} skipped · {} failed",
                applied, skipped, failed
            )
        };
        self.autosave(true);
        self.toast(if results.is_empty() {
            "No files matched".to_string()
        } else if failed > 0 {
            format!("{} applied, {} failed — see History", applied, failed)
        } else {
            format!("{} file{} processed", applied, if applied == 1 { "" } else { "s" })
        });
    }

    // ---------- preview ----------

    fn show_preview(&mut self, ui: &mut egui::Ui) {
        let limit = self
            .core
            .store
            .lock()
            .unwrap()
            .settings
            .preview_limit
            .max(1);
        if self.preview.is_empty() {
            empty_state(
                ui,
                "Nothing to preview yet",
                "Press Dry run to see which files would match, without touching anything.",
            );
            return;
        }
        let shown = self.preview.len().min(limit);
        ui.label(
            RichText::new(format!(
                "{} scanned · {} match{} shown",
                self.preview_scanned,
                shown,
                if shown == 1 { "" } else { "es" }
            ))
            .size(10.5)
            .color(TEXT_FAINT),
        );
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("preview_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                for r in self.preview.iter().take(shown) {
                    let (label, color) = match r.outcome.status() {
                        "would_run" => ("WOULD RUN", OK),
                        "would_skip" => ("WOULD SKIP", TEXT_DIM),
                        "needs_confirmation" => ("NEEDS OK", WARN),
                        "blocked_by_conflict" => ("CONFLICT", BAD),
                        "failed" => ("FAILED", BAD),
                        _ => ("SKIP", TEXT_DIM),
                    };
                    egui::Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(9.0)
                        .inner_margin(egui::Margin::symmetric(11, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                status_dot(ui, color, 3.5);
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(&r.path)
                                            .size(12.0)
                                            .monospace()
                                            .color(TEXT),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        soft_pill(ui, &r.rule_name);
                                        ui.label(
                                            RichText::new(label).size(9.5).strong().color(color),
                                        );
                                    });
                                    for (cond, matched) in &r.condition_preview {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} {}",
                                                if *matched { "✓" } else { "✕" },
                                                cond
                                            ))
                                            .size(10.5)
                                            .color(if *matched { TEXT_DIM } else { TEXT_FAINT }),
                                        );
                                    }
                                    for a in &r.action_summary {
                                        ui.label(
                                            RichText::new(format!("→ {}", a))
                                                .size(10.5)
                                                .color(ACCENT_TEXT),
                                        );
                                    }
                                });
                            });
                        });
                    ui.add_space(5.0);
                }
                if self.preview_truncated {
                    ui.label(
                        RichText::new(format!(
                            "Stopped at the preview limit ({}). Raise it in Settings or narrow the rule.",
                            limit
                        ))
                        .size(10.5)
                        .color(WARN),
                    );
                }
            });
    }

    // ---------- history ----------

    fn show_history(&mut self, ui: &mut egui::Ui, folder_id: &str) {
        let entries: Vec<HistoryEntry> = {
            let store = self.core.store.lock().unwrap();
            let rule_ids: HashSet<String> = store
                .rules
                .iter()
                .filter(|r| r.folder_id == folder_id)
                .map(|r| r.id.clone())
                .collect();
            let mut h: Vec<HistoryEntry> = store
                .history
                .iter()
                .filter(|e| {
                    e.rule_id
                        .as_ref()
                        .map(|id| rule_ids.contains(id))
                        .unwrap_or(false)
                })
                .cloned()
                .collect();
            h.sort_by(|a, b| b.created_at.cmp(&a.created_at));
            h
        };
        if entries.is_empty() {
            empty_state(
                ui,
                "No activity yet",
                "Every file your rules touch lands here, with Undo when the action is reversible.",
            );
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let mut stats: Vec<(String, usize, usize)> = vec![];
            for e in &entries {
                let slot = match stats.iter_mut().find(|s| s.0 == e.rule_name) {
                    Some(s) => s,
                    None => {
                        stats.push((e.rule_name.clone(), 0, 0));
                        stats.last_mut().unwrap()
                    }
                };
                if e.status == "failed" {
                    slot.2 += 1;
                } else {
                    slot.1 += 1;
                }
            }
            for (name, ok, fail) in stats {
                let text = if fail > 0 {
                    format!("{}  {} ok · {} failed", name, ok, fail)
                } else {
                    format!("{}  {} ok", name, ok)
                };
                soft_pill(ui, &text);
            }
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("history_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                for e in &entries {
                    let (color, label) = match e.status.as_str() {
                        "applied" => (OK, "APPLIED"),
                        "undone" => (ACCENT, "UNDONE"),
                        "failed" => (BAD, "FAILED"),
                        "skipped" => (TEXT_FAINT, "SKIPPED"),
                        "needs_confirmation" => (WARN, "NEEDS OK"),
                        _ => (TEXT_FAINT, "?"),
                    };
                    egui::Frame::NONE
                        .fill(BG_CARD)
                        .corner_radius(9.0)
                        .inner_margin(egui::Margin::symmetric(11, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                status_dot(ui, color, 3.5);
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(shorten_middle(&e.original_path, 78))
                                            .size(11.5)
                                            .monospace()
                                            .color(TEXT),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new(&e.rule_name)
                                                .size(10.5)
                                                .color(ACCENT_TEXT),
                                        );
                                        ui.label(
                                            RichText::new(label).size(9.5).strong().color(color),
                                        );
                                        ui.label(
                                            RichText::new(human_time(e.created_at))
                                                .size(9.5)
                                                .color(TEXT_FAINT),
                                        );
                                        if let Some(m) = &e.message {
                                            ui.label(
                                                RichText::new(shorten_tail(m, 60))
                                                    .size(9.5)
                                                    .color(TEXT_FAINT),
                                            );
                                        }
                                    });
                                });
                                if e.status == "applied" && e.reversible {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ghost(ui, "Undo").clicked() {
                                                let mut store =
                                                    self.core.store.lock().unwrap();
                                                if let Some(entry) = store
                                                    .history
                                                    .iter_mut()
                                                    .find(|x| x.id == e.id)
                                                {
                                                    match engine::undo_entry(entry) {
                                                        Ok(msg) => {
                                                            drop(store);
                                                            self.toast(msg);
                                                        }
                                                        Err(err) => {
                                                            drop(store);
                                                            self.toast_err(format!(
                                                                "Can't undo: {}",
                                                                err
                                                            ));
                                                        }
                                                    }
                                                }
                                            }
                                        },
                                    );
                                }
                            });
                        });
                    ui.add_space(5.0);
                }
            });
    }

    // ---------- settings ----------

    fn show_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Settings").size(19.0).strong().color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary(ui, "Done", 74.0).clicked() {
                    self.settings_open = false;
                }
            });
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new("Changes apply immediately and are saved automatically.")
                .size(10.5)
                .color(TEXT_FAINT),
        );
        ui.add_space(10.0);

        egui::ScrollArea::vertical()
            .id_salt("settings_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut store = self.core.store.lock().unwrap();
                let mut launch_change: Option<bool> = None;
                let mut dock_change: Option<bool> = None;
                let s = &mut store.settings;

                setting_card(ui, "Watching", |ui| {
                    setting_row(
                        ui,
                        "Watch folders automatically",
                        "Off means rules only run when you press Run now.",
                        |ui| {
                            let mut on = !s.watching_paused;
                            if switch_ui(ui, &mut on) {
                                s.watching_paused = !on;
                            }
                        },
                    );
                    setting_row(
                        ui,
                        "Settle time",
                        "How long a file must sit still before rules look at it.",
                        |ui| {
                            ui.add(
                                egui::DragValue::new(&mut s.settle_interval_secs)
                                    .speed(0.1)
                                    .range(0.2..=60.0)
                                    .suffix(" s"),
                            );
                        },
                    );
                    setting_row(
                        ui,
                        "Notify me",
                        "Post a macOS notification when automatic rules process files.",
                        |ui| {
                            let mut on = s.notifications;
                            if switch_ui(ui, &mut on) {
                                s.notifications = on;
                            }
                        },
                    );
                });
                ui.add_space(10.0);

                setting_card(ui, "History & preview", |ui| {
                    setting_row(
                        ui,
                        "Keep history for",
                        "Older entries are pruned automatically.",
                        |ui| {
                            ui.add(
                                egui::DragValue::new(&mut s.history_max_days)
                                    .range(30..=365)
                                    .suffix(" days"),
                            );
                        },
                    );
                    setting_row(
                        ui,
                        "Preview match limit",
                        "Dry run stops after this many matches.",
                        |ui| {
                            ui.add(egui::DragValue::new(&mut s.preview_limit).range(10..=5000));
                        },
                    );
                });
                ui.add_space(10.0);

                setting_card(ui, "App", |ui| {
                    setting_row(
                        ui,
                        "Launch at login",
                        "Adds a LaunchAgent so Riverrun starts in the background.",
                        |ui| {
                            let mut on = s.launch_at_login;
                            if switch_ui(ui, &mut on) {
                                launch_change = Some(on);
                            }
                        },
                    );
                    setting_row(
                        ui,
                        "Show Dock icon",
                        "Turn it off to live in the menu bar only.",
                        |ui| {
                            let mut on = s.show_dock_icon;
                            if switch_ui(ui, &mut on) {
                                dock_change = Some(on);
                            }
                        },
                    );
                });
                ui.add_space(10.0);

                // custom tags
                let mut tags: Vec<String> = store.custom_tags.iter().map(|t| t.name.clone()).collect();
                let mut add_tag = false;
                setting_card(ui, "Custom tags", |ui| {
                    ui.label(
                        RichText::new("Saved tag names you can pick from in Add tag actions.")
                            .size(10.5)
                            .color(TEXT_FAINT),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        let mut remove: Option<String> = None;
                        for t in &tags {
                            let r = ui.add(
                                egui::Button::new(
                                    RichText::new(format!("{}  ×", t)).size(11.5).color(TEXT),
                                )
                                .fill(BG_CARD_HI)
                                .corner_radius(6.0)
                                .min_size(egui::vec2(0.0, 22.0)),
                            );
                            if r.on_hover_text("Remove").clicked() {
                                remove = Some(t.clone());
                            }
                        }
                        if let Some(t) = remove {
                            tags.retain(|x| x != &t);
                        }
                        let r = ui.add(
                            egui::Button::new(RichText::new("+ tag").size(11.5).color(ACCENT_TEXT))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::new(1.0, BORDER))
                                .corner_radius(6.0)
                                .min_size(egui::vec2(0.0, 22.0)),
                        );
                        if r.clicked() {
                            add_tag = true;
                        }
                    });
                    if add_tag {
                        let existing: Vec<String> =
                            store.custom_tags.iter().map(|t| t.name.clone()).collect();
                        if let Some(name) = prompt_text("New tag name", &existing) {
                            store.custom_tags.push(CustomTag { name });
                        }
                    }
                });
                store.custom_tags = tags.into_iter().map(|name| CustomTag { name }).collect();
                ui.add_space(16.0);

                drop(store);

                if let Some(on) = dock_change {
                    self.core.store.lock().unwrap().settings.show_dock_icon = on;
                    crate::set_dock_icon_visible(on);
                }
                if let Some(on) = launch_change {
                    match crate::set_launch_at_login(on) {
                        Ok(()) => {
                            self.core.store.lock().unwrap().settings.launch_at_login = on;
                            self.toast(if on {
                                "Riverrun will start at login"
                            } else {
                                "Launch at login turned off"
                            });
                        }
                        Err(e) => {
                            self.core.store.lock().unwrap().settings.launch_at_login = false;
                            let _ = crate::set_launch_at_login(false);
                            self.toast_err(format!("Launch at login failed: {}", e));
                        }
                    }
                }
            });
    }

    // ---------- editor ----------

    fn show_editor(&mut self, ui: &mut egui::Ui) {
        let Some(mut rule) = self.editing.clone() else {
            return;
        };
        let mut save = false;
        let mut cancel = false;

        egui::Panel::bottom("editor_footer")
            .exact_size(60.0)
            .frame(
                egui::Frame::NONE
                    .fill(BG_CARD)
                    .inner_margin(egui::Margin::symmetric(14, 12)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if primary(ui, "Save rule", 104.0).clicked() {
                        save = true;
                    }
                    if secondary(ui, "Cancel", 84.0).clicked() {
                        cancel = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ghost(ui, "×").clicked() {
                            cancel = true;
                        }
                    });
                });
            });

        egui::ScrollArea::vertical()
            .id_salt("editor_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(if self.editing_is_new {
                                "New rule"
                            } else {
                                "Edit rule"
                            })
                            .size(15.0)
                            .strong()
                            .color(TEXT),
                        );
                        ui.label(
                            RichText::new(
                                "Every ALL condition must match. ANY conditions only need one of them.",
                            )
                                .size(10.0)
                                .color(TEXT_FAINT),
                        );
                    });
                });
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 16.0).max(200.0));
                        ui.label(RichText::new("Name").size(10.5).color(TEXT_FAINT));
                        field(ui, &mut rule.name, "e.g. Invoices to Archive", f32::INFINITY);
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Folder scope").size(10.5).color(TEXT_FAINT),
                                );
                                egui::ComboBox::from_id_salt("scope")
                                    .selected_text(rule.scope_label())
                                    .width(160.0)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut rule.recursion_depth,
                                            0,
                                            "Source folder only",
                                        );
                                        for n in 1..=5 {
                                            ui.selectable_value(
                                                &mut rule.recursion_depth,
                                                n,
                                                format!("{} subfolder level(s)", n),
                                            );
                                        }
                                        ui.selectable_value(
                                            &mut rule.recursion_depth,
                                            u32::MAX,
                                            "All subfolder levels",
                                        );
                                    });
                            });
                            ui.vertical(|ui| {
                                ui.label(RichText::new("When").size(10.5).color(TEXT_FAINT));
                                egui::ComboBox::from_id_salt("auto")
                                    .selected_text(if rule.auto_run {
                                        "Watch + Run now"
                                    } else {
                                        "Run now only"
                                    })
                                    .width(150.0)
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut rule.auto_run,
                                            true,
                                            "Watch + Run now",
                                        );
                                        ui.selectable_value(
                                            &mut rule.auto_run,
                                            false,
                                            "Run now only",
                                        );
                                    });
                            });
                        });
                    });
                });
                ui.add_space(10.0);

                // conditions
                condition_group(ui, "All of", &mut rule.mandatory, ACCENT_DIM, true);
                ui.add_space(6.0);
                condition_group(ui, "Any of", &mut rule.optional, BORDER, false);
                ui.add_space(8.0);

                // actions
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    ui.label(RichText::new("THEN").size(10.0).strong().color(TEXT_FAINT));
                    ui.label(
                        RichText::new("runs top to bottom for every matching file")
                            .size(10.0)
                            .color(TEXT_FAINT),
                    );
                });
                ui.add_space(4.0);

                let custom_tags: Vec<String> = self
                    .core
                    .store
                    .lock()
                    .unwrap()
                    .custom_tags
                    .iter()
                    .map(|t| t.name.clone())
                    .collect();
                let mut remove_action: Option<usize> = None;
                for (i, a) in rule.actions.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - 16.0).max(200.0));
                            egui::Frame::NONE
                                .fill(BG_SUNKEN)
                                .corner_radius(8.0)
                                .inner_margin(egui::Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let mut kind = a.kind.clone();
                                        let before = kind.clone();
                                        egui::ComboBox::from_id_salt(("akind", i))
                                            .selected_text(action_label(&kind))
                                            .width(190.0)
                                            .show_ui(ui, |ui| {
                                                for k in ACTIONS {
                                                    ui.selectable_value(
                                                        &mut kind,
                                                        k.to_string(),
                                                        action_label(k),
                                                    );
                                                }
                                            });
                                        if kind != before {
                                            a.kind = kind;
                                            a.params = default_params(&a.kind);
                                        }
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new("\u{00d7}")
                                                                .size(12.0)
                                                                .color(TEXT_DIM),
                                                        )
                                                        .fill(Color32::TRANSPARENT)
                                                        .stroke(Stroke::new(1.0, BORDER))
                                                        .corner_radius(6.0)
                                                        .min_size(egui::vec2(24.0, 22.0)),
                                                    )
                                                    .on_hover_text("Remove this action")
                                                    .clicked()
                                                {
                                                    remove_action = Some(i);
                                                }
                                            },
                                        );
                                    });
                                    for p in action_params(&a.kind) {
                                        action_param_ui(ui, a, *p, i, &custom_tags);
                                    }
                                    if a.kind == "delete" {
                                        ui.label(
                                            RichText::new(
                                                "Permanent. There is no undo for this action.",
                                            )
                                            .size(10.0)
                                            .color(BAD),
                                        );
                                    }
                                });
                        });
                    });
                    ui.add_space(4.0);
                }
                if let Some(i) = remove_action {
                    rule.actions.remove(i);
                    for (n, a) in rule.actions.iter_mut().enumerate() {
                        a.position = n;
                    }
                }
                if rule.actions.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        ui.label(
                            RichText::new("No actions yet")
                                .size(11.0)
                                .color(WARN),
                        );
                    });
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    let mut pick: Option<&'static str> = None;
                    egui::ComboBox::from_id_salt("add_action")
                        .selected_text("+ Add action")
                        .width(190.0)
                        .show_ui(ui, |ui| {
                            for k in ACTIONS {
                                if ui.selectable_label(false, action_label(k)).clicked() {
                                    pick = Some(k);
                                }
                            }
                        });
                    if let Some(k) = pick {
                        rule.actions.push(Action {
                            id: new_id(),
                            kind: k.to_string(),
                            params: default_params(k),
                            position: rule.actions.len(),
                        });
                    }
                });

                if !self.validation.is_empty() {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        ui.vertical(|ui| {
                            egui::Frame::NONE
                                .fill(Color32::from_rgb(48, 30, 26))
                                .stroke(Stroke::new(1.0, Color32::from_rgb(96, 56, 44)))
                                .corner_radius(8.0)
                                .inner_margin(egui::Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(360.0);
                                    for v in &self.validation {
                                        ui.label(
                                            RichText::new(format!("! {}", v))
                                                .size(11.0)
                                                .color(WARN),
                                        );
                                    }
                                });
                        });
                    });
                }
                ui.add_space(14.0);
            });

        if save {
            self.validation = engine::validate_rule(&rule);
            if self.validation.is_empty() {
                {
                    let mut store = self.core.store.lock().unwrap();
                    match store.rules.iter_mut().find(|r| r.id == rule.id) {
                        Some(existing) => *existing = rule.clone(),
                        None => {
                            rule.priority = store.next_rule_priority(&rule.folder_id);
                            store.rules.push(rule.clone());
                        }
                    }
                }
                self.editing = None;
                self.editing_is_new = false;
                self.validation.clear();
                self.autosave(true);
                self.toast(format!("Saved \u{201c}{}\u{201d}", rule.name));
            } else {
                // keep this frame's edits so nothing typed is lost
                self.editing = Some(rule);
            }
        } else if cancel {
            self.cancel_editor();
        } else {
            self.editing = Some(rule);
        }
    }
}

// ---------- rule card (free fn: no self borrow inside drag source) ----------

fn rule_card(
    ui: &mut egui::Ui,
    rule: &Rule,
    runs: usize,
    collapsed: bool,
    editing_this: bool,
    index: usize,
    intent: &mut RuleIntent,
) -> egui::Response {
    let fill = if editing_this { BG_SELECTED } else { BG_CARD };
    let stroke = if editing_this { ACCENT } else { BORDER_SOFT };
    let mut grip_rect: Option<egui::Rect> = None;
    let inner = egui::Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(11.0)
        .inner_margin(egui::Margin {
            left: 12,
            right: 10,
            top: 9,
            bottom: 11,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                grip_rect = Some(grip(ui));
                let mut on = rule.enabled;
                if switch_ui(ui, &mut on) {
                    intent.toggle = Some((rule.id.clone(), on));
                }
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&rule.name)
                                .size(14.5)
                                .strong()
                                .color(if rule.enabled { TEXT } else { TEXT_DIM }),
                        );
                        if !rule.auto_run {
                            soft_pill(ui, "run now only");
                        }
                        if rule.recursion_depth != 0 {
                            soft_pill(ui, &rule.scope_label());
                        }
                    });
                    let detail = if runs == 0 {
                        "not run in the last 30 days".to_string()
                    } else {
                        format!("{} run{} in 30 days", runs, if runs == 1 { "" } else { "s" })
                    };
                    ui.label(RichText::new(detail).size(9.5).color(TEXT_FAINT));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if ghost_danger(ui, "Delete").clicked() {
                        intent.delete = Some(rule.id.clone());
                    }
                    if ghost(ui, "Duplicate").clicked() {
                        intent.duplicate = Some(rule.id.clone());
                    }
                    if ghost(ui, "Edit").clicked() {
                        intent.edit = Some(rule.id.clone());
                    }
                    let chev = if collapsed { "▸" } else { "▾" };
                    if ghost(ui, chev).clicked() {
                        intent.collapse = Some(rule.id.clone());
                    }
                });
            });

            if !collapsed {
                ui.add_space(9.0);
                let body_w = ui.available_width();
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        ui.set_width((body_w - 24.0).max(160.0));
                        if rule.mandatory.is_empty() && rule.optional.is_empty() {
                            ui.label(
                                RichText::new("Matches every file in scope")
                                    .size(11.5)
                                    .color(WARN),
                            );
                        }
                        let many = rule.mandatory.len() + rule.optional.len() > 1;
                        for (i, c) in rule.mandatory.iter().enumerate() {
                            cond_line(
                                ui,
                                c,
                                if i == 0 && many { Some("ALL") } else { None },
                            );
                        }
                        if !rule.optional.is_empty() {
                            if !rule.mandatory.is_empty() {
                                ui.add_space(3.0);
                            }
                            for (i, c) in rule.optional.iter().enumerate() {
                                cond_line(ui, c, if i == 0 { Some("ANY") } else { None });
                            }
                        }
                        ui.add_space(6.0);
                        if rule.actions.is_empty() {
                            ui.label(
                                RichText::new("No actions — this rule only reports matches")
                                    .size(11.0)
                                    .color(WARN),
                            );
                        }
                        for (i, a) in rule.actions.iter().enumerate() {
                            action_line(ui, a, i == 0);
                        }
                    });
                });
            }
        });

    let rect = inner.response.rect;
    if let Some(gr) = grip_rect {
        let drag = ui.interact(
            gr.expand(3.0),
            egui::Id::unique(("rule_grip", &rule.id)),
            egui::Sense::drag(),
        );
        drag.dnd_set_drag_payload(rule.id.clone());
        drag.on_hover_cursor(egui::CursorIcon::Grab);
    }
    if ui.rect_contains_pointer(rect) {
        ui.painter()
            .rect_stroke(rect, 11.0, Stroke::new(1.0, BORDER), StrokeKind::Inside);
    }
    if let Some(src) = inner.response.dnd_hover_payload::<String>() {
        if *src != rule.id {
            ui.painter().rect_stroke(
                rect.expand(1.0),
                12.0,
                Stroke::new(1.5, ACCENT),
                StrokeKind::Inside,
            );
        }
    }
    if let Some(src) = inner.response.dnd_release_payload::<String>() {
        if *src != rule.id {
            intent.reorder = Some(((*src).clone(), index));
        }
    }
    inner.response
}

fn cond_line(ui: &mut egui::Ui, c: &Condition, tag: Option<&str>) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(30.0, 16.0), egui::Sense::hover());
        if let Some(t) = tag {
            ui.painter().text(
                rect.left_center(),
                Align2::LEFT_CENTER,
                t,
                FontId::proportional(9.0),
                TEXT_FAINT,
            );
        }
        chip(ui, kind_label(&c.kind), ACCENT_DIM);
        ui.label(
            RichText::new(operator_label(&c.operator))
                .size(11.5)
                .color(TEXT_DIM),
        );
        ui.add(
            egui::Label::new(
                RichText::new(format!("\u{201c}{}\u{201d}", c.value))
                    .size(11.5)
                    .monospace()
                    .color(TEXT),
            )
            .selectable(false),
        );
    });
}

fn action_line(ui: &mut egui::Ui, a: &Action, first: bool) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(30.0, 16.0), egui::Sense::hover());
        if first {
            ui.painter().text(
                rect.left_center(),
                Align2::LEFT_CENTER,
                "DO",
                FontId::proportional(9.0),
                TEXT_FAINT,
            );
        }
        let (label, detail) = action_inline(a);
        chip(ui, &label, Color32::from_rgb(46, 92, 60));
        if !detail.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(detail)
                        .size(11.5)
                        .monospace()
                        .color(Color32::from_rgb(200, 208, 218)),
                )
                .selectable(false)
                .wrap(),
            );
        }
    });
}

/// Chip text + detail for one action, without echoing the verb twice.
fn action_inline(a: &Action) -> (String, String) {
    let p = &a.params;
    match a.kind.as_str() {
        "move_to_folder" => (
            "Move".into(),
            p.get("destination").cloned().unwrap_or_default(),
        ),
        "copy_to_folder" => (
            "Copy".into(),
            p.get("destination").cloned().unwrap_or_default(),
        ),
        "move_to_trash" => ("Trash".into(), String::new()),
        "delete" => ("Delete forever".into(), String::new()),
        "rename" => (
            "Rename".into(),
            p.get("pattern").cloned().unwrap_or_default(),
        ),
        "add_tag" => ("Tag +".into(), p.get("tags").cloned().unwrap_or_default()),
        "remove_tag" => ("Tag \u{2212}".into(), p.get("tags").cloned().unwrap_or_default()),
        "set_color_label" => (
            "Label".into(),
            p.get("label").cloned().unwrap_or_default(),
        ),
        "run_script" => ("Script".into(), String::new()),
        "run_shortcut" => (
            "Shortcut".into(),
            p.get("shortcut_name").cloned().unwrap_or_default(),
        ),
        "compress" => (
            "Zip".into(),
            {
                let d = p.get("destination").cloned().unwrap_or_default();
                if d.is_empty() {
                    "next to source".to_string()
                } else {
                    d
                }
            },
        ),
        "uncompress" => ("Unzip".into(), "here".into()),
        "import_to_library" => (
            "Import".into(),
            {
                let lib = p
                    .get("library_type")
                    .cloned()
                    .unwrap_or_else(|| "music".into());
                let pl = p.get("target_playlist").cloned().unwrap_or_default();
                if pl.is_empty() {
                    lib
                } else {
                    format!("{} \u{00b7} {}", lib, pl)
                }
            },
        ),
        "open_application" => (
            "Open".into(),
            p.get("application_path").cloned().unwrap_or_default(),
        ),
        "pass_file_to_application" => (
            "Pass to".into(),
            p.get("application_path").cloned().unwrap_or_default(),
        ),
        _ => (action_label(&a.kind).to_string(), String::new()),
    }
}

// ---------- editor widgets ----------

fn condition_group(
    ui: &mut egui::Ui,
    title: &str,
    list: &mut Vec<Condition>,
    tone: Color32,
    mandatory: bool,
) {
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        ui.label(
            RichText::new(title.to_uppercase())
                .size(10.0)
                .strong()
                .color(if mandatory { ACCENT_TEXT } else { TEXT_FAINT }),
        );
        ui.label(
            RichText::new(if mandatory {
                "every one must match"
            } else {
                "optional \u{2014} if any are set, one must match"
            })
            .size(10.0)
            .color(TEXT_FAINT),
        );
    });
    ui.add_space(4.0);

    let mut remove: Option<usize> = None;
    for (i, c) in list.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - 16.0).max(200.0));
                egui::Frame::NONE
                    .fill(BG_SUNKEN)
                    .stroke(Stroke::new(1.0, tone))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let mut kind = c.kind.clone();
                            let before = kind.clone();
                            egui::ComboBox::from_id_salt(("ckind", mandatory, i))
                                .selected_text(kind_label(&kind))
                                .width(126.0)
                                .show_ui(ui, |ui| {
                                    for k in KINDS {
                                        ui.selectable_value(&mut kind, k.to_string(), kind_label(k));
                                    }
                                });
                            if kind != before {
                                c.kind = kind;
                                let allowed = allowed_operators(&c.kind);
                                if !allowed.contains(&c.operator.as_str()) {
                                    c.operator =
                                        allowed.first().copied().unwrap_or("is").to_string();
                                }
                            }
                            egui::ComboBox::from_id_salt(("cop", mandatory, i))
                                .selected_text(operator_label(&c.operator))
                                .width(126.0)
                                .show_ui(ui, |ui| {
                                    for o in allowed_operators(&c.kind) {
                                        ui.selectable_value(
                                            &mut c.operator,
                                            o.to_string(),
                                            operator_label(o),
                                        );
                                    }
                                });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("\u{00d7}").size(12.0).color(TEXT_DIM),
                                            )
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::new(1.0, BORDER))
                                            .corner_radius(6.0)
                                            .min_size(egui::vec2(24.0, 22.0)),
                                        )
                                        .on_hover_text("Remove this condition")
                                        .clicked()
                                    {
                                        remove = Some(i);
                                    }
                                },
                            );
                        });
                        ui.add_space(2.0);
                        condition_value_ui(ui, c, mandatory, i);
                    });
            });
        });
        ui.add_space(4.0);
    }
    if let Some(i) = remove {
        list.remove(i);
    }
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        if ui
            .add(
                egui::Button::new(RichText::new("+ condition").size(11.0).color(ACCENT_TEXT))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(6.0)
                    .min_size(egui::vec2(0.0, 22.0)),
            )
            .clicked()
        {
            list.push(Condition {
                id: new_id(),
                kind: "name".into(),
                operator: "contains".into(),
                value: String::new(),
            });
        }
    });
}

fn condition_value_ui(ui: &mut egui::Ui, c: &mut Condition, mandatory: bool, i: usize) {
    match c.kind.as_str() {
        "color_label" => {
            egui::ComboBox::from_id_salt(("cval", mandatory, i))
                .selected_text(if c.value.is_empty() {
                    "pick a label".to_string()
                } else {
                    c.value.clone()
                })
                .width(150.0)
                .show_ui(ui, |ui| {
                    for l in COLOR_LABELS {
                        ui.selectable_value(&mut c.value, l.to_string(), l);
                    }
                });
        }
        "kind" => {
            egui::ComboBox::from_id_salt(("cvalk", mandatory, i))
                .selected_text(if c.value.is_empty() {
                    "pick a kind".to_string()
                } else {
                    c.value.clone()
                })
                .width(150.0)
                .show_ui(ui, |ui| {
                    for k in FILE_KINDS {
                        ui.selectable_value(&mut c.value, k.to_string(), k);
                    }
                });
        }
        _ => {
            field(
                ui,
                &mut c.value,
                value_hint(&c.kind, &c.operator),
                f32::INFINITY,
            );
        }
    }
}

fn action_param_ui(ui: &mut egui::Ui, a: &mut Action, p: Param, i: usize, custom_tags: &[String]) {
    match p {
        Param::Destination => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Destination").size(10.5).color(TEXT_FAINT));
                let mut v = a.params.get("destination").cloned().unwrap_or_default();
                let before = v.clone();
                field(ui, &mut v, "~/Archive/{year}", 180.0);
                if v != before {
                    a.params.insert("destination".into(), v);
                }
                if ui.small_button("Choose\u{2026}").clicked() {
                    if let Some(picked) = pick_folder_dialog() {
                        a.params.insert("destination".into(), picked);
                    }
                }
            });
            ui.label(
                RichText::new("Tokens: {year} {month} {day} (today) \u{00b7} {fyear} {fmonth} {fday} (file date)")
                    .size(9.5)
                    .color(TEXT_FAINT),
            );
        }
        Param::ArchiveName => edit_param(
            ui,
            a,
            "archive_name",
            "{name}-{timestamp}.zip",
            "Archive name",
            240.0,
        ),
        Param::RenamePattern => {
            edit_param(
                ui,
                a,
                "pattern",
                "{name}-{current_date}.{extension}",
                "Pattern",
                240.0,
            );
            ui.label(
                RichText::new(
                    "Tokens: {name} {extension} {current_date} {date_created} {date_modified} {size}",
                )
                .size(9.5)
                .color(TEXT_FAINT),
            );
            let mut clean = a
                .params
                .get("clean_file_name")
                .map(|x| x == "1")
                .unwrap_or(false);
            if ui
                .checkbox(&mut clean, RichText::new("also kebab-case it").size(10.5))
                .changed()
            {
                a.params.insert(
                    "clean_file_name".into(),
                    if clean { "1" } else { "0" }.into(),
                );
            }
        }
        Param::Tags => {
            edit_param(ui, a, "tags", "receipt, tax", "Tags", 220.0);
            if !custom_tags.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for t in custom_tags {
                        if ui
                            .add(
                                egui::Button::new(RichText::new(t).size(10.0).color(ACCENT_TEXT))
                                    .fill(BG_SUNKEN)
                                    .corner_radius(5.0),
                            )
                            .on_hover_text("Add this saved tag")
                            .clicked()
                        {
                            let cur = a.params.get("tags").cloned().unwrap_or_default();
                            let mut list: Vec<String> = cur
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            if !list.iter().any(|x| x == t) {
                                list.push(t.clone());
                            }
                            a.params.insert("tags".into(), list.join(", "));
                        }
                    }
                });
            }
        }
        Param::ColorLabel => {
            let cur = a.params.get("label").cloned().unwrap_or_default();
            let mut sel = if cur.is_empty() {
                "blue".to_string()
            } else {
                cur
            };
            egui::ComboBox::from_id_salt(("clabel", i))
                .selected_text(if sel == "clear" {
                    "Clear label".to_string()
                } else {
                    sel.clone()
                })
                .width(150.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut sel, "clear".into(), "Clear label");
                    for l in COLOR_LABELS {
                        ui.selectable_value(&mut sel, l.to_string(), l);
                    }
                });
            a.params.insert("label".into(), sel);
        }
        Param::Script => {
            let mut v = a.params.get("script").cloned().unwrap_or_default();
            let before = v.clone();
            egui::Frame::NONE
                .fill(BG_CARD_HI)
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut v)
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY)
                            .desired_rows(3)
                            .hint_text("echo \"$RIVERRUN_FILE\""),
                    );
                });
            if v != before {
                a.params.insert("script".into(), v);
            }
            ui.label(
                RichText::new(
                    "Runs once per matching file with RIVERRUN_FILE set. Skipped in Dry run, 60 s timeout, not undoable.",
                )
                .size(9.5)
                .color(TEXT_FAINT),
            );
        }
        Param::ShortcutName => {
            edit_param(ui, a, "shortcut_name", "Shortcut name", "Shortcut", 220.0)
        }
        Param::LibraryType => {
            let cur = a
                .params
                .get("library_type")
                .cloned()
                .unwrap_or_else(|| "music".into());
            let mut sel = cur;
            egui::ComboBox::from_id_salt(("lib", i))
                .selected_text(sel.clone())
                .width(120.0)
                .show_ui(ui, |ui| {
                    for l in ["photos", "music", "tv"] {
                        ui.selectable_value(&mut sel, l.to_string(), l);
                    }
                });
            a.params.insert("library_type".into(), sel);
        }
        Param::Playlist => {
            edit_param(
                ui,
                a,
                "target_playlist",
                "Playlist or album (optional)",
                "Target",
                220.0,
            );
            ui.label(
                RichText::new("Needs Automation permission (System Settings \u{2192} Privacy & Security).")
                    .size(9.5)
                    .color(TEXT_FAINT),
            );
        }
        Param::ApplicationPath => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Application").size(10.5).color(TEXT_FAINT));
                let mut v = a
                    .params
                    .get("application_path")
                    .cloned()
                    .unwrap_or_default();
                let before = v.clone();
                field(ui, &mut v, "/Applications/App.app", 180.0);
                if v != before {
                    a.params.insert("application_path".into(), v);
                }
                if ui.small_button("Choose\u{2026}").clicked() {
                    if let Some(picked) = pick_file_dialog() {
                        a.params.insert("application_path".into(), picked);
                    }
                }
            });
        }
        Param::PassFile => {
            let mut v = a.params.get("pass_file").map(|x| x == "1").unwrap_or(false);
            if ui
                .checkbox(&mut v, RichText::new("pass the file to it").size(10.5))
                .changed()
            {
                a.params
                    .insert("pass_file".into(), if v { "1" } else { "0" }.into());
            }
        }
        Param::Conflict => {
            let cur = a
                .params
                .get("conflict")
                .cloned()
                .unwrap_or_else(|| "rename".into());
            let mut sel = cur;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("If a file already exists")
                        .size(10.5)
                        .color(TEXT_FAINT),
                );
                egui::ComboBox::from_id_salt(("conf", i))
                    .selected_text(conflict_label(&sel))
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut sel, "rename".into(), "Rename to avoid it");
                        ui.selectable_value(&mut sel, "skip".into(), "Skip the file");
                        ui.selectable_value(&mut sel, "replace".into(), "Replace existing");
                    });
            });
            a.params.insert("conflict".into(), sel);
        }
        Param::DeleteSource => {
            let mut v = a
                .params
                .get("delete_source")
                .map(|x| x == "1")
                .unwrap_or(false);
            if ui
                .checkbox(
                    &mut v,
                    RichText::new("delete the source after zipping (permanent)").size(10.5),
                )
                .changed()
            {
                a.params.insert(
                    "delete_source".into(),
                    if v { "1" } else { "0" }.into(),
                );
            }
        }
        Param::CleanFileName => {}
    }
}

fn edit_param(ui: &mut egui::Ui, a: &mut Action, key: &str, hint: &str, label: &str, width: f32) {
    let mut v = a.params.get(key).cloned().unwrap_or_default();
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(10.5).color(TEXT_FAINT));
        let before = v.clone();
        field(ui, &mut v, hint, width);
        if v != before {
            a.params.insert(key.into(), v);
        }
    });
}

fn default_params(kind: &str) -> std::collections::BTreeMap<String, String> {
    let mut m = std::collections::BTreeMap::new();
    match kind {
        "move_to_folder" | "copy_to_folder" => {
            m.insert("conflict".into(), "rename".into());
        }
        "import_to_library" => {
            // default library is music
            m.insert("library_type".into(), "music".into());
            m.insert("target_playlist".into(), String::new());
        }
        "set_color_label" => {
            m.insert("label".into(), "blue".into());
        }
        _ => {}
    }
    m
}

fn conflict_label(s: &str) -> &'static str {
    match s {
        "skip" => "Skip the file",
        "replace" => "Replace existing",
        _ => "Rename to avoid it",
    }
}

// ---------- layout bits ----------

fn setting_card(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    section_label(ui, title);
    ui.add_space(3.0);
    egui::Frame::NONE
        .fill(BG_CARD)
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    ui.add_space(8.0);
}

fn setting_row(ui: &mut egui::Ui, title: &str, subtitle: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(12.5).color(TEXT));
            ui.label(RichText::new(subtitle).size(10.0).color(TEXT_FAINT));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            add(ui);
        });
    });
    ui.add_space(3.0);
}

fn empty_state(ui: &mut egui::Ui, title: &str, body: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(70.0);
        ui.label(RichText::new(title).size(15.0).strong().color(TEXT));
        ui.add_space(4.0);
        ui.label(RichText::new(body).size(11.5).color(TEXT_FAINT));
    });
}

fn last_component(p: &str) -> String {
    let s = shellexpand(p);
    s.rsplit('/').find(|x| !x.is_empty()).unwrap_or(&s).to_string()
}

fn shorten_tail(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    format!(
        "\u{2026}{}",
        s.chars().skip(s.chars().count() - max).collect::<String>()
    )
}

fn shorten_middle(s: &str, max: usize) -> String {
    let n = s.chars().count();
    if n <= max {
        return s.to_string();
    }
    let keep = (max / 2).saturating_sub(1);
    let head: String = s.chars().take(keep).collect();
    let tail: String = s.chars().skip(n - keep).collect();
    format!("{}\u{2026}{}", head, tail)
}

fn human_time(epoch: u64) -> String {
    let ts = engine::format_ts(epoch as i64); // yyyy-MM-dd_HH-mm-ss
    let mut parts = ts.split('_');
    let date = parts.next().unwrap_or("");
    let time = parts.next().unwrap_or("");
    let hm: Vec<&str> = time.split('-').take(2).collect();
    format!("{} {}", date, hm.join(":"))
}

// ---------- native pickers (AppleScript: no extra crates) ----------

fn osascript(script: &str) -> Option<String> {
    let out = std::process::Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn pick_folder_dialog() -> Option<String> {
    let p = osascript("POSIX path of (choose folder with prompt \"Watch this folder\")")?;
    Some(p.trim_end_matches('/').to_string())
}

fn pick_file_dialog() -> Option<String> {
    osascript("POSIX path of (choose file with prompt \"Choose an application\")")
}

fn prompt_text(prompt: &str, existing: &[String]) -> Option<String> {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        "text returned of (display dialog \"{}\" default answer \"\" buttons {{\"Cancel\", \"Add\"}} default button \"Add\")",
        esc(prompt)
    );
    let v = osascript(&script)?.trim().to_string();
    if v.is_empty() || existing.iter().any(|e| e.eq_ignore_ascii_case(&v)) {
        None
    } else {
        Some(v)
    }
}

// ---------- toasts ----------

impl App {
    fn toasts_ui(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts
            .retain(|t| now.duration_since(t.at) < Duration::from_secs(4));
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(120));
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-20.0, -18.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                for t in &self.toasts {
                    egui::Frame::NONE
                        .fill(Color32::from_rgb(38, 40, 48))
                        .stroke(Stroke::new(
                            1.0,
                            if t.bad {
                                Color32::from_rgb(110, 60, 60)
                            } else {
                                BORDER
                            },
                        ))
                        .corner_radius(9.0)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width(340.0);
                            ui.label(
                                RichText::new(&t.text)
                                    .size(11.5)
                                    .color(if t.bad { BAD } else { TEXT }),
                            );
                        });
                    ui.add_space(5.0);
                }
            });
    }
}

// ---------- screenshot capture ----------
// Uses egui's built-in request_screenshot (the renderer reads back the frame itself).

impl App {
    fn capture_frame(&mut self, ctx: &egui::Context) {
        if let Some(cap) = &mut self.capture {
            if cap.done || cap.requested {
                return;
            }
            if self.frame_no < 30 && cap.started.elapsed() < Duration::from_secs(2) {
                return;
            }
            cap.requested = true;
            let path = cap.path.clone();
            ctx.request_screenshot(move |img| {
                let w = img.width();
                let h = img.height();
                let lw = 960usize;
                let lh = 620usize;
                let (w, h, rgba) = if w >= lw * 2 && h >= lh * 2 {
                    let sx = w / lw;
                    let sy = h / lh;
                    let mut out = vec![0u8; lw * lh * 4];
                    for y in 0..lh {
                        for x in 0..lw {
                            let mut acc = [0u32; 4];
                            for dy in 0..sy {
                                for dx in 0..sx {
                                    let p = img.pixels[(y * sy + dy) * w + x * sx + dx];
                                    acc[0] += p.r() as u32;
                                    acc[1] += p.g() as u32;
                                    acc[2] += p.b() as u32;
                                    acc[3] += p.a() as u32;
                                }
                            }
                            let nn = (sy * sx) as u32;
                            let o = (y * lw + x) * 4;
                            out[o] = (acc[0] / nn) as u8;
                            out[o + 1] = (acc[1] / nn) as u8;
                            out[o + 2] = (acc[2] / nn) as u8;
                            out[o + 3] = (acc[3] / nn) as u8;
                        }
                    }
                    (lw as u32, lh as u32, out)
                } else {
                    let mut rgba = Vec::with_capacity(img.pixels.len() * 4);
                    for p in &img.pixels {
                        rgba.extend([p.r(), p.g(), p.b(), 255]);
                    }
                    (w as u32, h as u32, rgba)
                };
                if let Some(png) = encode_png(&rgba, w, h) {
                    let _ = std::fs::write(&path, png);
                }
                std::process::exit(0);
            });
        }
    }
}

// Minimal PNG encoder using stored (uncompressed) deflate blocks — no image crates.
pub fn encode_png(rgba: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    fn crc32(data: &[u8]) -> u32 {
        let mut table = [0u32; 256];
        for (n, t) in table.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *t = c;
        }
        let mut c = 0xFFFF_FFFFu32;
        for b in data {
            c = table[((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8);
        }
        c ^ 0xFFFF_FFFF
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc_input = kind.to_vec();
        crc_input.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }
    let stride = (w as usize) * 4;
    let mut raw = Vec::with_capacity((stride + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0);
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }
    let mut z = vec![0x78, 0x01];
    let mut pos = 0;
    while pos < raw.len() {
        let take = (raw.len() - pos).min(65535);
        let last = pos + take >= raw.len();
        z.push(if last { 1 } else { 0 });
        z.extend_from_slice(&(take as u16).to_le_bytes());
        z.extend_from_slice(&(!(take as u16)).to_le_bytes());
        z.extend_from_slice(&raw[pos..pos + take]);
        pos += take;
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    Some(out)
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for byte in data {
        a = (a + *byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}
