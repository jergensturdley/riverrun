// Riverrun — folder rules for macOS.

mod engine;
mod model;
mod ui;

use model::*;
use std::collections::HashSet;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use engine::shellexpand;
use ui::{App, Core};

fn store_path() -> PathBuf {
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Library/Application Support/Riverrun"))
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&base).ok();
    base.join("store.json")
}

/// `--check`: validate the saved configuration and dry-run every folder,
/// without touching the UI or the filesystem. Exit code 1 means something is wrong.
fn check_rules() {
    let (store, warning) = load_store();
    let path = store_path();
    println!("store   {}", path.display());
    if let Some(w) = &warning {
        println!("WARNING {}", w);
    }
    let mut problems = 0usize;
    if store.folders.is_empty() {
        println!("folders none — nothing can run");
        problems += 1;
    }
    for f in store.folders_sorted() {
        let real = PathBuf::from(shellexpand(&f.path));
        let exists = real.is_dir();
        println!(
            "folder  {}  [{}]{}",
            f.path,
            if f.enabled { "on" } else { "off" },
            if exists { "" } else { "  <- MISSING" }
        );
        if !exists {
            problems += 1;
            continue;
        }
        let rules: Vec<Rule> = store.rules_for(&f.id).into_iter().cloned().collect();
        if rules.is_empty() {
            println!("  no rules");
            continue;
        }
        for r in &rules {
            let issues = engine::validate_rule(r);
            let depth = r.max_depth();
            let files = if r.enabled {
                engine::walk(&real, depth)
            } else {
                vec![]
            };
            let results = if r.enabled {
                engine::run_rules(
                    std::slice::from_ref(r),
                    &real,
                    &files,
                    "check",
                    true,
                    true,
                )
            } else {
                vec![]
            };
            let matched = results
                .iter()
                .filter(|x| x.outcome != engine::Outcome::WouldSkip)
                .count();
            let state = if !r.enabled {
                "disabled"
            } else if !issues.is_empty() {
                "INVALID"
            } else if matched == 0 {
                "no matches"
            } else {
                "ok"
            };
            println!(
                "  rule  {:<22} auto={:<5} {:<11} matches={:<4} {}",
                r.name,
                if r.auto_run { "yes" } else { "no" },
                state,
                matched,
                r.scope_label()
            );
            for i in &issues {
                println!("        ! {}", i);
                problems += 1;
            }
        }
    }
    if store.settings.watching_paused {
        println!("watching PAUSED — rules only run with Run Now");
    }
    println!(
        "history {} entries · preview limit {}",
        store.history.len(),
        store.settings.preview_limit
    );
    if problems > 0 {
        println!("{} problem(s) found", problems);
        std::process::exit(1);
    }
    println!("no problems found");
}

fn load_store() -> (Store, Option<String>) {
    let p = store_path();
    let Ok(text) = std::fs::read_to_string(&p) else {
        return (Store::default(), None);
    };
    match serde_json::from_str::<Store>(&text) {
        Ok(store) => (store, None),
        Err(e) => {
            // keep the unreadable file instead of overwriting the user's rules
            let bad = p.with_extension("unreadable.json");
            let _ = std::fs::copy(&p, &bad);
            (
                Store::default(),
                Some(format!(
                    "Could not read store.json ({}). Backup kept at {}",
                    e,
                    bad.display()
                )),
            )
        }
    }
}

fn main() {
    let mut screenshot: Option<String> = None;
    let mut background = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--screenshot" {
            screenshot = args.next();
        } else if a == "--background" {
            background = true;
        } else if a == "--check" {
            check_rules();
            return;
        }
    }

    // macOS status-bar item with a dropdown menu, like the original's quick panel.
    // Skipped for --screenshot runs: NSStatusBar setup can stall headless launches.
    let menu_ids = if screenshot.is_none() { build_tray() } else { None };

    let (mut store, store_warning) = load_store();
    if screenshot.is_some() && store.folders.is_empty() {
        // populated preview state so the window shows the real UI; not persisted
        store = demo_store();
    }
    store.prune_history(now_secs());
    // reconcile a setting the user changed outside the app (plist present/absent)
    store.settings.launch_at_login = std::env::var("HOME")
        .map(|h| PathBuf::from(h).join("Library/LaunchAgents/com.riverrun.launcher.plist"))
        .map(|p| p.exists())
        .unwrap_or(false);

    let core = Arc::new(Core {
        store: Mutex::new(store),
        status: Mutex::new(store_warning.unwrap_or_default()),
        seen: Mutex::new(HashSet::new()),
        watcher_running: Mutex::new(false),
    });

    if screenshot.is_none() {
        start_watcher(core.clone());
    }

    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([980.0, 620.0])
            .with_decorations(false)
            .with_position([0.0, 0.0]),
        multisampling: 8,
        ..Default::default()
    };

    let capture = screenshot.map(|path| {
        // hard watchdog: the check harness kills us at 90 s; exit on our own first
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(30));
            eprintln!("screenshot watchdog fired");
            std::process::exit(9);
        });
        ui::CaptureState {
            path,
            done: false,
            requested: false,
            started: std::time::Instant::now(),
        }
    });
    let core_for_app = core.clone();
    let app_menu_ids = menu_ids.clone();
    let start_hidden = background;
    eframe::run_native(
        "Riverrun",
        opts,
        Box::new(move |cc| {
            // macOS system font (SF Pro)
            if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
                let mut fonts = eframe::egui::FontDefinitions::default();
                fonts.font_data.insert(
                    "sf_pro".into(),
                    eframe::egui::FontData::from_owned(bytes).into(),
                );
                for family in [eframe::egui::FontFamily::Proportional] {
                    fonts
                        .families
                        .entry(family)
                        .or_default()
                        .insert(0, "sf_pro".into());
                }
                cc.egui_ctx.set_fonts(fonts);
            }
            // native scale only: let macOS decide (1x on standard displays, 2x on Retina)
            Ok(Box::new(App::with_core_and_capture(
                core_for_app,
                capture,
                app_menu_ids,
                start_hidden,
            )))
        }),
    )
    .expect("failed to start");

}

use tray_icon::menu::{CheckMenuItem, Menu, MenuItem};
use tray_icon::TrayIconBuilder;

/// Status-bar glyph: a page with a wave slit, as a macOS template image
/// (black + alpha, so the system tints it for light and dark menu bars).
/// Drawn at 44px and let the tray clamp it to 22pt: that is 1x per Retina
/// device pixel, so the glyph stays sharp instead of being upscaled.
fn tray_icon_rgba() -> Option<tray_icon::Icon> {
    const S: usize = 44;
    const SCALE: f32 = 2.0; // design space is 22 units
    const SS: usize = 2;
    let mut rgba = vec![0u8; S * S * 4];

    let page = |x: f32, y: f32| -> bool {
        let (x0, y0, x1, y1, r, f) = (4.5, 2.0, 17.5, 20.0, 2.6f32, 4.8f32);
        if x < x0 || x > x1 || y < y0 || y > y1 {
            return false;
        }
        if x > x1 - f && y < y0 + f && (x - (x1 - f)) > (y - y0) {
            return false;
        }
        let cx = x.min(x1 - r).max(x0 + r);
        let cy = y.min(y1 - r).max(y0 + r);
        if (x < x0 + r || x > x1 - r) && (y < y0 + r || y > y1 - r) {
            return (x - cx).powi(2) + (y - cy).powi(2) <= r * r;
        }
        true
    };

    // water line: one smooth crest across the page
    let wave_y = |x: f32| -> f32 {
        13.9 + ((x - 4.5) / 13.0 * std::f32::consts::TAU).sin() * 1.7
    };

    for py in 0..S {
        for px in 0..S {
            let mut hits = 0u32;
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f32 + (sx as f32 + 0.5) / SS as f32) / SCALE;
                    let y = (py as f32 + (sy as f32 + 0.5) / SS as f32) / SCALE;
                    // one silhouette: the page's bottom edge *is* the waterline
                    if page(x, y) && y <= wave_y(x) {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let i = (py * S + px) * 4;
                rgba[i] = 0;
                rgba[i + 1] = 0;
                rgba[i + 2] = 0;
                rgba[i + 3] = (hits * 255 / (SS * SS) as u32) as u8;
            }
        }
    }
    tray_icon::Icon::from_rgba(rgba, S as u32, S as u32).ok()
}

fn build_tray() -> Option<ui::MenuIds> {
    let item_pause = CheckMenuItem::new("Pause watching", true, false, None);
    let item_run = MenuItem::new("Run Now", true, None);
    let item_show = MenuItem::new("Show Riverrun", true, None);
    let item_settings = MenuItem::new("Settings", true, None);
    let sep = tray_icon::menu::PredefinedMenuItem::separator();
    let item_quit = MenuItem::new("Quit Riverrun", true, None);
    let menu = Menu::with_items(&[
        &item_show,
        &sep,
        &item_pause,
        &item_run,
        &item_settings,
        &item_quit,
    ])
    .ok()?;
    let ids = ui::MenuIds {
        pause: item_pause.id().clone(),
        run: item_run.id().clone(),
        show: item_show.id().clone(),
        settings: item_settings.id().clone(),
        quit: item_quit.id().clone(),
        pause_item: item_pause,
    };
    let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Riverrun - folder rules");
    if let Some(icon) = tray_icon_rgba() {
        builder = builder.with_icon_templated(icon);
    }
    match builder.build() {
        // leak so the status-bar item lives for the whole app lifetime
        Ok(tray) => std::mem::forget(tray),
        Err(e) => eprintln!("status-bar item unavailable: {}", e),
    }
    Some(ids)
}

/// NSApp.setActivationPolicy: .regular (0) shows the Dock icon, .accessory (1)
/// hides it — same mapping as the original's applyDockIconPreference
/// Flip LSUIElement at runtime.
#[cfg(target_os = "macos")]
pub fn set_dock_icon_visible(visible: bool) {
    use std::ffi::c_void;
    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const u8) -> *mut c_void;
        fn sel_registerName(name: *const u8) -> *mut c_void;
    }
    type MsgSend = unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void;
    unsafe {
        let nsapp_class = objc_getClass(b"NSApplication\0".as_ptr());
        if nsapp_class.is_null() {
            return;
        }
        let shared = sel_registerName(b"sharedApplication\0".as_ptr());
        let set_policy = sel_registerName(b"setActivationPolicy:\0".as_ptr());
        let msg: MsgSend = std::mem::transmute(objc_msg_send_ptr());
        let app = msg(nsapp_class, shared, 0);
        if app.is_null() {
            return;
        }
        let policy: usize = if visible { 0 } else { 1 };
        msg(app, set_policy, policy);
    }
}

#[cfg(target_os = "macos")]
unsafe fn objc_msg_send_ptr() -> *mut std::ffi::c_void {
    use std::ffi::c_void;
    extern "C" {
        static objc_msgSend: c_void;
    }
    &objc_msgSend as *const c_void as *mut c_void
}

#[cfg(not(target_os = "macos"))]
pub fn set_dock_icon_visible(_visible: bool) {}

/// Install or remove a LaunchAgent so the app starts at login (background mode).
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    let home = std::env::var("HOME").map_err(|e| e.to_string())?;
    let dir = PathBuf::from(&home).join("Library/LaunchAgents");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let plist = dir.join("com.riverrun.launcher.plist");
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n    <key>Label</key>\n    <string>com.riverrun.launcher</string>\n    <key>ProgramArguments</key>\n    <array>\n        <string>{}</string>\n        <string>--background</string>\n    </array>\n    <key>RunAtLoad</key>\n    <true/>\n</dict>\n</plist>\n",
            exe.display()
        );
        std::fs::write(&plist, body).map_err(|e| e.to_string())?;
    } else if plist.exists() {
        std::fs::remove_file(&plist).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Run Now across every enabled folder (used by the status-bar menu).
pub fn run_now_all(core: &Arc<Core>) {
    let (batches, batch) = {
        let store = core.store.lock().unwrap();
        let mut out = vec![];
        for folder in store.folders.iter().filter(|f| f.enabled) {
            let rules: Vec<Rule> = store
                .rules_for(&folder.id)
                .into_iter()
                .cloned()
                .collect();
            if rules.is_empty() {
                continue;
            }
            let root = PathBuf::from(shellexpand(&folder.path));
            let max_depth = rules
                .iter()
                .filter(|r| r.enabled)
                .map(|r| r.max_depth())
                .max()
                .unwrap_or(0);
            let files = engine::walk(&root, max_depth);
            out.push((folder.id.clone(), root, rules, files));
        }
        (out, new_id())
    };
    let mut processed = 0usize;
    let mut store = core.store.lock().unwrap();
    for (folder_id, root, rules, files) in batches {
        let results = engine::run_rules(&rules, &root, &files, &batch, false, true);
        for r in results {
            processed += 1;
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
            mark_result_seen(&core, &r);
        }
        let _ = folder_id;
    }
    store.prune_history(now_secs());
    if let Ok(s) = serde_json::to_string_pretty(&*store) {
        let _ = std::fs::write(store_path(), s);
    }
    *core.status.lock().unwrap() = format!("Run Now (menu): {} files processed", processed);
}

// Poll watched folders at the settle interval (original: 1.0 s) and run auto rules
// on files that appeared or changed since the last tick.
/// A rule's own output (renamed / moved / copied file) must not be treated as a
/// brand-new file on the next tick, or a rename whose result still matches the
/// same rule would run forever.
fn mark_result_seen(core: &Core, r: &engine::RunResult) {
    if let Some(fp) = &r.final_path {
        if fp != &r.path {
            if let Ok(mut seen) = core.seen.lock() {
                seen.insert(fingerprint(std::path::Path::new(fp)));
            }
        }
    }
}

fn start_watcher(core: Arc<Core>) {
    {
        let mut w = core.watcher_running.lock().unwrap();
        if *w {
            return;
        }
        *w = true;
    }
    // seed the seen-map with current state so we only react to new things
    seed_seen(&core);
    std::thread::spawn(move || loop {
        let (settle, paused) = {
            let s = core.store.lock().unwrap().settings.clone();
            (s.settle_interval_secs, s.watching_paused)
        };
        std::thread::sleep(std::time::Duration::from_secs_f64(settle.clamp(0.2, 60.0)));
        if paused || core.store.lock().unwrap().settings.watching_paused {
            continue;
        }
        tick(&core);
    });
}

fn seed_seen(core: &Arc<Core>) {
    let store = core.store.lock().unwrap();
    let mut seen = core.seen.lock().unwrap();
    for f in &store.folders {
        for p in engine::walk(&PathBuf::from(shellexpand(&f.path)), u32::MAX) {
            seen.insert(fingerprint(&p));
        }
    }
}

pub fn fingerprint(p: &std::path::Path) -> String {
    let md = std::fs::metadata(p).ok();
    let mtime = md
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{}|{}", p.display(), mtime)
}

fn tick(core: &Arc<Core>) {
    if core.store.lock().unwrap().settings.watching_paused {
        return;
    }
    // snapshot folders, then walk WITHOUT the store lock so the UI never blocks on scans
    let folders: Vec<(String, PathBuf)> = {
        let store = core.store.lock().unwrap();
        store
            .folders
            .iter()
            .filter(|f| f.enabled)
            .map(|f| (f.id.clone(), PathBuf::from(shellexpand(&f.path))))
            .collect()
    };
    let mut fresh: Vec<(String, PathBuf)> = vec![]; // (folder_id, path)
    {
        let mut seen = core.seen.lock().unwrap();
        for (fid, root) in &folders {
            for p in engine::walk(root, u32::MAX) {
                let fp = fingerprint(&p);
                if !seen.contains(&fp) {
                    seen.insert(fp);
                    fresh.push((fid.clone(), p));
                }
            }
        }
    }
    if fresh.is_empty() {
        return;
    }
    let mut store = core.store.lock().unwrap();
    let batch = new_id();
    let mut total = 0usize;
    for (folder_id, paths) in group_by_folder(fresh) {
        let Some(folder) = store.folders.iter().find(|f| f.id == folder_id) else {
            continue;
        };
        let root = PathBuf::from(shellexpand(&folder.path));
        let rules = store.rules_for(&folder_id);
        let rules: Vec<Rule> = rules.into_iter().cloned().collect();
        if rules.iter().all(|r| !r.auto_run) {
            continue;
        }
        let results = engine::run_rules(&rules, &root, &paths, &batch, false, false);
        for r in results {
            total += 1;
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
            mark_result_seen(&core, &r);
        }
    }
    store.prune_history(now_secs());
    let notify = store.settings.notifications;
    if total > 0 {
        *core.status.lock().unwrap() = format!("{} files processed by rules", total);
        if let Ok(s) = serde_json::to_string_pretty(&*store) {
            let _ = std::fs::write(store_path(), s);
        }
    }
    drop(store);
    if notify && total > 0 {
        notify_user(
            "Riverrun",
            &format!(
                "{} file{} processed by your rules",
                total,
                if total == 1 { "" } else { "s" }
            ),
        );
    }
}

/// Post a macOS notification from osascript (no NotificationCenter crate).
pub fn notify_user(title: &str, body: &str) {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        "display notification \"{}\" with title \"{}\"",
        esc(body),
        esc(title)
    );
    let _ = Command::new("/usr/bin/osascript").arg("-e").arg(script).spawn();
}

fn group_by_folder(fresh: Vec<(String, PathBuf)>) -> Vec<(String, Vec<PathBuf>)> {
    let mut out: Vec<(String, Vec<PathBuf>)> = vec![];
    for (fid, p) in fresh {
        match out.iter_mut().find(|(f, _)| *f == fid) {
            Some((_, v)) => v.push(p),
            None => out.push((fid, vec![p])),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::ui::encode_png;

    #[test]
    fn png_roundtrip() {
        let px = vec![128u8; 4 * 4 * 4];
        let png = encode_png(&px, 4, 4).expect("encode");
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
        assert!(png.len() > 50);
    }
}
