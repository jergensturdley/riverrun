// The menu bar item. Its menu is built at the moment it is opened, so it is always current
// and costs nothing in between. Everything here runs on the main thread.

use crate::engine;
use crate::model::*;
use crate::watcher::{Core, LockExt};
use std::cell::RefCell;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tray_icon::menu::{IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// Files shown under "Recent".
const RECENT: usize = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Look {
    Watching,
    Paused,
    Alert,
}

struct Tray {
    icon: TrayIcon,
    shown: (Look, String),
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// One line of the menu. Plain data, so the contents can be tested without a menu bar.
#[derive(Debug, PartialEq)]
enum Row {
    /// can't be clicked
    Text(String),
    Item(String, String),
    Sub(String, Vec<Row>),
    Line,
}

fn item(id: impl Into<String>, text: impl Into<String>) -> Row {
    Row::Item(id.into(), text.into())
}

/// A menu bar glyph drawn by tools/make_icon.py: alpha only, macOS picks the colour.
fn glyph(look: Look) -> Option<Icon> {
    let alpha: &[u8] = match look {
        Look::Watching => include_bytes!("../assets/tray-watching.a8"),
        Look::Paused => include_bytes!("../assets/tray-paused.a8"),
        Look::Alert => include_bytes!("../assets/tray-alert.a8"),
    };
    Icon::from_rgba(alpha.iter().flat_map(|a| [0, 0, 0, *a]).collect(), 44, 44).ok()
}

pub fn install(core: &Arc<Core>) {
    let shown = look(core);
    let mut builder = TrayIconBuilder::new()
        .with_autosave_name("Riverrun")
        .with_tooltip(&shown.1)
        .with_menu(Box::new(build(core)));
    if let Some(icon) = glyph(shown.0) {
        builder = builder.with_icon_templated(icon);
    }
    match builder.build() {
        Ok(icon) => TRAY.set(Some(Tray { icon, shown })),
        Err(e) => return eprintln!("status-bar item unavailable: {}", e),
    }
    let core = core.clone();
    // sent on the main thread right before the menu opens
    TrayIconEvent::set_event_handler(Some(move |ev| {
        if let TrayIconEvent::Click { button_state: MouseButtonState::Down, .. } = ev {
            TRAY.with_borrow(|t| {
                if let Some(t) = t {
                    t.icon.set_menu(Some(Box::new(build(&core))));
                }
            });
        }
    }));
}

/// Match the glyph and tooltip to what is going on. Does nothing when nothing changed.
pub fn refresh(core: &Core) {
    TRAY.with_borrow_mut(|t| {
        let Some(t) = t else { return };
        let now = look(core);
        if now != t.shown {
            if now.0 != t.shown.0 {
                let _ = t.icon.set_icon_templated(glyph(now.0));
            }
            let _ = t.icon.set_tooltip(Some(&now.1));
            t.shown = now;
        }
    });
}

fn look(core: &Core) -> (Look, String) {
    let paused = core.store.lk().settings.watching_paused;
    let trouble = trouble(core);
    let look = match () {
        _ if paused => Look::Paused,
        _ if !trouble.is_empty() => Look::Alert,
        _ => Look::Watching,
    };
    let lines = std::iter::once(status_line(core)).chain(trouble.into_iter().map(|(_, t)| t));
    (look, lines.collect::<Vec<_>>().join("\n"))
}

pub fn status_line(core: &Core) -> String {
    let store = core.store.lk();
    if store.settings.watching_paused {
        return match store.settings.paused_until {
            0 => "Paused".into(),
            t => format!("Paused until {}", engine::friendly_time(t, now_secs())),
        };
    }
    let on: Vec<&Folder> = store.folders.iter().filter(|f| f.enabled).collect();
    match on.as_slice() {
        [] => "No folders to watch".into(),
        [f] => format!("Watching {}", f.name()),
        _ => format!("Watching {} folders", on.len()),
    }
}

/// What needs the user, as (menu id, text).
fn trouble(core: &Core) -> Vec<(String, String)> {
    let problems = core.problems.lk().clone();
    let mut out: Vec<(String, String)> = {
        let store = core.store.lk();
        let name = |id: &str| store.folders.iter().find(|f| f.id == id).map(|f| f.name());
        problems
            .iter()
            .filter_map(|(id, why)| Some((format!("folder:{id}"), format!("{}: {}", name(id)?, why))))
            .collect()
    };
    let files = |n: usize| format!("{} file{}", n, if n == 1 { "" } else { "s" });
    let waiting = core.waiting.load(Ordering::SeqCst);
    if waiting > 0 {
        out.push(("failed".into(), format!("{} waiting to retry", files(waiting))));
    }
    let failed = core.failures.load(Ordering::SeqCst);
    if failed > 0 {
        out.push(("failed".into(), format!("{} failed", files(failed))));
    }
    out
}

/// The middle of a long name matters least: the extension should stay visible.
pub fn short(s: &str, max: usize) -> String {
    let c: Vec<char> = s.chars().collect();
    if c.len() <= max {
        return s.into();
    }
    let tail = max / 3;
    let head = max - tail - 1;
    c[..head].iter().chain(&['\u{2026}']).chain(&c[c.len() - tail..]).collect()
}

fn rows(core: &Core) -> Vec<Row> {
    let mut rows = vec![Row::Text(status_line(core))];
    for (id, text) in trouble(core) {
        rows.push(item(id, format!("\u{26a0} {}", short(&text, 64))));
    }
    if core.busy.load(Ordering::SeqCst) {
        rows.push(Row::Text("Running rules now\u{2026}".into()));
    }

    let store = core.store.lk();
    let recent: Vec<&HistoryEntry> = store.history.iter().rev().take(RECENT).collect();
    if !recent.is_empty() {
        rows.extend([Row::Line, Row::Text("Recent".into())]);
    }
    for h in recent {
        let file = engine::file_name(&h.original_path);
        let what = match h.status.as_str() {
            "failed" => format!("Failed: {}", h.message.as_deref().unwrap_or("unknown reason")),
            "undone" => "Undone".into(),
            _ => h.message.clone().unwrap_or_else(|| h.action_kind.clone()),
        };
        let when = engine::friendly_time(h.created_at, now_secs());
        let mut sub = vec![
            Row::Text(short(&what, 64)),
            Row::Text(format!("{}, {}", h.rule_name, when)),
            Row::Line,
            item(format!("reveal:{}", h.id), "Show in Finder"),
        ];
        if h.can_undo() {
            sub.push(item(format!("undo:{}", h.id), "Undo"));
        }
        let mark = if h.status == "failed" { "\u{26a0} " } else { "" };
        rows.push(Row::Sub(format!("{}{}", mark, short(&file, 40)), sub));
    }

    rows.push(Row::Line);
    if store.settings.watching_paused {
        rows.push(item("resume", "Resume watching"));
    } else {
        rows.push(Row::Sub(
            "Pause watching".into(),
            vec![
                item("pause:hour", "For 1 hour"),
                item("pause:day", "Until tomorrow"),
                item("pause:", "Until I resume"),
            ],
        ));
    }
    let folders = store.folders_sorted();
    if !folders.is_empty() {
        let each = |verb: &'static str| folders.iter().map(move |f| item(format!("{}:{}", verb, f.id), f.name()));
        let mut run = vec![item("run:", "All folders"), Row::Line];
        run.extend(each("run"));
        rows.push(Row::Sub("Run rules now".into(), run));
        rows.push(Row::Sub("Show folder in Finder".into(), each("open").collect()));
    }
    rows.extend([
        Row::Line,
        item("show", "Open Riverrun"),
        item("settings", "Settings\u{2026}"),
        Row::Line,
        item("quit", "Quit Riverrun"),
    ]);
    rows
}

fn build(core: &Core) -> Menu {
    let menu = Menu::new();
    fill(&|i| menu.append(i), &rows(core));
    menu
}

fn fill(add: &dyn Fn(&dyn IsMenuItem) -> tray_icon::menu::Result<()>, rows: &[Row]) {
    // a single & would be taken for a keyboard mnemonic and vanish
    let esc = |s: &str| s.replace('&', "&&");
    for row in rows {
        let added = match row {
            Row::Text(t) => add(&MenuItem::new(esc(t), false, None)),
            Row::Item(id, t) => add(&MenuItem::with_id(id, esc(t), true, None)),
            Row::Line => add(&PredefinedMenuItem::separator()),
            Row::Sub(t, inner) => {
                let sub = Submenu::new(esc(t), true);
                fill(&|i| sub.append(i), inner);
                add(&sub)
            }
        };
        if let Err(e) = added {
            eprintln!("menu: {}", e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: &str, path: &str) -> Folder {
        Folder { id: id.into(), path: path.into(), enabled: true, ..Default::default() }
    }

    #[test]
    fn menu_follows_the_state() {
        let mut store = Store {
            folders: vec![folder("a", "/x/Downloads"), folder("b", "/x/R&D")],
            ..Default::default()
        };
        for (id, status, undo) in [("h1", "applied", true), ("h2", "failed", false)] {
            store.history.push(HistoryEntry {
                id: id.into(),
                original_path: format!("/x/Downloads/{id}.pdf"),
                status: status.into(),
                reversible: undo,
                created_at: now_secs(),
                ..Default::default()
            });
        }
        let c = Core::new(store, String::new(), false).0;
        assert_eq!(look(&c), (Look::Watching, "Watching 2 folders".into()));
        // newest first, and only what can be undone offers it
        let all = rows(&c);
        let files: Vec<(&str, bool)> = all
            .iter()
            .filter_map(|r| match r {
                Row::Sub(t, inner) if t.contains(".pdf") => {
                    Some((t.as_str(), inner.contains(&item("undo:h1", "Undo"))))
                }
                _ => None,
            })
            .collect();
        assert_eq!(files, [("\u{26a0} h2.pdf", false), ("h1.pdf", true)]);
        assert!(all.contains(&Row::Sub(
            "Show folder in Finder".into(),
            vec![item("open:a", "Downloads"), item("open:b", "R&D")]
        )));

        c.problems.lk().insert("b".into(), "Drive isn't connected".into());
        c.waiting.store(1, Ordering::SeqCst);
        assert_eq!(look(&c).0, Look::Alert);
        assert!(rows(&c).contains(&item("folder:b", "\u{26a0} R&D: Drive isn't connected")));
        assert!(rows(&c).contains(&item("failed", "\u{26a0} 1 file waiting to retry")));

        c.store.lk().settings.pause(0);
        assert_eq!(look(&c).0, Look::Paused);
        assert!(rows(&c).contains(&item("resume", "Resume watching")));
    }

    #[test]
    fn long_names_keep_their_extension() {
        let s = short("a-very-long-download-name-from-some-website-2026.pdf", 40);
        assert_eq!(s.chars().count(), 40);
        assert!(s.ends_with("2026.pdf"));
    }
}
