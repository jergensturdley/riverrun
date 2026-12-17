// Riverrun — folder rules for macOS.

mod engine;
mod model;
mod tray;
mod ui;
mod watcher;
mod widgets;

use engine::shellexpand;
use model::*;
use std::path::{Path, PathBuf};
use ui::App;
use watcher::Core;

fn store_dir() -> PathBuf {
    // RIVERRUN_STORE_DIR: tests and trial runs away from the real configuration
    std::env::var_os("RIVERRUN_STORE_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let home = std::env::var_os("HOME")?;
            Some(PathBuf::from(home).join("Library/Application Support/Riverrun"))
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

fn store_path() -> PathBuf {
    let base = store_dir();
    std::fs::create_dir_all(&base).ok();
    base.join("store.json")
}

/// `--check`: validate the saved configuration and dry-run every folder,
/// without touching the UI or the filesystem. Exit code 1 means something is wrong.
fn check_rules() {
    let (store, warning, _, _) = load_store(true);
    let path = store_dir().join("store.json");
    println!("store   {}", path.display());
    let mut problems = 0usize;
    if let Some(w) = &warning {
        println!("WARNING {}", w);
        problems += 1;
    }
    if store.folders.is_empty() {
        println!("folders none — nothing can run");
        problems += 1;
    }
    for f in store.folders_sorted() {
        let real = PathBuf::from(shellexpand(&f.path));
        let access = std::fs::read_dir(&real);
        let note = match &access {
            Ok(_) => String::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "  <- MISSING".into(),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                "  <- PERMISSION DENIED".into()
            }
            Err(e) => format!("  <- UNREADABLE ({})", e),
        };
        println!(
            "folder  {}  [{}]{}",
            f.path,
            if f.enabled { "on" } else { "off" },
            note
        );
        if access.is_err() {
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
        println!("watching PAUSED — rules only run with Run now");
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
    store_dir().join("store.bak.json")
}

/// Returns the store, a warning for the user, whether saving over the file is safe,
/// and whether `store.json` was cleanly loaded from disk.
fn load_store(read_only: bool) -> (Store, Option<String>, bool, bool) {
    let p = store_dir().join("store.json");
    let backup = backup_path();
    let bytes = match std::fs::read(&p) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return (Store::default(), None, !read_only, false);
        }
        Err(e) => {
            let why = format!("Could not open store.json ({}). Changes won't be saved.", e);
            return (Store::default(), Some(why), false, false);
        }
    };
    let error = match serde_json::from_slice::<Store>(&bytes) {
        Ok(store) => return (store, None, !read_only, true),
        Err(e) => e,
    };
    // keep the unreadable file instead of overwriting the user's rules
    let bad = p.with_extension("unreadable.json");
    let kept = if read_only { false } else { std::fs::copy(&p, &bad).is_ok() };
    let restored = std::fs::read(&backup)
        .ok()
        .and_then(|b| serde_json::from_slice::<Store>(&b).ok());
    let what = if restored.is_some() {
        "Restored the last good copy."
    } else {
        "Starting empty."
    };
    let warning = if read_only {
        format!("Could not read store.json ({}). {}", error, what)
    } else {
        format!("Could not read store.json ({}). {} Original: {}", error, what, bad.display())
    };
    (restored.unwrap_or_default(), Some(warning), kept, false)
}

/// Make this the only running copy: two would process every file twice. Returns None after
/// asking the copy that is already running to show its window.
fn claim_instance() -> Option<(std::fs::File, Option<std::os::unix::net::UnixListener>)> {
    use std::os::unix::net::{UnixListener, UnixStream};
    let dir = store_dir();
    let _ = std::fs::create_dir_all(&dir);
    // relative, because a socket path is limited to 104 bytes
    if let Err(e) = std::env::set_current_dir(&dir) {
        eprintln!("cannot enter {}: {}", dir.display(), e);
        return std::fs::File::open("/dev/null").ok().map(|f| (f, None));
    }
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open("lock");
    let claimed = match lock {
        Ok(f) => match f.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => None,
            Ok(()) => {
                let _ = std::fs::remove_file("show.sock");
                Some((f, UnixListener::bind("show.sock").ok()))
            }
            Err(e) => {
                eprintln!("could not lock {}/lock: {}", dir.display(), e);
                Some((f, None))
            }
        },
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

fn print_help() {
    println!(
        concat!(
            "Riverrun {} (automatic folder rules for macOS)\n\n",
            "USAGE:\n",
            "  riverrun [OPTIONS]\n\n",
            "OPTIONS:\n",
            "  --background            Start in the menu bar without opening the window\n",
            "  --check                 Validate folders and rules, dry-run, and exit\n",
            "  --screenshot <PATH>     Render one frame to a PNG file and exit\n",
            "  -V, --version           Print version\n",
            "  -h, --help              Print this help\n\n",
            "ENVIRONMENT:\n",
            "  RIVERRUN_STORE_DIR      Use a custom directory for store.json and state.json\n",
            "  RIVERRUN_SHOT_VIEW      Screenshot view: rules | editor | preview | history | settings | empty\n",
            "  RIVERRUN_SHOT_THEME     Screenshot theme: light | dark"
        ),
        env!("CARGO_PKG_VERSION")
    );
}

fn main() {
    let mut screenshot: Option<String> = None;
    let mut background = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--screenshot" => match args.next() {
                Some(p) if !p.is_empty() => screenshot = Some(p),
                _ => {
                    eprintln!("--screenshot requires an output PNG path");
                    std::process::exit(2);
                }
            },
            "--background" => background = true,
            "--check" => {
                check_rules();
                return;
            }
            "-h" | "--help" => {
                print_help();
                return;
            }
            "-V" | "--version" => {
                println!("riverrun {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            _ => {}
        }
    }

    let instance = if screenshot.is_none() {
        match claim_instance() {
            Some(i) => Some(i),
            None => return,
        }
    } else {
        None
    };

    let (mut store, store_warning, writable, loaded_clean) = load_store(screenshot.is_some());
    let loaded_snapshot = loaded_clean.then(|| store.clone());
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
    if let Some(snap) = &loaded_snapshot {
        core.mark_saved(snap);
    }
    if screenshot.is_none() {
        // not for --screenshot: NSStatusBar setup can stall headless launches
        tray::install(&core);
        watcher::start(core.clone(), rx);
    }
    if let Some((lock, listener)) = instance {
        std::mem::forget(lock); // held until the process ends
        if let Some(listener) = listener {
            let core = core.clone();
            std::thread::spawn(move || {
                for _ in listener.incoming().flatten() {
                    core.ask_for_window();
                }
            });
        }
    }

    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([980.0, 620.0])
            // the real title bar, see-through, with our content running underneath it
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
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
    let start_hidden = background;
    eframe::run_native(
        "Riverrun",
        opts,
        Box::new(move |cc| {
            widgets::setup(&cc.egui_ctx);
            let _ = core_for_app.ctx.set(cc.egui_ctx.clone());
            // native scale only: let macOS decide (1x on standard displays, 2x on Retina)
            Ok(Box::new(App::with_core_and_capture(
                core_for_app,
                capture,
                start_hidden,
            )))
        }),
    )
    .expect("failed to start");
}

/// Opening the app again from Finder, Spotlight or the Dock doesn't start a second copy: macOS
/// sends the running one a "reopen" event, which winit ignores. Bring up the window for it.
#[cfg(target_os = "macos")]
pub fn on_reopen(core: std::sync::Arc<Core>) {
    use std::ffi::c_void;
    type Handler = extern "C" fn(*const c_void, *mut c_void, *const c_void) -> i16;
    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn AEInstallEventHandler(class: u32, id: u32, f: Handler, data: *const c_void, system: u8) -> i16;
    }
    extern "C" fn reopen(_event: *const c_void, _reply: *mut c_void, core: *const c_void) -> i16 {
        // the handler stays for the life of the process, and so does its Arc
        unsafe { &*(core as *const Core) }.ask_for_window();
        0
    }
    let data = std::sync::Arc::into_raw(core) as *const c_void;
    unsafe { AEInstallEventHandler(u32::from_be_bytes(*b"aevt"), u32::from_be_bytes(*b"rapp"), reopen, data, 0) };
}

#[cfg(not(target_os = "macos"))]
pub fn on_reopen(_core: std::sync::Arc<Core>) {}

/// NSApp.setActivationPolicy: .regular (0) shows the Dock icon, .accessory (1)
/// hides it — same mapping as the original's applyDockIconPreference
/// Flip LSUIElement at runtime.
#[cfg(target_os = "macos")]
pub fn set_dock_icon_visible(visible: bool) {
    use std::ffi::{c_char, c_void};
    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
    }
    type MsgSend0 = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
    type MsgSendPolicy = unsafe extern "C" fn(*mut c_void, *mut c_void, isize) -> bool;
    unsafe {
        let nsapp_class = objc_getClass(c"NSApplication".as_ptr());
        if nsapp_class.is_null() {
            return;
        }
        let shared = sel_registerName(c"sharedApplication".as_ptr());
        let set_policy = sel_registerName(c"setActivationPolicy:".as_ptr());
        let ptr = objc_msg_send_ptr();
        let msg0: MsgSend0 = std::mem::transmute(ptr);
        let msg_policy: MsgSendPolicy = std::mem::transmute(ptr);
        let app = msg0(nsapp_class, shared);
        if app.is_null() {
            return;
        }
        let policy: isize = if visible { 0 } else { 1 };
        let _ = msg_policy(app, set_policy, policy);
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
