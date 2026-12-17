// Riverrun — folder rules for macOS.

mod engine;
mod model;
mod ui;
mod watcher;

use engine::shellexpand;
use model::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use ui::App;
use watcher::Core;

fn store_path() -> PathBuf {
    // RIVERRUN_STORE_DIR: tests and trial runs away from the real configuration
    let base = std::env::var_os("RIVERRUN_STORE_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let home = std::env::var_os("HOME")?;
            Some(PathBuf::from(home).join("Library/Application Support/Riverrun"))
        })
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&base).ok();
    base.join("store.json")
}

/// `--check`: validate the saved configuration and dry-run every folder,
/// without touching the UI or the filesystem. Exit code 1 means something is wrong.
fn check_rules() {
    let (store, warning, _) = load_store();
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
            for a in &r.actions {
                let dest = a.params.get("destination").map(|d| shellexpand(d)).unwrap_or_default();
                if let Some(drive) = engine::missing_drive(Path::new(&dest)) {
                    println!("        ! drive \u{201c}{}\u{201d} isn't connected", drive);
                    problems += 1;
                }
            }
        }
    }
    if store.settings.watching_paused {
        println!("watching PAUSED — rules only run with Run Now");
    }
    if let Some(exe) = login_item_exe() {
        let expected = installed_exe();
        if exe != expected {
            println!("login item starts {}\n      expected  {}", exe, expected);
            problems += 1;
        }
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

/// Copy of the store as of the last launch that could read it.
fn backup_path() -> PathBuf {
    store_path().with_extension("bak.json")
}

/// Returns the store, a warning for the user, and whether saving over the file is safe.
fn load_store() -> (Store, Option<String>, bool) {
    let p = store_path();
    let backup = backup_path();
    let bytes = match std::fs::read(&p) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return (Store::default(), None, true);
        }
        Err(e) => {
            let why = format!("Could not open store.json ({}). Changes won't be saved.", e);
            return (Store::default(), Some(why), false);
        }
    };
    let error = match serde_json::from_slice::<Store>(&bytes) {
        Ok(store) => return (store, None, true),
        Err(e) => e,
    };
    // keep the unreadable file instead of overwriting the user's rules
    let bad = p.with_extension("unreadable.json");
    let kept = std::fs::copy(&p, &bad).is_ok();
    let restored = std::fs::read(&backup)
        .ok()
        .and_then(|b| serde_json::from_slice::<Store>(&b).ok());
    let what = if restored.is_some() {
        "Restored the last good copy."
    } else {
        "Starting empty."
    };
    let warning = format!("Could not read store.json ({}). {} Original: {}", error, what, bad.display());
    (restored.unwrap_or_default(), Some(warning), kept)
}

/// Make this the only running copy: two would process every file twice. Returns None after
/// asking the copy that is already running to show its window.
fn claim_instance() -> Option<(std::fs::File, Option<std::os::unix::net::UnixListener>)> {
    use std::os::unix::net::{UnixListener, UnixStream};
    let dir = store_path().with_file_name("");
    // relative, because a socket path is limited to 104 bytes
    let _ = std::env::set_current_dir(&dir);
    let lock = std::fs::File::create("lock");
    let claimed = match lock {
        Ok(f) if matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)) => None,
        Ok(f) => {
            let _ = std::fs::remove_file("show.sock");
            Some((f, UnixListener::bind("show.sock").ok()))
        }
        Err(e) => {
            eprintln!("no lock file in {}: {}", dir.display(), e);
            std::fs::File::open("/dev/null").ok().map(|f| (f, None))
        }
    };
    if claimed.is_none() {
        let _ = UnixStream::connect("show.sock");
    }
    let _ = std::env::set_current_dir("/");
    claimed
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
    let instance = if screenshot.is_none() {
        match claim_instance() {
            Some(i) => Some(i),
            None => return,
        }
    } else {
        None
    };
    let menu_ids = if screenshot.is_none() { build_tray() } else { None };

    let (mut store, store_warning, writable) = load_store();
    if screenshot.is_some() && store.folders.is_empty() {
        // populated preview state so the window shows the real UI; not persisted
        store = demo_store();
    }
    store.prune_history(now_secs());
    // the plist is the truth: the user may have removed it outside the app
    store.settings.launch_at_login = login_item_path().is_some_and(|p| p.exists());
    if screenshot.is_none() {
        repair_login_item();
        if store_warning.is_none() {
            if let Ok(bytes) = std::fs::read(store_path()) {
                let _ = watcher::write_atomic(&backup_path(), &bytes);
            }
        }
    }

    let (core, rx) = Core::new(store, store_warning.unwrap_or_default(), writable);
    if screenshot.is_none() {
        watcher::start(core.clone(), rx);
    }
    if let Some((lock, listener)) = instance {
        std::mem::forget(lock); // held until the process ends
        if let Some(listener) = listener {
            let core = core.clone();
            std::thread::spawn(move || {
                for _ in listener.incoming().flatten() {
                    core.show_window.store(true, Ordering::SeqCst);
                    core.repaint();
                }
            });
        }
    }

    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([980.0, 620.0])
            .with_decorations(false)
            .with_position([0.0, 0.0]),
        // egui antialiases shapes itself; MSAA only cost ~100 MB of framebuffer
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
            let _ = core_for_app.ctx.set(cc.egui_ctx.clone());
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

fn login_item_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/LaunchAgents/com.riverrun.launcher.plist"))
}

/// The binary the login item should start: the installed app, so a development build never
/// ends up there by accident.
fn installed_exe() -> String {
    let exe = std::env::current_exe().unwrap_or_default();
    let installed = Path::new("/Applications/Riverrun.app/Contents/MacOS/Riverrun");
    let exe = if !is_bundled(&exe) && installed.exists() { installed } else { &exe };
    exe.to_string_lossy().into_owned()
}

fn is_bundled(exe: &Path) -> bool {
    exe.to_string_lossy().contains(".app/Contents/MacOS/")
}

fn login_item_exe() -> Option<String> {
    let body = std::fs::read_to_string(login_item_path()?).ok()?;
    let args = body.split("<key>ProgramArguments</key>").nth(1)?;
    let exe = args.split("<string>").nth(1)?.split("</string>").next()?;
    Some(exe.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))
}

fn login_item_body(exe: &str) -> String {
    let exe = exe.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    // KeepAlive: start again after a crash, but not after Quit
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.riverrun.launcher</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>--background</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
</dict>
</plist>
"#
    )
}

/// The installed app fixes a login item that points at another binary (one that was moved,
/// deleted, or a build folder).
fn repair_login_item() {
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(plist) = login_item_path().filter(|p| p.exists()) else { return };
    let body = login_item_body(&installed_exe());
    if is_bundled(&exe) && std::fs::read_to_string(&plist).ok().as_ref() != Some(&body) {
        let _ = watcher::write_atomic(&plist, body.as_bytes());
    }
}

/// Install or remove a LaunchAgent so the app starts at login (background mode).
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    let plist = login_item_path().ok_or("no home folder")?;
    if enabled {
        let dir = plist.parent().ok_or("no LaunchAgents folder")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let body = login_item_body(&installed_exe());
        watcher::write_atomic(&plist, body.as_bytes()).map_err(|e| e.to_string())?;
    } else if plist.exists() {
        std::fs::remove_file(&plist).map_err(|e| e.to_string())?;
    }
    Ok(())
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
