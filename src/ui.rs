// The window: folders on the left; rules, dry runs and history of one folder on the right.
// The rule editor and the settings take over the right side.

use crate::engine;
use crate::engine::{file_name, friendly_time, shellexpand};
use crate::model::*;
use crate::watcher::{Core, LockExt, UiMsg};
use crate::widgets::*;
use eframe::egui;
use egui::text::LayoutJob;
use egui::{Align, Align2, Color32, FontId, Layout, Rect, Sense, Stroke};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Space the real title bar floats over.
const TITLE_BAR: f32 = 28.0;
/// Left part of a rule: drag handle and the stream.
const GUTTER: f32 = 50.0;
const STREAM_X: f32 = 32.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Rules,
    Preview,
    History,
}

struct Toast {
    text: String,
    until: Instant,
    bad: bool,
    /// what "Undo" puts back
    removed: Option<(Option<Folder>, Vec<Rule>)>,
}

pub struct CaptureState {
    pub path: String,
    pub done: bool,
    pub requested: bool,
    pub started: Instant,
}

enum Intent {
    Edit(String),
    Duplicate(String),
    Delete(String),
    Toggle(String, bool),
    /// rule, and the gap it goes into: 0 = above the first one
    Move(String, usize),
}

pub struct App {
    core: Arc<Core>,
    selected_folder: Option<String>,
    tab: Tab,
    editing: Option<Rule>,
    /// the rule as it was when the editor opened
    unedited: String,
    editing_is_new: bool,
    focus_name: bool,
    validation: Vec<String>,
    settings_open: bool,
    new_tag: String,
    preview: Vec<engine::RunResult>,
    preview_scanned: usize,
    preview_truncated: bool,
    toasts: Vec<Toast>,
    capture: Option<CaptureState>,
    frame_no: u32,
    /// frames left to keep the window hidden (eframe shows it after the first paint)
    hide_frames: u8,
    dock_applied: bool,
    menu_events: Arc<Mutex<Vec<tray_icon::menu::MenuEvent>>>,
    icon: Option<egui::TextureHandle>,
    last_save_check: Instant,
}

impl App {
    pub fn with_core_and_capture(core: Arc<Core>, capture: Option<CaptureState>, start_hidden: bool) -> Self {
        let selected = core.store.lk().folders_sorted().first().map(|f| f.id.clone());
        // macOS pushes menu clicks to us, so nothing has to poll for them
        let menu_events: Arc<Mutex<Vec<_>>> = Default::default();
        {
            let (queue, core) = (menu_events.clone(), core.clone());
            tray_icon::menu::MenuEvent::set_event_handler(Some(move |ev| {
                queue.lk().push(ev);
                core.repaint();
            }));
        }
        let mut app = App {
            core,
            selected_folder: selected,
            tab: Tab::Rules,
            editing: None,
            unedited: String::new(),
            editing_is_new: false,
            focus_name: false,
            validation: vec![],
            settings_open: false,
            new_tag: String::new(),
            preview: vec![],
            preview_scanned: 0,
            preview_truncated: false,
            toasts: vec![],
            capture,
            frame_no: 0,
            hide_frames: if start_hidden { 2 } else { 0 },
            dock_applied: false,
            menu_events,
            icon: None,
            last_save_check: Instant::now(),
        };
        if app.capture.is_some() {
            app.stage_screenshot();
        }
        app
    }

    /// RIVERRUN_SHOT_VIEW=editor|settings|preview|history|empty picks what --screenshot shows.
    fn stage_screenshot(&mut self) {
        let Some(folder) = self.selected_folder.clone() else { return };
        match std::env::var("RIVERRUN_SHOT_VIEW").unwrap_or_default().as_str() {
            "editor" => {
                self.start_new_rule(&folder);
                let Some(rule) = self.editing.as_mut() else { return };
                let cond = |kind: &str, operator: &str, value: &str| Condition {
                    id: new_id(),
                    kind: kind.into(),
                    operator: operator.into(),
                    value: value.into(),
                };
                rule.name = "Sort invoices".into();
                rule.mandatory = vec![cond("extension", "is", "pdf")];
                rule.optional = vec![cond("contents", "contains", "invoice"), cond("name", "contains", "receipt")];
                rule.actions = vec![
                    Action {
                        id: new_id(),
                        kind: "move_to_folder".into(),
                        params: [
                            ("destination".into(), "~/Documents/Invoices/{year}".into()),
                            ("conflict".into(), "rename".into()),
                        ]
                        .into_iter()
                        .collect(),
                        position: 0,
                    },
                    Action {
                        id: new_id(),
                        kind: "add_tag".into(),
                        params: [("tags".into(), "receipt".into())].into_iter().collect(),
                        position: 1,
                    },
                ];
            }
            "settings" => self.settings_open = true,
            "preview" => {
                self.tab = Tab::Preview;
                self.preview_scanned = 812;
                let mk = |path: &str, out: engine::Outcome, act: &str| engine::RunResult {
                    path: path.into(),
                    rule_id: "r".into(),
                    rule_name: "Sort invoices".into(),
                    condition_preview: vec![
                        (r#"MUST Extension is "pdf""#.to_string(), true),
                        (r#"ANY Contents contains "invoice""#.to_string(), true),
                    ],
                    action_summary: vec![act.into()],
                    outcome: out,
                    undo: None,
                    final_path: None,
                    copies: vec![],
                    retry: false,
                    done: vec![],
                };
                self.preview = vec![
                    mk(
                        "/Users/me/Downloads/ACME invoice 2041.pdf",
                        engine::Outcome::WouldRun,
                        "Move to /Users/me/Documents/Invoices/2026",
                    ),
                    mk(
                        "/Users/me/Downloads/scan_0007.pdf",
                        engine::Outcome::WouldSkip,
                        "Skip: a file already exists there",
                    ),
                ];
            }
            "history" => {
                self.tab = Tab::History;
                let why = "Drive \u{201c}Media\u{201d} isn't connected";
                self.core.problems.lk().insert(folder.clone(), why.into());
                let mut store = self.core.store.lk();
                let rule = store.rules_for(&folder).first().map(|r| (r.id.clone(), r.name.clone()));
                let Some((rule_id, rule_name)) = rule else { return };
                let rows = [
                    ("IMG_4081.jpg", "applied", "Moved to /Volumes/Media/photos", 0),
                    ("bracket-v4.step", "applied", "Moved to /Volumes/Archive/3D prints", 1),
                    ("Screenshot 12.png", "failed", "Drive \u{201c}Media\u{201d} isn't connected", 5),
                    ("old-backup.zip", "undone", "Moved to Trash", 30),
                ];
                for (file, status, message, hours) in rows.into_iter().rev() {
                    store.history.push(HistoryEntry {
                        id: new_id(),
                        rule_id: Some(rule_id.clone()),
                        rule_name: rule_name.clone(),
                        original_path: format!("/Users/me/Downloads/{file}"),
                        status: status.into(),
                        message: Some(message.into()),
                        reversible: status == "applied",
                        created_at: now_secs() - hours * 3600,
                        ..Default::default()
                    });
                }
            }
            "empty" => {
                self.core.store.lk().folders.clear();
                self.selected_folder = None;
            }
            _ => {}
        }
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.push_toast(msg.into(), false, None);
    }

    fn toast_err(&mut self, msg: impl Into<String>) {
        self.push_toast(msg.into(), true, None);
    }

    fn push_toast(&mut self, text: String, bad: bool, removed: Option<(Option<Folder>, Vec<Rule>)>) {
        let secs = if bad || removed.is_some() { 8 } else { 4 };
        self.toasts.push(Toast { text, until: Instant::now() + Duration::from_secs(secs), bad, removed });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    /// Save when the store changed (throttled), and tell the watcher about it.
    fn autosave(&mut self, force: bool) {
        // screenshot runs use a throw-away demo store: never write it to disk
        if self.capture.is_some() {
            return;
        }
        const EVERY: Duration = Duration::from_millis(500);
        let since = self.last_save_check.elapsed();
        if !force && since < EVERY {
            // come back once, or the last change before the app goes idle is never saved
            self.core.ctx.get().inspect(|c| c.request_repaint_after(EVERY - since));
            return;
        }
        self.last_save_check = Instant::now();
        match self.core.save() {
            Ok(true) => {
                self.core.send(crate::watcher::Msg::Reconcile);
                crate::tray::refresh(&self.core);
            }
            Ok(false) => {}
            Err(e) => self.toast_err(format!("Could not save: {}", e)),
        }
    }

    /// Runs on every wake-up, window or not.
    fn poll_background(&mut self, ctx: &egui::Context) {
        use egui::ViewportCommand;
        let mut show = self.core.show_window.swap(false, Ordering::SeqCst);
        // taken out first: a guard in the loop header would stay locked for the whole loop
        let inbox = std::mem::take(&mut *self.core.inbox.lk());
        for msg in inbox {
            match msg {
                UiMsg::Toast { text, bad } => self.push_toast(text, bad, None),
                UiMsg::Preview { mut results, scanned } => {
                    let limit = self.core.store.lk().settings.preview_limit.max(1);
                    self.preview_truncated = results.len() > limit;
                    results.truncate(limit);
                    self.preview = results;
                    self.preview_scanned = scanned;
                }
            }
        }
        let clicks = std::mem::take(&mut *self.menu_events.lk());
        for ev in clicks {
            show |= self.menu_click(ctx, ev.id.as_ref());
        }
        crate::tray::refresh(&self.core);
        if show {
            self.hide_frames = 0;
            self.show_window(ctx, true);
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    /// The Dock icon goes away with the window. A Dock app without windows looks finished:
    /// tools that quit such apps would stop the watching with it.
    fn show_window(&self, ctx: &egui::Context, on: bool) {
        crate::set_dock_icon_visible(on && self.core.store.lk().settings.show_dock_icon);
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(on));
    }

    /// Ids are made in tray.rs: a verb, then what it applies to. True = bring up the window.
    fn menu_click(&mut self, ctx: &egui::Context, id: &str) -> bool {
        let (verb, arg) = id.split_once(':').unwrap_or((id, ""));
        match verb {
            "show" => return true,
            "settings" => {
                self.settings_open = true;
                return true;
            }
            "folder" => {
                self.go_to_folder(arg);
                return true;
            }
            "failed" => {
                // the folder of the latest failure
                let folder = {
                    let store = self.core.store.lk();
                    let last = store.history.iter().rev().find(|h| h.status == "failed");
                    last.and_then(|h| store.rules.iter().find(|r| Some(&r.id) == h.rule_id.as_ref()))
                        .map(|r| r.folder_id.clone())
                };
                if self.go_to_folder(&folder.or(self.selected_folder.clone()).unwrap_or_default()) {
                    self.tab = Tab::History;
                }
                return true;
            }
            "pause" => {
                let until = match arg {
                    "hour" => now_secs() + 3600,
                    "day" => engine::tomorrow(now_secs()),
                    _ => 0,
                };
                self.core.store.lk().settings.pause(until);
                self.autosave(true);
            }
            "resume" => {
                self.core.store.lk().settings.resume();
                self.autosave(true);
            }
            "run" => crate::watcher::run_now(&self.core, Some(arg.to_string()).filter(|a| !a.is_empty()), false),
            "undo" => crate::watcher::undo(&self.core, arg.to_string()),
            "reveal" => return !self.reveal_entry(arg),
            "open" => {
                let path = self.core.store.lk().folders.iter().find(|f| f.id == arg).map(|f| shellexpand(&f.path));
                path.inspect(|p| open(&[p]));
            }
            "quit" => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                self.core.shutdown();
                std::process::exit(0);
            }
            _ => {}
        }
        false
    }

    /// Show the file of a history entry where it is now.
    fn reveal_entry(&mut self, id: &str) -> bool {
        let paths = {
            let store = self.core.store.lk();
            let entry = store.history.iter().find(|h| h.id == id);
            entry.map(|h| [h.result_path.clone(), h.original_path.clone()]).unwrap_or_default()
        };
        let here = paths.iter().find(|p| !p.is_empty() && std::path::Path::new(p).exists());
        match here {
            Some(p) => open(&["-R", p]),
            None => self.toast_err("That file isn't there any more"),
        }
        here.is_some()
    }

    fn is_edited(&self) -> bool {
        self.editing.as_ref().is_some_and(|r| serde_json::to_string(r).unwrap_or_default() != self.unedited)
    }

    /// Close the editor unless that would lose something.
    fn leave_editor(&mut self) -> bool {
        if self.is_edited() {
            self.settings_open = false;
            self.toast("Save the rule or press Cancel first");
            return false;
        }
        self.close_editor();
        true
    }

    fn close_editor(&mut self) {
        self.editing = None;
        self.validation.clear();
    }

    fn go_to_folder(&mut self, id: &str) -> bool {
        if !self.leave_editor() {
            return false;
        }
        self.settings_open = false;
        if self.selected_folder.as_deref() != Some(id) {
            self.selected_folder = Some(id.to_string());
            self.preview.clear();
        }
        true
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        // Closing only puts the window away; watching goes on in the menu bar.
        // The event has to go before egui sees it: while the window is hidden eframe keeps
        // unused input for later, and a kept close would quit the app at the next wake-up.
        let Some(viewport) = input.viewports.get_mut(&input.viewport_id) else { return };
        let before = viewport.events.len();
        viewport.events.retain(|e| *e != egui::ViewportEvent::Close);
        if viewport.events.len() < before {
            self.show_window(ctx, false);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // runs even when the window is hidden, but only when something asks for it:
        // a menu click, a finished run, a second launch
        if !self.dock_applied && self.capture.is_none() {
            self.dock_applied = true;
            crate::set_dock_icon_visible(self.hide_frames == 0 && self.core.store.lk().settings.show_dock_icon);
            // after launch, when AppKit has put its own handler in place
            crate::on_reopen(self.core.clone());
        }
        self.poll_background(ctx);
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::W)) {
            self.show_window(ctx, false);
        }
        if self.hide_frames > 0 {
            self.hide_frames -= 1;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            ctx.request_repaint();
        }
    }

    fn on_exit(&mut self, _gl: Option<&glow::Context>) {
        if self.capture.is_none() {
            self.core.shutdown();
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        c().bg.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frame_no += 1;
        if self.frame_no == 1 {
            let image = egui::ColorImage::from_rgba_unmultiplied([256, 256], ICON_RGBA);
            self.icon = Some(ctx.load_texture("icon", image, egui::TextureOptions::LINEAR));
            match std::env::var("RIVERRUN_SHOT_THEME").as_deref() {
                Ok("light") if self.capture.is_some() => ctx.set_theme(egui::Theme::Light),
                Ok("dark") if self.capture.is_some() => ctx.set_theme(egui::Theme::Dark),
                _ => {}
            }
        }
        follow_theme(&ctx);
        let popup = ctx.any_popup_open();
        let (esc, comma) = ctx.input_mut(|i| {
            let esc = !popup && i.key_pressed(egui::Key::Escape);
            (esc, i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma))
        });
        if comma {
            self.settings_open = true;
        } else if esc && self.settings_open {
            self.settings_open = false;
        } else if esc && self.editing.is_some() {
            self.leave_editor();
        }
        // keep frames advancing while a screenshot is pending (egui idles without events)
        if matches!(&self.capture, Some(c) if !c.done) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        self.title_bar(ui);
        self.sidebar(ui);
        self.main_panel(ui);
        self.toasts_ui(&ctx);
        self.capture_frame(&ctx);
        self.autosave(false);
    }
}

/// 256x256 RGBA made by tools/make_icon.py; saves an image decoder.
const ICON_RGBA: &[u8] = include_bytes!("../assets/icon-tight.rgba");

impl App {
    /// macOS draws the buttons; we only make the strip behind them behave like a title bar.
    fn title_bar(&mut self, ui: &mut egui::Ui) {
        let strip = Rect::from_min_size(ui.max_rect().min, egui::vec2(ui.max_rect().width(), TITLE_BAR));
        let resp = ui.interact(strip, ui.scope_id().with("title bar"), Sense::click_and_drag());
        if resp.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if resp.double_clicked() {
            let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
        }
    }

    fn mark(&self, ui: &mut egui::Ui, side: f32) {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(side), Sense::hover());
        if let Some(t) = &self.icon {
            let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter().image(t.id(), rect, uv, Color32::WHITE);
        }
    }

    // ---------- sidebar ----------

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::NONE.fill(c().side).inner_margin(egui::Margin {
            left: 10,
            right: 10,
            top: TITLE_BAR as i8 + 8,
            bottom: 10,
        });
        let panel = egui::Panel::left("folders").resizable(false).exact_size(236.0);
        panel.show_separator_line(false).frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.label(bold("Folders", 12.0, c().dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Icon::Plus, "Watch another folder").clicked() {
                        self.pick_folder();
                    }
                });
            });
            ui.add_space(2.0);

            let folders: Vec<(Folder, usize)> = {
                let store = self.core.store.lk();
                let rules = |f: &Folder| store.rules.iter().filter(|r| r.folder_id == f.id).count();
                store.folders_sorted().into_iter().map(|f| (f.clone(), rules(f))).collect()
            };
            let problems = self.core.problems.lk().clone();
            let list_h = (ui.available_height() - 82.0).max(80.0);
            egui::ScrollArea::vertical().id_salt("folders").auto_shrink([false, false]).max_height(list_h).show(
                ui,
                |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (f, rules) in &folders {
                        let selected = !self.settings_open && self.selected_folder.as_deref() == Some(f.id.as_str());
                        let resp = folder_row(ui, f, *rules, selected, problems.get(&f.id));
                        if resp.clicked() {
                            self.go_to_folder(&f.id);
                        }
                        resp.context_menu(|ui| menu_rows(ui, |ui| self.folder_menu(ui, f)));
                    }
                },
            );

            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    if button(ui, Kind::Quiet, Some(Icon::Sliders), "Settings").clicked() {
                        self.settings_open = !self.settings_open;
                    }
                });
                let paused = self.core.store.lk().settings.watching_paused;
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        let mut on = !paused;
                        if switch(ui, &mut on, "Watch folders automatically") {
                            self.set_watching(on);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let ink = if paused { c().warn } else { c().text };
                            let status = crate::tray::status_line(&self.core);
                            ui.add(egui::Label::new(text(status, 13.0, ink)).truncate());
                        });
                    });
                });
                ui.add_space(4.0);
                hairline(ui);
            });
        });
    }

    fn set_watching(&mut self, on: bool) {
        let s = &mut self.core.store.lk().settings;
        if on {
            s.resume();
        } else {
            s.pause(0);
        }
    }

    fn folder_menu(&mut self, ui: &mut egui::Ui, f: &Folder) {
        if menu_item(ui, Icon::Reveal, "Show in Finder", false) {
            open(&[&shellexpand(&f.path)]);
        }
        if menu_item(ui, Icon::Trash, "Stop watching and remove", true) {
            self.remove_folder(&f.id);
        }
    }

    fn remove_folder(&mut self, id: &str) {
        if self.selected_folder.as_deref() == Some(id) && !self.leave_editor() {
            return;
        }
        let (folder, rules, next) = {
            let mut store = self.core.store.lk();
            let Some(at) = store.folders.iter().position(|f| f.id == id) else { return };
            let folder = store.folders.remove(at);
            let (gone, kept) = std::mem::take(&mut store.rules).into_iter().partition(|r| r.folder_id == id);
            store.rules = kept;
            let next = store.folders_sorted().first().map(|f| f.id.clone());
            let gone: Vec<Rule> = gone;
            (folder, gone, next)
        };
        if self.selected_folder.as_deref() == Some(id) {
            self.selected_folder = next;
            self.preview.clear();
        }
        self.autosave(true);
        let n = rules.len();
        let text = format!("Removed {} and its {} rule{}", folder.name(), n, if n == 1 { "" } else { "s" });
        self.push_toast(text, false, Some((Some(folder), rules)));
    }

    fn pick_folder(&mut self) {
        if let Some(path) = pick("folder", "Choose a folder to watch") {
            self.watch_folder(path);
        }
    }

    fn watch_folder(&mut self, path: String) {
        if !self.leave_editor() {
            return;
        }
        let known = {
            let store = self.core.store.lk();
            let norm = path.trim_end_matches('/');
            let known = store.folders.iter().find(|f| shellexpand(&f.path).trim_end_matches('/') == norm);
            known.map(|f| f.id.clone())
        };
        if let Some(id) = known {
            self.go_to_folder(&id);
            self.toast("That folder is already watched");
            return;
        }
        let folder = {
            let mut store = self.core.store.lk();
            let priority = store.folders.iter().map(|f| f.priority + 1).max().unwrap_or(0);
            let folder = Folder { id: new_id(), path, enabled: true, priority, created_at: now_secs() };
            store.folders.push(folder.clone());
            folder
        };
        // the watcher treats everything already in a new folder as known, so adding one
        // never re-processes the files that were already there
        self.go_to_folder(&folder.id);
        self.autosave(true);
    }

    // ---------- main area ----------

    fn main_panel(&mut self, ui: &mut egui::Ui) {
        let margin = egui::Margin { left: 28, right: 24, top: TITLE_BAR as i8, bottom: 0 };
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(c().bg).inner_margin(margin)).show(ui, |ui| {
            if self.settings_open {
                return self.show_settings(ui);
            }
            if self.editing.is_some() {
                return self.show_editor(ui);
            }
            let folder = {
                let store = self.core.store.lk();
                store.folders.iter().find(|f| Some(&f.id) == self.selected_folder.as_ref()).cloned()
            };
            let Some(folder) = folder else { return self.show_welcome(ui) };
            self.header(ui, &folder);
            match self.tab {
                Tab::Rules => self.show_rules(ui, &folder),
                Tab::Preview => self.show_preview(ui, &folder),
                Tab::History => self.show_history(ui, &folder),
            }
        });
    }

    fn show_welcome(&mut self, ui: &mut egui::Ui) {
        // a store that couldn't be read is explained here
        let status = self.core.status.lk().clone();
        if !status.is_empty() {
            ui.add_space(8.0);
            banner(ui, &[status], false);
        }
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.2);
            self.mark(ui, 76.0);
            ui.add_space(14.0);
            ui.label(title("Choose a folder to watch"));
            ui.add_space(2.0);
            ui.scope(|ui| {
                ui.set_max_width(400.0);
                ui.label(text(
                    "Your rules then move, rename, tag or zip whatever lands in it. \
                     Files that are already there are left alone.",
                    13.0,
                    c().dim,
                ));
            });
            ui.add_space(14.0);
            if button(ui, Kind::Primary, None, "Choose a folder\u{2026}").clicked() {
                self.pick_folder();
            }
            if button(ui, Kind::Quiet, None, "Watch Downloads").clicked() {
                self.watch_folder(shellexpand("~/Downloads"));
            }
        });
    }

    fn header(&mut self, ui: &mut egui::Ui, folder: &Folder) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let more = icon_button(ui, Icon::More, "More for this folder");
                menu(&more, |ui| self.folder_menu(ui, folder));
                let mut on = folder.enabled;
                if switch(ui, &mut on, "Watch this folder") {
                    let mut store = self.core.store.lk();
                    if let Some(f) = store.folders.iter_mut().find(|f| f.id == folder.id) {
                        f.enabled = on;
                    }
                }
                ui.label(text(if on { "On" } else { "Off" }, 13.0, c().dim));
                ui.add_space(8.0);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(title(folder.name())).truncate());
                });
            });
        });
        let status = self.core.status.lk().clone();
        ui.add_space(-6.0);
        ui.horizontal(|ui| {
            let w = ui.available_width();
            ui.add(egui::Label::new(text(tilde(&folder.path), 12.0, c().faint)).truncate());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if w > 300.0 {
                    ui.add(egui::Label::new(text(status, 12.0, c().faint)).truncate());
                }
            });
        });
        if let Some(why) = self.core.problems.lk().get(&folder.id).cloned() {
            ui.add_space(6.0);
            banner(ui, &[why], true);
        }
        ui.add_space(8.0);

        let count = self.core.store.lk().rules_for(&folder.id).len();
        // first, so the mark under the open tab covers it
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top() + 33.0, Stroke::new(1.0, c().line));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            let failures = self.core.failures.load(Ordering::SeqCst);
            for (tab, label, n, bad) in [
                (Tab::Rules, "Rules", count, false),
                (Tab::Preview, "Dry run", self.preview.len(), false),
                (Tab::History, "History", failures, true),
            ] {
                if tab_button(ui, label, n, bad, self.tab == tab).clicked() {
                    self.tab = tab;
                }
            }
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, Kind::Primary, Some(Icon::Plus), "New rule").clicked() {
                    self.start_new_rule(&folder.id);
                }
                ui.add_enabled_ui(!self.core.busy.load(Ordering::SeqCst), |ui| {
                    let tip = "Apply the rules to everything that is in the folder now";
                    if button(ui, Kind::Plain, Some(Icon::Play), "Run now").on_hover_text(tip).clicked() {
                        crate::watcher::run_now(&self.core, Some(folder.id.clone()), false);
                    }
                });
            });
        });
        ui.add_space(12.0);
    }

    // ---------- rules ----------

    fn start_new_rule(&mut self, folder_id: &str) {
        let mut rule = Rule::new(folder_id, 0);
        rule.name = String::new();
        rule.recursion_depth = u32::MAX;
        self.open_editor(rule, true);
    }

    fn open_editor(&mut self, rule: Rule, new: bool) {
        self.unedited = serde_json::to_string(&rule).unwrap_or_default();
        self.editing = Some(rule);
        self.editing_is_new = new;
        self.focus_name = new;
        self.validation.clear();
        self.tab = Tab::Rules;
    }

    fn show_rules(&mut self, ui: &mut egui::Ui, folder: &Folder) {
        let (rules, runs) = {
            let store = self.core.store.lk();
            let rules: Vec<Rule> = store.rules_for(&folder.id).into_iter().cloned().collect();
            let cutoff = now_secs().saturating_sub(30 * 86_400);
            let recent = |r: &Rule| {
                let hits = store.history.iter().filter(|h| h.rule_id.as_ref() == Some(&r.id) && h.created_at >= cutoff);
                hits.count()
            };
            let runs: Vec<usize> = rules.iter().map(recent).collect();
            (rules, runs)
        };
        if rules.is_empty() {
            let body = "A rule says which files it wants and what happens to them, \
                        like \u{201c}every PDF from my bank goes to Statements\u{201d}.";
            empty_state(ui, "No rules for this folder yet", body, |ui| {
                if button(ui, Kind::Primary, Some(Icon::Plus), "New rule").clicked() {
                    self.start_new_rule(&folder.id);
                }
            });
            return;
        }
        let mut intent = None;
        egui::ScrollArea::vertical().id_salt("rules").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            stream_end(ui, "New files come in here and meet the rules from top to bottom", true);
            for (i, rule) in rules.iter().enumerate() {
                rule_row(ui, rule, runs[i], i, rules.len(), &mut intent);
            }
            stream_end(ui, "Whatever is left stays where it is", false);
            ui.add_space(20.0);
        });
        if let Some(intent) = intent {
            self.apply_intent(intent, &folder.id);
        }
    }

    fn apply_intent(&mut self, intent: Intent, folder_id: &str) {
        let mut store = self.core.store.lk();
        match intent {
            Intent::Toggle(id, on) => {
                store.rules.iter_mut().filter(|r| r.id == id).for_each(|r| r.enabled = on);
            }
            Intent::Edit(id) => {
                let rule = store.rules.iter().find(|r| r.id == id).cloned();
                drop(store);
                if let Some(rule) = rule {
                    self.open_editor(rule, false);
                }
            }
            Intent::Duplicate(id) => {
                let Some(mut copy) = store.rules.iter().find(|r| r.id == id).cloned() else { return };
                copy.id = new_id();
                copy.name = format!("{} copy", copy.name);
                copy.priority = store.next_rule_priority(folder_id);
                copy.created_at = now_secs();
                copy.mandatory.iter_mut().chain(copy.optional.iter_mut()).for_each(|c| c.id = new_id());
                copy.actions.iter_mut().for_each(|a| a.id = new_id());
                store.rules.push(copy);
            }
            Intent::Delete(id) => {
                let Some(at) = store.rules.iter().position(|r| r.id == id) else { return };
                let rule = store.rules.remove(at);
                drop(store);
                self.push_toast(format!("Deleted \u{201c}{}\u{201d}", rule.name), false, Some((None, vec![rule])));
            }
            Intent::Move(id, gap) => {
                let mut order: Vec<String> = store.rules_for(folder_id).iter().map(|r| r.id.clone()).collect();
                let Some(from) = order.iter().position(|x| *x == id) else { return };
                order.remove(from);
                order.insert(if from < gap { gap - 1 } else { gap }.min(order.len()), id);
                for r in &mut store.rules {
                    if let Some(i) = order.iter().position(|x| *x == r.id) {
                        r.priority = i as u64;
                    }
                }
            }
        }
    }

    // ---------- dry run ----------

    fn show_preview(&mut self, ui: &mut egui::Ui, folder: &Folder) {
        if self.preview.is_empty() {
            let body = "It lists every file your rules would act on and what would happen to it. Nothing is touched.";
            empty_state(ui, "See what would happen first", body, |ui| {
                if button(ui, Kind::Plain, Some(Icon::Search), "Start a dry run").clicked() {
                    crate::watcher::run_now(&self.core, Some(folder.id.clone()), true);
                }
            });
            return;
        }
        let n = self.preview.len();
        let mut line = format!("{} of {} files would be touched. Nothing has changed yet.", n, self.preview_scanned);
        if self.preview_truncated {
            line = format!("Showing the first {} matches. You can raise that limit in Settings.", n);
        }
        ui.horizontal(|ui| {
            ui.label(text(line, 13.0, c().dim));
            ui.add_space(8.0);
            if button(ui, Kind::Quiet, Some(Icon::Search), "Run again").clicked() {
                crate::watcher::run_now(&self.core, Some(folder.id.clone()), true);
            }
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical().id_salt("preview").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 16.0;
            for r in &self.preview {
                let (label, glyph, ink) = match r.outcome.status() {
                    "would_run" => ("Would run", Icon::Check, c().accent_text),
                    "needs_confirmation" => ("Needs confirmation", Icon::Warn, c().warn),
                    "blocked_by_conflict" => ("Name already taken", Icon::Warn, c().bad),
                    "failed" => ("Would fail", Icon::Warn, c().bad),
                    _ => ("Would be skipped", Icon::Close, c().faint),
                };
                ui.add_space(4.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(2.0);
                    icon_ui(ui, glyph, 15.0, ink);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(text(label, 12.0, ink));
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    let name = bold(file_name(&r.path), 13.0, c().text);
                                    ui.add(egui::Label::new(name).truncate()).on_hover_text(&r.path);
                                });
                            });
                        });
                        let what = r.action_summary.join(", then ");
                        ui.label(text(format!("{}: {}", r.rule_name, tilde_all(&what)), 13.0, c().dim));
                        for (cond, matched) in &r.condition_preview {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (g, ink) = if *matched { (Icon::Check, c().accent_text) } else { (Icon::Close, c().faint) };
                                icon_ui(ui, g, 10.0, ink);
                                let cond = cond.trim_start_matches("MUST ").trim_start_matches("ANY ");
                                ui.label(text(cond, 12.0, c().faint));
                            });
                        }
                    });
                });
                ui.add_space(4.0);
                hairline(ui);
            }
            ui.add_space(20.0);
        });
    }

    // ---------- history ----------

    fn show_history(&mut self, ui: &mut egui::Ui, folder: &Folder) {
        // the user is looking at them now
        if self.core.failures.swap(0, Ordering::SeqCst) > 0 {
            ui.ctx().request_repaint();
        }
        let mut undo = None;
        let mut reveal = None;
        let empty = {
            let store = self.core.store.lk();
            let root = format!("{}/", shellexpand(&folder.path).trim_end_matches('/'));
            let here = |h: &&HistoryEntry| match store.rules.iter().find(|r| Some(&r.id) == h.rule_id.as_ref()) {
                Some(rule) => rule.folder_id == folder.id,
                None => h.original_path.starts_with(&root), // its rule was deleted since
            };
            let rows: Vec<&HistoryEntry> = store.history.iter().rev().filter(here).collect();
            let list = egui::ScrollArea::vertical().id_salt("history").auto_shrink([false, false]);
            ui.spacing_mut().item_spacing.y = 0.0;
            if !rows.is_empty() {
                // only the rows in view are drawn, so thousands of entries cost nothing
                list.show_rows(ui, 46.0, rows.len(), |ui, range| {
                    for h in &rows[range] {
                        let (row, undone) = history_row(ui, h);
                        if undone {
                            undo = Some(h.id.clone());
                        } else if row.clicked() {
                            reveal = Some(h.id.clone());
                        }
                    }
                });
            }
            rows.is_empty()
        };
        if empty {
            let body = "Every file a rule touches is listed here, and most actions can be undone.";
            empty_state(ui, "Nothing has happened in this folder yet", body, |_| {});
        }
        undo.inspect(|id: &String| crate::watcher::undo(&self.core, id.clone()));
        if let Some(id) = reveal {
            self.reveal_entry(&id);
        }
    }

    // ---------- settings ----------

    fn show_settings(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(title("Settings"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, Kind::Plain, None, "Done").clicked() {
                    self.settings_open = false;
                }
            });
        });
        ui.add_space(4.0);
        let (mut watch, mut launch, mut dock) = (None, None, None);
        egui::ScrollArea::vertical().id_salt("settings").auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(620.0);
            let mut store = self.core.store.lk();
            let s = &mut store.settings;

            section(ui, "Watching");
            setting(ui, "Watch folders automatically", "When this is off, rules only run when you press Run now.", |ui| {
                let mut on = !s.watching_paused;
                if switch(ui, &mut on, "Watch folders automatically") {
                    watch = Some(on);
                }
            });
            setting(ui, "Settle time", "How long a file has to stay unchanged before rules may touch it.", |ui| {
                ui.add(egui::DragValue::new(&mut s.settle_interval_secs).speed(0.1).range(0.2..=60.0).suffix(" s"));
            });
            setting(ui, "Notifications", "Tell me when rules handled files on their own, or when a folder can't be watched.", |ui| {
                switch(ui, &mut s.notifications, "Notifications");
            });

            section(ui, "History and dry runs");
            setting(ui, "Keep history for", "Older entries can no longer be undone.", |ui| {
                ui.add(egui::DragValue::new(&mut s.history_max_days).range(30..=365).suffix(" days"));
            });
            setting(ui, "Dry run limit", "The list stops after this many matches.", |ui| {
                ui.add(egui::DragValue::new(&mut s.preview_limit).range(10..=5000).suffix(" files"));
            });

            section(ui, "Riverrun");
            setting(ui, "Open at login", "Starts in the menu bar, without a window.", |ui| {
                let mut on = s.launch_at_login;
                if switch(ui, &mut on, "Open at login") {
                    launch = Some(on);
                }
            });
            setting(ui, "Show in the Dock", "While this window is open. The menu bar icon is always there.", |ui| {
                if switch(ui, &mut s.show_dock_icon, "Show in the Dock") {
                    dock = Some(s.show_dock_icon);
                }
            });

            section(ui, "Saved tags");
            ui.label(text("Offered as shortcuts in tag actions.", 12.0, c().dim));
            ui.add_space(4.0);
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                for (i, t) in store.custom_tags.iter().enumerate() {
                    if button(ui, Kind::Plain, Some(Icon::Close), &t.name).on_hover_text("Remove this tag").clicked() {
                        remove = Some(i);
                    }
                }
            });
            remove.inspect(|&i| drop(store.custom_tags.remove(i)));
            ui.horizontal(|ui| {
                let resp = field(ui, &mut self.new_tag, "New tag", 180.0);
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let add = button(ui, Kind::Plain, None, "Add").clicked();
                let name = self.new_tag.trim().to_string();
                if (enter || add) && !name.is_empty() {
                    if !store.custom_tags.iter().any(|t| t.name.eq_ignore_ascii_case(&name)) {
                        store.custom_tags.push(CustomTag { name });
                    }
                    self.new_tag.clear();
                }
            });
            drop(store);

            ui.add_space(26.0);
            ui.horizontal(|ui| {
                self.mark(ui, 26.0);
                ui.label(text(concat!("Riverrun ", env!("CARGO_PKG_VERSION")), 12.0, c().faint));
            });
            ui.add_space(24.0);
        });
        if let Some(on) = watch {
            self.set_watching(on);
        }
        if let Some(on) = dock {
            crate::set_dock_icon_visible(on);
        }
        if let Some(on) = launch {
            match crate::set_launch_at_login(on) {
                Ok(()) => self.core.store.lk().settings.launch_at_login = on,
                Err(e) => {
                    let _ = crate::set_launch_at_login(false);
                    self.core.store.lk().settings.launch_at_login = false;
                    self.toast_err(format!("Could not change the login item: {}", e));
                }
            }
        }
    }

    // ---------- editor ----------

    fn show_editor(&mut self, ui: &mut egui::Ui) {
        let Some(mut rule) = self.editing.take() else { return };
        let mut save = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S));
        let mut cancel = false;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(title(if self.editing_is_new { "New rule" } else { "Edit rule" }));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                save |= button(ui, Kind::Primary, None, "Save rule").clicked();
                cancel = button(ui, Kind::Plain, None, "Cancel").clicked();
            });
        });
        if !self.validation.is_empty() {
            ui.add_space(4.0);
            banner(ui, &self.validation, true);
        }
        ui.add_space(4.0);

        let tags: Vec<String> = self.core.store.lk().custom_tags.iter().map(|t| t.name.clone()).collect();
        egui::ScrollArea::vertical().id_salt("editor").auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(780.0)); // a plain 780 would also widen it
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let name_w = ui.available_width() - 2.0 * 190.0 - 2.0 * 14.0 - 8.0;
                labelled(ui, "Name", |ui| {
                    let resp = field(ui, &mut rule.name, "Sort invoices", name_w);
                    if std::mem::take(&mut self.focus_name) {
                        resp.request_focus();
                    }
                });
                labelled(ui, "Look in", |ui| {
                    let current = scope_label(rule.recursion_depth);
                    combo(ui, "scope", &current, 190.0, |ui| {
                        for n in [0, 1, 2, 3, 4, 5, u32::MAX] {
                            ui.selectable_value(&mut rule.recursion_depth, n, scope_label(n));
                        }
                    });
                });
                labelled(ui, "Runs", |ui| {
                    let label = |auto: bool| if auto { "Automatically" } else { "Only with Run now" };
                    combo(ui, "auto", label(rule.auto_run), 190.0, |ui| {
                        for auto in [true, false] {
                            ui.selectable_value(&mut rule.auto_run, auto, label(auto));
                        }
                    });
                });
            });

            let lead = "Without any condition, the rule takes every file.";
            condition_group(ui, "If all of these are true", lead, &mut rule.mandatory, 0);
            let lead = "Optional. Use this when one match out of several is enough.";
            condition_group(ui, "and at least one of these", lead, &mut rule.optional, 1);

            section(ui, "Then do this, in order");
            let mut remove = None;
            for (i, a) in rule.actions.iter_mut().enumerate() {
                action_editor(ui, a, i, &tags, &mut remove);
            }
            if let Some(i) = remove {
                rule.actions.remove(i);
            }
            let add = button(ui, Kind::Quiet, Some(Icon::Plus), "Add action");
            egui::Popup::menu(&add).show(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                for k in ACTIONS {
                    if ui.selectable_label(false, action_label(k)).clicked() {
                        let (id, kind, params) = (new_id(), k.to_string(), default_params(k));
                        rule.actions.push(Action { id, kind, params, position: 0 });
                        ui.close();
                    }
                }
            });
            rule.actions.iter_mut().enumerate().for_each(|(n, a)| a.position = n);
            ui.add_space(28.0);
        });

        if cancel {
            return self.close_editor();
        }
        if save {
            if rule.name.trim().is_empty() {
                rule.name = suggested_name(&rule);
            }
            self.validation = engine::validate_rule(&rule);
            if self.validation.is_empty() {
                {
                    let mut store = self.core.store.lk();
                    match store.rules.iter().position(|r| r.id == rule.id) {
                        Some(i) => store.rules[i] = rule,
                        None => {
                            rule.priority = store.next_rule_priority(&rule.folder_id);
                            store.rules.push(rule);
                        }
                    }
                }
                return self.autosave(true);
            }
        }
        self.editing = Some(rule);
    }

    // ---------- toasts ----------

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts.retain(|t| t.until > now);
        let Some(next) = self.toasts.iter().map(|t| t.until).min() else { return };
        ctx.request_repaint_after(next - now);
        let mut undo = None;
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(Align2::RIGHT_BOTTOM, egui::vec2(-20.0, -18.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.with_layout(Layout::top_down(Align::RIGHT), |ui| {
                    for (i, t) in self.toasts.iter().enumerate() {
                        let p = c();
                        let (fill, ink) = if t.bad { (p.bad_bg, p.bad) } else { (p.text, p.bg) };
                        let frame = egui::Frame::NONE.fill(fill).corner_radius(8.0).shadow(egui::Shadow {
                            offset: [0, 4],
                            blur: 16,
                            spread: 0,
                            color: Color32::from_black_alpha(50),
                        });
                        frame.inner_margin(egui::Margin::symmetric(14, 9)).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.set_max_width(420.0);
                                ui.add(egui::Label::new(text(&t.text, 13.0, ink)).wrap());
                                if t.removed.is_some() {
                                    ui.add_space(6.0);
                                    let label = bold("Undo", 13.0, ink).underline();
                                    if ui.add(egui::Label::new(label).sense(Sense::click())).clicked() {
                                        undo = Some(i);
                                    }
                                }
                            });
                        });
                    }
                });
            });
        if let Some((folder, rules)) = undo.and_then(|i| self.toasts.remove(i).removed) {
            let mut store = self.core.store.lk();
            let id = folder.as_ref().map(|f| f.id.clone());
            store.folders.extend(folder);
            store.rules.extend(rules);
            drop(store);
            if let Some(id) = id {
                self.go_to_folder(&id);
            }
            self.autosave(true);
        }
    }
}

// ---------- pieces of the lists ----------

fn folder_row(ui: &mut egui::Ui, f: &Folder, rules: usize, selected: bool, problem: Option<&String>) -> egui::Response {
    let p = c();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), Sense::click());
    if selected || resp.hovered() || resp.has_focus() {
        let fill = if selected { p.selected } else { p.line };
        ui.painter().rect_filled(rect, 7.0, fill);
    }
    let name = f.name();
    let ink = if f.enabled { p.text } else { p.faint };
    let glyph = match problem {
        Some(_) => (Icon::Warn, p.bad),
        None => (Icon::Folder, if selected { p.accent_text } else { p.faint }),
    };
    icon(ui.painter(), glyph.0, egui::pos2(rect.left() + 18.0, rect.center().y), 17.0, glyph.1);
    let right = rect.right() - 10.0;
    let count = ui.painter().layout_no_wrap(rules.to_string(), FontId::proportional(12.0), p.faint);
    let left = rect.left() + 36.0;
    let width = right - left;
    let (title, sub) = (rect.top() + 15.0, rect.top() + 32.0);
    let count_w = count.size().x;
    put(ui, count, right - count_w, title);
    let font = if selected { semibold(13.0) } else { FontId::proportional(13.0) };
    put(ui, one_line(ui, &name, font, ink, width - count_w - 8.0), left, title);
    let path = tilde(&f.path);
    let (line, ink) = match problem {
        Some(why) => (why.as_str(), p.bad),
        None if !f.enabled => ("Off", p.faint),
        None => (path.as_str(), p.faint),
    };
    put(ui, one_line(ui, line, FontId::proportional(11.0), ink, width), left, sub);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &name));
    resp.on_hover_text(problem.cloned().unwrap_or_else(|| shellexpand(&f.path)))
}

fn tab_button(ui: &mut egui::Ui, label: &str, n: usize, bad: bool, selected: bool) -> egui::Response {
    let p = c();
    let font = if selected { semibold(13.0) } else { FontId::proportional(13.0) };
    let name = ui.painter().layout_no_wrap(label.into(), font, Color32::PLACEHOLDER);
    let count = if n == 0 { String::new() } else { n.to_string() };
    let count = ui.painter().layout_no_wrap(count, FontId::proportional(12.0), if bad { p.bad } else { p.faint });
    let gap = if n == 0 { 0.0 } else { 6.0 };
    let width = name.size().x + gap + count.size().x;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 28.0), Sense::click());
    let ink = if selected || resp.hovered() || resp.has_focus() { p.text } else { p.dim };
    let name_w = name.size().x;
    let at = egui::pos2(rect.left(), rect.center().y - name.size().y / 2.0);
    ui.painter().galley(at, name, ink);
    put(ui, count, rect.left() + name_w + gap, rect.center().y);
    if selected || resp.has_focus() {
        // sits on the hairline under the whole row
        ui.painter().hline(rect.x_range(), rect.bottom() + 5.0, Stroke::new(2.0, p.accent));
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Where the stream starts and ends.
fn stream_end(ui: &mut egui::Ui, label: &str, top: bool) {
    let p = c();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::hover());
    let x = rect.left() + STREAM_X;
    let y = rect.center().y;
    let pen = Stroke::new(3.0, p.stream);
    let span = if top { y..=rect.bottom() } else { rect.top()..=y };
    ui.painter().vline(x, span, pen);
    ui.painter().circle_filled(egui::pos2(x, y), 1.5, p.stream);
    put(ui, one_line(ui, label, FontId::proportional(12.0), p.faint, rect.width() - GUTTER), rect.left() + GUTTER, y);
}

/// One rule as a sentence beside the stream. A rule that takes the file away is drawn as a
/// side arm, because the rules below it never see that file.
fn rule_row(ui: &mut egui::Ui, rule: &Rule, runs: usize, index: usize, count: usize, intent: &mut Option<Intent>) {
    let p = c();
    let backdrop = ui.painter().add(egui::Shape::Noop);
    let ink = if rule.enabled { p.text } else { p.faint };
    let mut action = Rect::NOTHING;
    let mut title = Rect::NOTHING;
    let builder = egui::UiBuilder::new().id_salt(("rule", &rule.id)).sense(Sense::click());
    let row = ui.scope_builder(builder, |ui| {
        let margin = egui::Margin { left: GUTTER as i8, right: 10, top: 11, bottom: 13 };
        egui::Frame::NONE.inner_margin(margin).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            let head = ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let more = icon_button(ui, Icon::More, "More for this rule");
                    menu(&more, |ui| {
                        let id = || rule.id.clone();
                        if menu_item(ui, Icon::Pencil, "Edit", false) {
                            *intent = Some(Intent::Edit(id()));
                        }
                        if menu_item(ui, Icon::Copy, "Duplicate", false) {
                            *intent = Some(Intent::Duplicate(id()));
                        }
                        if index > 0 && menu_item(ui, Icon::Up, "Move up", false) {
                            *intent = Some(Intent::Move(id(), index - 1));
                        }
                        if index + 1 < count && menu_item(ui, Icon::Down, "Move down", false) {
                            *intent = Some(Intent::Move(id(), index + 2));
                        }
                        if menu_item(ui, Icon::Trash, "Delete", true) {
                            *intent = Some(Intent::Delete(id()));
                        }
                    });
                    let mut on = rule.enabled;
                    if switch(ui, &mut on, &rule.name) {
                        *intent = Some(Intent::Toggle(rule.id.clone(), on));
                    }
                    ui.add_space(6.0);
                    let mut meta = vec![];
                    if !rule.auto_run {
                        meta.push("only with Run now".to_string());
                    }
                    if rule.recursion_depth != u32::MAX {
                        meta.push(scope_label(rule.recursion_depth).to_lowercase());
                    }
                    meta.push(match runs {
                        0 => "not used in 30 days".into(),
                        1 => "1 file in 30 days".into(),
                        n => format!("{} files in 30 days", n),
                    });
                    ui.label(text(meta.join(" \u{00b7} "), 12.0, p.faint));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(bold(&rule.name, 14.0, ink)).truncate());
                    });
                });
            });
            title = head.response.rect;
            ui.add(egui::Label::new(condition_sentence(rule)).wrap());
            action = ui.add(egui::Label::new(action_sentence(rule)).wrap()).rect;
        });
    });
    let (rect, resp) = (row.response.rect, row.response);
    let over = ui.rect_contains_pointer(rect);
    if over || resp.has_focus() {
        let lit = Rect::from_min_max(egui::pos2(rect.left(), rect.top() + 1.0), rect.max);
        ui.painter().set(backdrop, egui::Shape::rect_filled(lit, 8.0, p.hover));
    }

    // the stream, and this rule's place on it
    let x = rect.left() + STREAM_X;
    let pen = Stroke::new(3.0, p.stream);
    ui.painter().vline(x, rect.y_range(), pen);
    let spot = egui::pos2(x, title.center().y);
    if rule.enabled {
        if takes_file(rule) {
            let y = action.top() + 8.0;
            let bend = [
                egui::pos2(x, y - 16.0),
                egui::pos2(x, y - 2.0),
                egui::pos2(x + 3.0, y),
                egui::pos2(x + 13.0, y),
            ];
            let arm = egui::epaint::CubicBezierShape::from_points_stroke(bend, false, Color32::TRANSPARENT, pen);
            ui.painter().add(arm);
        }
        ui.painter().circle(spot, 5.5, p.accent, Stroke::new(2.0, if over { p.hover } else { p.bg }));
    } else {
        ui.painter().circle(spot, 4.5, p.bg, Stroke::new(1.5, p.off));
    }
    if index + 1 < count {
        ui.painter().hline(rect.left() + GUTTER..=rect.right(), rect.bottom(), Stroke::new(1.0, p.line));
    }

    // reordering
    let handle = Rect::from_center_size(egui::pos2(rect.left() + 12.0, spot.y), egui::vec2(20.0, 26.0));
    let grip = ui.interact(handle, ui.scope_id().with(("grip", &rule.id)), Sense::drag());
    if over {
        icon(ui.painter(), Icon::Grip, handle.center(), 14.0, p.faint);
    }
    grip.dnd_set_drag_payload(rule.id.clone());
    grip.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text("Drag to change the order");
    let below = ui.input(|i| i.pointer.interact_pos()).is_some_and(|at| at.y > rect.center().y);
    let gap = index + usize::from(below);
    if resp.dnd_hover_payload::<String>().is_some() {
        let y = if below { rect.bottom() } else { rect.top() };
        ui.painter().hline(rect.x_range(), y, Stroke::new(2.0, p.accent));
    }
    if let Some(dragged) = resp.dnd_release_payload::<String>() {
        *intent = Some(Intent::Move((*dragged).clone(), gap));
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Edit {}", rule.name)));
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && intent.is_none() {
        *intent = Some(Intent::Edit(rule.id.clone()));
    }
}

/// Files that match don't reach the rules below (same test as the engine: the path changed).
fn takes_file(rule: &Rule) -> bool {
    rule.actions.iter().any(|a| match a.kind.as_str() {
        "move_to_folder" | "move_to_trash" | "delete" | "rename" => true,
        "compress" => a.params.get("delete_source").is_some_and(|v| v == "1"),
        _ => false,
    })
}

fn history_row(ui: &mut egui::Ui, h: &HistoryEntry) -> (egui::Response, bool) {
    let p = c();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), Sense::click());
    let name = file_name(&h.original_path);
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect, 7.0, p.hover);
    }
    ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p.line));
    let (glyph, ink, note) = match h.status.as_str() {
        "applied" => (Icon::Check, p.accent_text, ""),
        "undone" => (Icon::Undo, p.faint, "Undone. "),
        "failed" => (Icon::Warn, p.bad, "Failed: "),
        "needs_confirmation" => (Icon::Warn, p.warn, "Needs confirmation. "),
        _ => (Icon::Close, p.faint, "Skipped: "),
    };
    icon(ui.painter(), glyph, egui::pos2(rect.left() + 14.0, rect.center().y), 15.0, ink);
    let mut undone = false;
    let mut right = rect.right() - 8.0;
    if h.can_undo() {
        let spot = Rect::from_min_max(egui::pos2(right - 62.0, rect.top() + 9.0), egui::pos2(right, rect.bottom() - 9.0));
        let mut inner = ui.new_child(egui::UiBuilder::new().id_salt(("undo", &h.id)).max_rect(spot));
        undone = button(&mut inner, Kind::Quiet, Some(Icon::Undo), "Undo").clicked();
    }
    right -= 84.0;
    let when = ui.painter().layout_no_wrap(friendly_time(h.created_at, now_secs()), FontId::proportional(12.0), p.faint);
    let when_w = when.size().x;
    put(ui, when, right - when_w, rect.center().y);
    let left = rect.left() + 32.0;
    let width = right - when_w - 16.0 - left;
    put(ui, one_line(ui, &name, semibold(13.0), p.text, width), left, rect.top() + 15.0);
    let what = tilde_all(h.message.as_deref().unwrap_or(&h.action_kind));
    let line = format!("{}{} \u{00b7} {}", note, what, h.rule_name);
    let ink = if h.status == "failed" { p.bad } else { p.dim };
    put(ui, one_line(ui, &line, FontId::proportional(12.0), ink, width), left, rect.top() + 32.0);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    let tip = format!("{}\n{}\nClick to show it in Finder", h.original_path, line);
    (resp.on_hover_text(tip), undone)
}

fn empty_state(ui: &mut egui::Ui, title: &str, body: &str, action: impl FnOnce(&mut egui::Ui)) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.2);
        ui.label(bold(title, 16.0, c().text));
        ui.scope(|ui| {
            ui.set_max_width(400.0);
            ui.label(text(body, 13.0, c().dim));
        });
        ui.add_space(12.0);
        action(ui);
    });
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(22.0);
    ui.label(bold(title, 14.0, c().text));
    ui.add_space(2.0);
}

fn setting(ui: &mut egui::Ui, title: &str, about: &str, control: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            control(ui);
            ui.add_space(16.0);
            ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(text(title, 13.0, c().text));
                ui.label(text(about, 12.0, c().dim));
            });
        });
    });
    ui.add_space(6.0);
    hairline(ui);
}

fn labelled<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.label(text(label, 12.0, c().dim));
        add(ui)
    })
    .inner
}

// ---------- rules as sentences ----------

/// Conditions on the same field with the same operator read as one: "is stl, 3mf or step".
fn phrases(list: &[Condition], merge: impl Fn(&Condition) -> bool) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(&Condition, Vec<String>)> = vec![];
    for c in list {
        let values: Vec<String> = match c.operator.as_str() {
            "matches_regex" => vec![c.value.clone()],
            _ => c.value.split([',', ';']).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect(),
        };
        let twin = out.iter_mut().find(|(o, _)| merge(c) && (&o.kind, &o.operator) == (&c.kind, &c.operator));
        match twin {
            Some((_, v)) => v.extend(values),
            None => out.push((c, values)),
        }
    }
    let lead = |c: &Condition| format!("{} {} ", kind_label(&c.kind).to_lowercase(), operator_label(&c.operator));
    out.into_iter().map(|(c, v)| (lead(c), v)).collect()
}

struct Sentence {
    job: LayoutJob,
    quiet: Color32,
    strong: Color32,
}

impl Sentence {
    fn new(enabled: bool) -> Self {
        let p = c();
        let strong = if enabled { p.text } else { p.faint };
        Sentence { job: LayoutJob::default(), quiet: if enabled { p.dim } else { p.faint }, strong }
    }

    fn say(&mut self, s: &str) {
        self.job.append(s, 0.0, format(FontId::proportional(13.0), self.quiet));
    }

    fn stress(&mut self, s: &str) {
        self.job.append(s, 0.0, format(semibold(13.0), self.strong));
    }

    fn phrase(&mut self, (lead, values): &(String, Vec<String>)) {
        self.say(lead);
        for (i, v) in values.iter().enumerate() {
            if i > 0 {
                self.say(if i + 1 == values.len() { " or " } else { ", " });
            }
            self.stress(v);
        }
    }
}

fn condition_sentence(rule: &Rule) -> LayoutJob {
    let mut s = Sentence::new(rule.enabled);
    let all = phrases(&rule.mandatory, |_| true);
    // "not a" or "not b" is something else than "not a or b"
    let any = phrases(&rule.optional, |c| !c.operator.contains("not"));
    if all.is_empty() && any.is_empty() {
        s.say("Every file");
        return s.job;
    }
    s.say("If ");
    for (i, ph) in all.iter().enumerate() {
        s.say(if i > 0 { " and " } else { "" });
        s.phrase(ph);
    }
    if !all.is_empty() && !any.is_empty() {
        s.say(", and ");
    }
    for (i, ph) in any.iter().enumerate() {
        s.say(match i {
            0 if any.len() > 1 => "either ",
            0 => "",
            _ => " or ",
        });
        s.phrase(ph);
    }
    s.job
}

fn action_sentence(rule: &Rule) -> LayoutJob {
    let mut s = Sentence::new(rule.enabled);
    if rule.actions.is_empty() {
        s.say("No action yet, so nothing happens");
    }
    for (i, a) in rule.actions.iter().enumerate() {
        let (verb, what) = action_words(a);
        let verb = if i == 0 { capitalize_first(verb) } else { verb.to_string() };
        if i > 0 {
            s.say(", then ");
        }
        s.say(&verb);
        if !what.is_empty() {
            s.say(" ");
            s.stress(&what);
        }
    }
    s.job
}

fn action_words(a: &Action) -> (&'static str, String) {
    let get = |k: &str| a.params.get(k).cloned().unwrap_or_default();
    let app = || file_name(&get("application_path")).trim_end_matches(".app").to_string();
    match a.kind.as_str() {
        "move_to_folder" => ("move to", tilde(&get("destination"))),
        "copy_to_folder" => ("copy to", tilde(&get("destination"))),
        "move_to_trash" => ("move to", "Trash".into()),
        "delete" => ("delete permanently", String::new()),
        "rename" if get("pattern").is_empty() => ("tidy up the name", String::new()),
        "rename" => ("rename to", get("pattern")),
        "add_tag" => ("tag with", get("tags")),
        "remove_tag" => ("remove the tag", get("tags")),
        "set_color_label" if get("label") == "clear" => ("clear the colour label", String::new()),
        "set_color_label" => ("label", get("label")),
        "run_script" => ("run a script", String::new()),
        "run_shortcut" => ("run the shortcut", get("shortcut_name")),
        "compress" if get("destination").is_empty() => ("zip next to the original", String::new()),
        "compress" => ("zip into", tilde(&get("destination"))),
        "uncompress" => ("unzip in place", String::new()),
        "import_to_library" => {
            let list = get("target_playlist");
            let lib = if get("library_type").is_empty() { "music".into() } else { get("library_type") };
            ("import into", if list.is_empty() { lib } else { format!("{}, {}", lib, list) })
        }
        "open_application" => ("open", app()),
        "pass_file_to_application" => ("open with", app()),
        _ => ("do something unknown", a.kind.clone()),
    }
}

/// Name for a rule the user didn't name.
fn suggested_name(rule: &Rule) -> String {
    let (verb, what) = rule.actions.first().map(action_words).unwrap_or(("new rule", String::new()));
    let raw = format!("{} {}", verb, what.trim_end_matches('/').rsplit('/').next().unwrap_or(""));
    capitalize_first(raw.trim())
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn scope_label(depth: u32) -> String {
    match depth {
        0 => "This folder only".into(),
        1 => "1 level of subfolders".into(),
        u32::MAX => "All subfolders".into(),
        n => format!("{} levels of subfolders", n),
    }
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// Path as people write it: ~ instead of the home folder.
fn tilde(path: &str) -> String {
    match path.strip_prefix(&home()) {
        Some(rest) if home().len() > 1 && (rest.is_empty() || rest.starts_with('/')) => format!("~{}", rest),
        _ => path.to_string(),
    }
}

/// The same for paths inside a message.
fn tilde_all(s: &str) -> String {
    match home() {
        h if h.len() > 1 => s.replace(&format!("{}/", h), "~/"),
        _ => s.to_string(),
    }
}

// ---------- editor pieces ----------

fn condition_group(ui: &mut egui::Ui, title: &str, about: &str, list: &mut Vec<Condition>, group: usize) {
    section(ui, title);
    if list.is_empty() {
        ui.label(text(about, 12.0, c().dim));
    }
    let mut remove = None;
    for (i, cond) in list.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let before = cond.kind.clone();
            combo(ui, ("kind", group, i), kind_label(&cond.kind), 160.0, |ui| {
                for k in KINDS {
                    ui.selectable_value(&mut cond.kind, k.to_string(), kind_label(k));
                }
            });
            let allowed = allowed_operators(&cond.kind);
            if cond.kind != before && !allowed.contains(&cond.operator.as_str()) {
                cond.operator = allowed[0].to_string();
            }
            combo(ui, ("op", group, i), operator_label(&cond.operator), 160.0, |ui| {
                for o in allowed {
                    ui.selectable_value(&mut cond.operator, o.to_string(), operator_label(o));
                }
            });
            let width = ui.available_width() - 26.0 - 8.0;
            let choices: &[&str] = match cond.kind.as_str() {
                "color_label" => &COLOR_LABELS,
                "kind" => &FILE_KINDS,
                _ => &[],
            };
            if choices.is_empty() {
                field(ui, &mut cond.value, value_hint(&cond.kind, &cond.operator), width);
            } else {
                let current = if cond.value.is_empty() { "Choose one" } else { &cond.value }.to_string();
                combo(ui, ("value", group, i), &current, width, |ui| {
                    for v in choices {
                        ui.selectable_value(&mut cond.value, v.to_string(), *v);
                    }
                });
            }
            if icon_button(ui, Icon::Close, "Remove this condition").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        list.remove(i);
    }
    if button(ui, Kind::Quiet, Some(Icon::Plus), "Add condition").clicked() {
        let (kind, operator) = ("name".into(), "contains".into());
        list.push(Condition { id: new_id(), kind, operator, value: String::new() });
    }
}

fn action_editor(ui: &mut egui::Ui, a: &mut Action, i: usize, tags: &[String], remove: &mut Option<usize>) {
    if i > 0 {
        ui.add_space(4.0);
        hairline(ui);
        ui.add_space(4.0);
    }
    ui.horizontal_top(|ui| {
        let before = a.kind.clone();
        // in a row of its own, which centres the label in the box
        ui.horizontal(|ui| {
            combo(ui, ("action", i), action_label(&a.kind), 200.0, |ui| {
                for k in ACTIONS {
                    ui.selectable_value(&mut a.kind, k.to_string(), action_label(k));
                }
            });
        });
        if a.kind != before {
            a.params = default_params(&a.kind);
        }
        let width = ui.available_width() - 26.0 - 8.0;
        ui.vertical(|ui| {
            ui.set_width(width);
            for p in action_params(&a.kind) {
                action_param(ui, a, *p, i, tags, width);
            }
            match a.kind.as_str() {
                "delete" => hint(ui, "Skips the Trash. This can't be undone.", true),
                "move_to_trash" => hint(ui, "The file can be put back from the history.", false),
                "uncompress" => hint(ui, "The contents land next to the ZIP file.", false),
                _ => {}
            }
        });
        if icon_button(ui, Icon::Close, "Remove this action").clicked() {
            *remove = Some(i);
        }
    });
}

fn hint(ui: &mut egui::Ui, s: &str, bad: bool) {
    ui.add_space(5.0);
    ui.add(egui::Label::new(text(s, 12.0, if bad { c().bad } else { c().dim })).wrap());
}

fn flag(ui: &mut egui::Ui, a: &mut Action, key: &str, label: &str) {
    let mut on = a.params.get(key).is_some_and(|x| x == "1");
    if ui.checkbox(&mut on, text(label, 13.0, c().text)).changed() {
        a.params.insert(key.into(), if on { "1" } else { "0" }.into());
    }
}

fn param_field(ui: &mut egui::Ui, a: &mut Action, key: &str, hint: &str, width: f32) {
    let mut v = a.params.get(key).cloned().unwrap_or_default();
    if field(ui, &mut v, hint, width).changed() {
        a.params.insert(key.into(), v);
    }
}

fn param_choice(ui: &mut egui::Ui, a: &mut Action, key: &str, i: usize, width: f32, choices: &[(&str, &str)]) {
    let cur = a.params.get(key).cloned().unwrap_or_default();
    let label = choices.iter().find(|(v, _)| *v == cur).map_or(cur.as_str(), |(_, l)| l);
    let mut picked = cur.clone();
    combo(ui, (key, i), label, width, |ui| {
        for (v, l) in choices {
            ui.selectable_value(&mut picked, v.to_string(), *l);
        }
    });
    if picked != cur {
        a.params.insert(key.into(), picked);
    }
}

fn picker(ui: &mut egui::Ui, a: &mut Action, key: &str, sample: &str, what: &str, prompt: &str, width: f32) {
    ui.horizontal(|ui| {
        param_field(ui, a, key, sample, width - 98.0);
        if button(ui, Kind::Plain, None, "Choose\u{2026}").clicked() {
            if let Some(path) = pick(what, prompt) {
                a.params.insert(key.into(), tilde(&path));
            }
        }
    });
}

fn action_param(ui: &mut egui::Ui, a: &mut Action, p: Param, i: usize, tags: &[String], width: f32) {
    match p {
        Param::Destination => {
            let sample = if a.kind == "compress" { "Next to the original" } else { "~/Archive/{year}" };
            picker(ui, a, "destination", sample, "folder", "Choose the destination", width);
            hint(ui, "{year} {month} {day} become today's date, {fyear} {fmonth} {fday} the file's.", false);
        }
        Param::ArchiveName => {
            labelled(ui, "Archive name", |ui| param_field(ui, a, "archive_name", "{name}-{timestamp}.zip", width));
        }
        Param::RenamePattern => {
            param_field(ui, a, "pattern", "{name}-{current_date}.{extension}", width);
            hint(ui, "You can use {name} {extension} {current_date} {date_created} {date_modified} {size}.", false);
        }
        Param::CleanFileName => flag(ui, a, "clean_file_name", "Tidy the name: lower case, dashes, no accents"),
        Param::Tags => {
            param_field(ui, a, "tags", "receipt, tax", width);
            let mut list: Vec<String> = a.params.get("tags").map_or(vec![], |t| {
                t.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
            });
            ui.horizontal_wrapped(|ui| {
                for t in tags
                    .iter()
                    .filter(|t| !list.iter().any(|x| x.eq_ignore_ascii_case(t)))
                    .cloned()
                    .collect::<Vec<_>>()
                {
                    if button(ui, Kind::Quiet, Some(Icon::Plus), &t).clicked() {
                        list.push(t);
                        a.params.insert("tags".into(), list.join(", "));
                    }
                }
            });
        }
        Param::ColorLabel => {
            let mut choices = vec![("clear", "Clear the label")];
            choices.extend(COLOR_LABELS.map(|l| (l, l)));
            param_choice(ui, a, "label", i, 200.0, &choices);
        }
        Param::Script => {
            let mut v = a.params.get("script").cloned().unwrap_or_default();
            if code_field(ui, &mut v, "echo \"$RIVERRUN_FILE\"").changed() {
                a.params.insert("script".into(), v);
            }
            hint(
                ui,
                "Bash, once per file, with its path in $RIVERRUN_FILE. Stopped after 60 seconds. Can't be undone.",
                false,
            );
        }
        Param::ShortcutName => param_field(ui, a, "shortcut_name", "Name of the shortcut", width),
        Param::LibraryType => {
            param_choice(ui, a, "library_type", i, 200.0, &[("music", "Music"), ("photos", "Photos"), ("tv", "TV")]);
        }
        Param::Playlist => {
            labelled(ui, "Playlist or album", |ui| param_field(ui, a, "target_playlist", "Optional", width));
            hint(ui, "macOS asks for permission the first time.", false);
        }
        Param::ApplicationPath => {
            picker(ui, a, "application_path", "/Applications/Preview.app", "file", "Choose an application", width);
        }
        Param::PassFile => flag(ui, a, "pass_file", "Hand it the file"),
        Param::Conflict => {
            labelled(ui, "If the name is taken there", |ui| {
                let choices = [("rename", "Keep both, add a number"), ("skip", "Leave the file here"), ("replace", "Replace the other file")];
                param_choice(ui, a, "conflict", i, 220.0, &choices);
            });
        }
        Param::DeleteSource => flag(ui, a, "delete_source", "Delete the original afterwards (can't be undone)"),
    }
}

fn default_params(kind: &str) -> std::collections::BTreeMap<String, String> {
    let set: &[(&str, &str)] = match kind {
        "move_to_folder" | "copy_to_folder" => &[("conflict", "rename")],
        "import_to_library" => &[("library_type", "music")],
        "set_color_label" => &[("label", "blue")],
        _ => &[],
    };
    set.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

// ---------- macOS helpers ----------

/// `open`, on a thread so the child is reaped without holding up the window.
fn open(args: &[&str]) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    std::thread::spawn(move || std::process::Command::new("/usr/bin/open").args(args).output());
}

/// The system's own file dialog, by way of AppleScript. `what` is "file" or "folder".
fn pick(what: &str, prompt: &str) -> Option<String> {
    let expr = match what {
        "folder" => "POSIX path of (choose folder with prompt (item 1 of argv))",
        "file" => "POSIX path of (choose file with prompt (item 1 of argv))",
        _ => return None,
    };
    let out = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv", "-e", expr, "-e", "end run", "--", prompt])
        .output()
        .ok()?;
    let path = String::from_utf8_lossy(&out.stdout).trim().trim_end_matches('/').to_string();
    (out.status.success() && !path.is_empty()).then_some(path)
}

// ---------- screenshots ----------

impl App {
    fn capture_frame(&mut self, ctx: &egui::Context) {
        let Some(cap) = &mut self.capture else { return };
        if cap.done || cap.requested || (self.frame_no < 30 && cap.started.elapsed() < Duration::from_secs(2)) {
            return;
        }
        cap.requested = true;
        let path = cap.path.clone();
        ctx.request_screenshot(move |img| {
            let rgba: Vec<u8> = img.pixels.iter().flat_map(|p| [p.r(), p.g(), p.b(), 255]).collect();
            if let Some(png) = encode_png(&rgba, img.width() as u32, img.height() as u32) {
                let _ = std::fs::write(&path, png);
            }
            std::process::exit(0);
        });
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
    let stride = (w as usize).checked_mul(4)?;
    let total = stride.checked_mul(h as usize)?;
    if rgba.len() < total {
        return None;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cond(kind: &str, operator: &str, value: &str) -> Condition {
        Condition { id: new_id(), kind: kind.into(), operator: operator.into(), value: value.into() }
    }

    #[test]
    fn rules_read_like_the_engine_behaves() {
        let mut r = Rule::new("f", 0);
        assert_eq!(condition_sentence(&r).text, "Every file");
        r.mandatory = vec![cond("extension", "is", "stl"), cond("name", "contains", "v2"), cond("extension", "is", "3mf;step")];
        assert_eq!(condition_sentence(&r).text, "If extension is stl, 3mf or step and name contains v2");
        r.optional = vec![cond("name", "is_not", "a"), cond("name", "is_not", "b")];
        r.mandatory.truncate(1);
        assert_eq!(condition_sentence(&r).text, "If extension is stl, and either name is not a or name is not b");

        let act = |kind: &str, k: &str, v: &str| Action {
            kind: kind.into(),
            params: [(k.to_string(), v.to_string())].into(),
            ..Default::default()
        };
        r.actions = vec![act("add_tag", "tags", "tax")];
        assert!(!takes_file(&r));
        r.actions.push(act("move_to_folder", "destination", "/x/Invoices"));
        assert!(takes_file(&r));
        assert_eq!(action_sentence(&r).text, "Tag with tax, then move to /x/Invoices");
        assert_eq!(suggested_name(&r), "Tag with tax");
    }
}
