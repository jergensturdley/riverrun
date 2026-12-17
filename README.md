<div align="center">

<img src="assets/icon-1024.png" width="92" height="92" alt="Riverrun icon" />

# Riverrun

**Automatic folder rules for macOS.**<br />
Watch folders, sort files as they land, and undo anything.

[![CI](https://github.com/jergensturdley/riverrun/actions/workflows/ci.yml/badge.svg)](https://github.com/jergensturdley/riverrun/actions/workflows/ci.yml)
![macOS 14+](https://img.shields.io/badge/macOS-14%2B-0F6A53?style=flat)
![Rust](https://img.shields.io/badge/Rust-2021-0F6A53?style=flat)
[![License: MIT](https://img.shields.io/badge/License-MIT-0F6A53?style=flat)](LICENSE)

</div>

<br />

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/rules-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/rules-light.png" />
    <img src="docs/rules-light.png" alt="Riverrun rules view showing watched folders and rules flowing top to bottom" width="900" />
  </picture>
</p>

Riverrun is a lightweight, native macOS folder watcher written in Rust. Point it at Downloads, Desktop, or an external drive, write rules in plain terms, and matching files are moved, renamed, tagged, zipped, trashed, imported, or passed to a script or Shortcut — automatically when new files arrive, or on demand with **Run now**.

---

## Highlights

- **Stream-order rules** — New files enter at the top and meet rules in priority order. Rules that move, rename, or delete a file branch off the stream; rules that tag, copy, or run a script let the file continue down.
- **Safe by default** — Existing files in a newly watched folder are never touched automatically. Riverrun waits for downloads (`.part`, `.crdownload`, etc.) and open file handles (`lsof`) to finish before acting, skips dotfiles and macOS packages (`.app`, `.xcodeproj`, `.photoslibrary`), and performs cross-volume moves by copying to a hidden partial file, verifying size and mtime, renaming atomically, and only then removing the source.
- **Reversible** — Every applied rule records an undo entry in History. Moves, renames, Trash moves, tags, colour labels, copies, archives, and extractions can be undone in one click — even across drives. Only permanent deletes and shell scripts cannot be undone, and the UI says so up front.
- **Built for real external drives & network shares** — If a destination drive is unplugged or a disk is full, files stay queued (persisted across restarts in `state.json`), retry with exponential backoff, and retry immediately when a volume is mounted. Network volumes that don't emit FSEvents are polled on the heartbeat.
- **Menu bar native, near-zero idle cost** — Sleeps until FSEvents reports a change. Closing the window hides it while watching continues from the menu bar, where you can pause watching (for 1 hour, until tomorrow, or indefinitely), inspect recent activity, undo, or trigger runs.
- **Atomic, recoverable config** — Everything lives in a single readable JSON file (`~/Library/Application Support/Riverrun/store.json`) written atomically with an automatic last-known-good backup (`store.bak.json`).

---

## Rule editor & dry run

Rules combine **all of** (mandatory) and **at least one of** (optional) conditions with ordered action pipelines. Comma- or semicolon-separated values match any listed alternative (and exclude every listed value for negative operators).

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/editor-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/editor-light.png" />
    <img src="docs/editor-light.png" alt="Riverrun rule editor" width="880" />
  </picture>
</p>

Before touching real files, **Dry run** evaluates every enabled rule against the folder and shows which conditions matched, which actions would run, and which files would be skipped.

<details>
<summary>See the dry-run preview</summary>
<br />
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/preview-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/preview-light.png" />
    <img src="docs/preview-light.png" alt="Riverrun dry run preview" width="880" />
  </picture>
</p>
</details>

---

## What rules can match and do

### Conditions

| Category | Fields | Operators |
| --- | --- | --- |
| **File & path** | `name`, `extension`, `path`, `parent` | `is`, `is not`, `contains`, `does not contain`, `starts with`, `does not start with`, `ends with`, `does not end with`, `matches regex` |
| **Type & size** | `kind` (`image`, `video`, `audio`, `pdf`, `document`, `spreadsheet`, `presentation`, `archive`, `other`), `size` (`KB`/`MB`/`GB`) | `is`, `is not` (plus `greater than`, `less than` for size) |
| **Finder metadata** | `tags`, `color label`, `downloaded from`, `downloaded with`, `where from` | String operators (`is` / `is not` for colour labels) |
| **Dates** | `date created`, `date modified`, `date added` | `before`, `after` (`yyyy-MM-dd`), `older than`, `within the last` (e.g. `30 days`) |
| **Text contents** | `contents` (plain text, PDF via PDFKit, `.doc`/`.docx`/`.rtf`/`.odt` via `textutil`, `.xlsx`/`.pptx`) | String operators & regex (up to 100 MB) |

### Actions

| Action | Notes |
| --- | --- |
| **Move / Copy to folder** | Supports date tokens (`{year}`, `{month}`, `{day}`, `{fyear}`, `{fmonth}`, `{fday}`) and conflict modes (`rename`, `skip`, `replace`). Cross-volume safe. |
| **Rename** | Supports `{name}`, `{extension}`/`{ext}`, `{size}`, `{current_date}`, `{timestamp}`, `{date_created}`, `{date_modified}`, `{year}`/`{month}`/`{day}`, `{fyear}`/`{fmonth}`/`{fday}`, and optional kebab-case Latin-ASCII slugging. |
| **Move to Trash / Delete permanently** | Trash moves to `~/.Trash` (undoable); permanent delete requires confirmation in dry runs and cannot be undone. |
| **Add tag / Remove tag / Set color label** | Writes binary plists to `com.apple.metadata:_kMDItemUserTags` so tags appear immediately in Finder. |
| **Compress / Uncompress (ZIP)** | Uses macOS `ditto`; optional delete-source on compress, automatic single-folder flattening on uncompress. |
| **Run bash script** | Receives matched path in `$RIVERRUN_FILE`, includes Homebrew on `PATH`, 60 s timeout. |
| **Run Shortcut** | Runs `/usr/bin/shortcuts` with optional matched-file input, 60 s timeout. |
| **Import to library** | Imports into Apple **Music**, **Photos**, or **TV** (optional playlist/album). |
| **Open / Pass file to application** | Launches an app or hands it the matched file via `/usr/bin/open`. |

For the exact rules of evaluation, locking, retry backoff, and undo semantics, see **[MECHANICS.md](MECHANICS.md)**.

---

## Install from source

### Requirements

- **macOS 14 (Sonoma) or newer**
- **Rust toolchain** ([rustup](https://rustup.rs/)) and Xcode Command Line Tools (`xcode-select --install`)

### Build & install

```sh
git clone https://github.com/jergensturdley/riverrun.git
cd riverrun
cargo build --release
./tools/install.sh
open -a /Applications/Riverrun.app
```

`tools/install.sh` creates `/Applications/Riverrun.app` on first install (or updates an existing bundle while backing up the prior binary to `Riverrun.bak`), bundles the icon, sets `LSUIElement`, signs the app, and re-registers it with Launch Services.

> **Tip — keep macOS folder permissions across rebuilds:**
> By default `install.sh` signs ad hoc (`-`), which causes macOS to ask for Files & Folders access again after each rebuild. Pass a stable signing certificate to preserve permissions across updates:
> ```sh
> RIVERRUN_SIGN_ID="Developer ID Application: Your Name" ./tools/install.sh
> ```
> You can also test-install to another location with `RIVERRUN_APP=/tmp/Riverrun.app ./tools/install.sh`.

---

## Command line & diagnostics

The binary inside the bundle (`/Applications/Riverrun.app/Contents/MacOS/Riverrun`) or `target/release/riverrun` supports a few flags for automation and troubleshooting:

```sh
riverrun --check                  # validate folders & rules, dry-run read-only, exit 1 on problems
riverrun --background             # start in the menu bar without opening a window
riverrun --screenshot out.png     # render one frame to PNG (read-only; uses demo data if store is empty)
riverrun --version                # print version
riverrun --help                   # print CLI usage
```

Environment variables:

- `RIVERRUN_STORE_DIR` — point `store.json`, `state.json`, and locks at a separate directory for isolated trials or tests.
- `RIVERRUN_SHOT_VIEW` — `rules` | `editor` | `preview` | `history` | `settings` | `empty` (with `--screenshot`).
- `RIVERRUN_SHOT_THEME` — `light` | `dark` (with `--screenshot`).

---

## Development

```sh
cargo clippy --all-targets -- -D warnings
cargo test
```

Tests exercise every condition and action against real files and run the real FSEvents watcher end to end (including open-writer detection, retries, restarts, and `older than` sweeps). Two tests are ignored by default:

- `action_import_and_open_report_real_errors` — drives the real Music app.
- `moves_and_undo_work_across_volumes` — set `RIVERRUN_OTHER_VOLUME` to a writable folder on a second volume and run with `cargo test -- --ignored`.

### Regenerating icons and menu bar glyphs

All artwork — app icon, `.icns`, in-app mark, and the three menu bar template glyphs (`watching`, `paused`, `alert`) — is generated from signed distance fields in `tools/make_icon.py` (requires Python 3 + `numpy` and macOS `iconutil`):

```sh
python3 tools/make_icon.py
```

### Project layout

```text
src/
  main.rs       CLI flags, single-instance lock & socket, store loading, login item, macOS hooks
  model.rs      Data model (folders, rules, conditions, actions, history, settings) and demo store
  engine.rs     Condition evaluation, action execution, validation, dry run, undo, scope walker
  watcher.rs    FSEvents background thread, settling, open-writer check, retry queue, state.json
  tray.rs       Dynamic macOS menu bar item and glyph state
  ui.rs         eframe/egui views (sidebar, stream rules list, editor, dry run, history, settings)
  widgets.rs    Light/dark WCAG AA palettes, typography, drawn icons, and reusable controls
tools/
  install.sh    Build-to-.app installer and codesigner
  make_icon.py  SDF renderer for app icon and menu bar template glyphs
MECHANICS.md    Detailed specification of storage, matching, lifecycle, and guarantees
```

---

## License

[MIT](LICENSE)

