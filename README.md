<div align="center">

<img src="assets/icon-1024.png" width="92" height="92" alt="Riverrun icon" />

# Riverrun

**Automatic folder rules for macOS.**<br />
Watch folders, sort new files, and undo changes.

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

Riverrun is a macOS folder watcher written in Rust. Point it at Downloads, Desktop, or an external drive, write rules for incoming files, and matching files get moved, renamed, tagged, zipped, trashed, imported, or passed to a script or Shortcut. Rules run automatically when new files arrive, or on demand with **Run now**.

---

## How it works

- **Rules run in order**: New files enter at the top and are checked against rules from top to bottom. Once a rule moves, renames, or deletes a file, later rules stop. After a tag, copy, or script, later rules still run.
- **Safe defaults**: Files already in a folder when you add it are left alone. Riverrun waits for browser downloads (`.part`, `.crdownload`, etc.) and open writers (`lsof`) to finish, and skips dotfiles and macOS packages (`.app`, `.xcodeproj`, `.photoslibrary`). Moving across drives copies to a hidden temporary file, checks the copy, renames it into place, and only then removes the original.
- **Undoable history**: Moves, renames, Trash moves, tags, color labels, copies, ZIP archives, and uncompresses can be undone from History, including across drives. Permanent deletes and shell scripts cannot be undone, and the app notes that up front.
- **External drives and network shares**: If a destination drive is unplugged or a disk is full, pending files stay queued across restarts (`state.json`). Riverrun retries them on a timer (15 s up to 5 min) and again as soon as a drive is plugged back in. Network folders that do not send FSEvents are checked once a minute.
- **Lives in the menu bar**: Riverrun sleeps between filesystem events. Closing the window hides it while watching keeps running from the menu bar, where you can pause watching (1 hour, until tomorrow, or until resumed), see recent files, undo, or run rules now.
- **Plain JSON config**: Settings, rules, and history live in `~/Library/Application Support/Riverrun/store.json`. Saves write to a temporary file and rename it into place, and the last working copy is kept in `store.bak.json`.

---

## Rule editor and dry run

Each rule combines **all of** (mandatory) and **at least one of** (optional) conditions with a list of actions that run in order. Separating values with a comma or semicolon matches any listed value (or excludes all of them for negative operators).

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/editor-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/editor-light.png" />
    <img src="docs/editor-light.png" alt="Riverrun rule editor" width="880" />
  </picture>
</p>

Before running rules on real files, **Dry run** checks the folder and lists which files match, why they matched, and what would happen without changing anything on disk.

<details>
<summary>See the dry-run view</summary>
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

## Conditions and actions

### Conditions

| Category | Fields | Operators |
| --- | --- | --- |
| **File & path** | `name`, `extension`, `path`, `parent` | `is`, `is not`, `contains`, `does not contain`, `starts with`, `does not start with`, `ends with`, `does not end with`, `matches regex` |
| **Type & size** | `kind` (`image`, `video`, `audio`, `pdf`, `document`, `spreadsheet`, `presentation`, `archive`, `other`), `size` (`KB`/`MB`/`GB`) | `is`, `is not` (plus `greater than`, `less than` for size) |
| **Finder metadata** | `tags`, `color label`, `downloaded from`, `downloaded with`, `where from` | String operators (`is` / `is not` for color labels) |
| **Dates** | `date created`, `date modified`, `date added` | `before`, `after` (`yyyy-MM-dd`), `older than`, `within the last` (e.g. `30 days`) |
| **Text contents** | `contents` (plain text, PDF via PDFKit, `.doc`/`.docx`/`.rtf`/`.odt` via `textutil`, `.xlsx`/`.pptx`) | String operators and regex (up to 100 MB) |

### Actions

| Action | Notes |
| --- | --- |
| **Move / Copy to folder** | Supports date tokens (`{year}`, `{month}`, `{day}`, `{fyear}`, `{fmonth}`, `{fday}`) and conflict handling (`rename`, `skip`, `replace`). Works across volumes. |
| **Rename** | Supports `{name}`, `{extension}`/`{ext}`, `{size}`, `{current_date}`, `{timestamp}`, `{date_created}`, `{date_modified}`, `{year}`/`{month}`/`{day}`, `{fyear}`/`{fmonth}`/`{fday}`, and optional name cleanup (lowercase, dashes, plain ASCII). |
| **Move to Trash / Delete permanently** | Trash moves files to `~/.Trash` and can be undone. Permanent delete asks for confirmation in dry runs and cannot be undone. |
| **Add tag / Remove tag / Set color label** | Writes Finder-compatible binary plists to `com.apple.metadata:_kMDItemUserTags`. |
| **Compress / Uncompress (ZIP)** | Uses macOS `ditto`. Compress can optionally delete the source; uncompress flattens single-folder wrappers. |
| **Run bash script** | Passes the matched file path in `$RIVERRUN_FILE`, adds Homebrew paths to `PATH`, 60 s timeout. |
| **Run Shortcut** | Runs `/usr/bin/shortcuts` with optional matched-file input, 60 s timeout. |
| **Import to library** | Imports into Apple **Music**, **Photos**, or **TV** (optional playlist or album). |
| **Open / Pass file to application** | Launches an app or opens the matched file in it via `/usr/bin/open`. |

Full details on matching, retries, storage, and undo are in **[MECHANICS.md](MECHANICS.md)**.

---

## Install from source

### Requirements

- **macOS 14 (Sonoma) or newer**
- **Rust** ([rustup](https://rustup.rs/)) and Xcode Command Line Tools (`xcode-select --install`)

### Build and install

```sh
git clone https://github.com/jergensturdley/riverrun.git
cd riverrun
cargo build --release
./tools/install.sh
open -a /Applications/Riverrun.app
```

`tools/install.sh` creates `/Applications/Riverrun.app` on first install (or updates an existing bundle, keeping the previous binary as `Riverrun.bak`), copies the icon, marks it as a menu bar app (`LSUIElement`), signs the bundle, and registers it with Launch Services.

> **Keeping macOS folder permissions across rebuilds:**
> By default `install.sh` signs ad hoc (`-`), so macOS asks for Files & Folders access again after each install. Pass a signing identity to keep permissions across rebuilds:
> ```sh
> RIVERRUN_SIGN_ID="Developer ID Application: Your Name" ./tools/install.sh
> ```
> To install into a different path for testing, set `RIVERRUN_APP=/tmp/Riverrun.app`.

---

## Command line

The binary (`/Applications/Riverrun.app/Contents/MacOS/Riverrun` or `target/release/riverrun`) supports:

```sh
riverrun --check                  # validate folders and rules, dry-run read-only, exit 1 on problems
riverrun --background             # start in the menu bar without opening the window
riverrun --screenshot out.png     # render one frame to PNG (read-only; uses demo data if store is empty)
riverrun --version                # print version
riverrun --help                   # print CLI usage
```

Environment variables:

- `RIVERRUN_STORE_DIR`: use a separate directory for `store.json`, `state.json`, and lock files.
- `RIVERRUN_SHOT_VIEW`: `rules` | `editor` | `preview` | `history` | `settings` | `empty` (with `--screenshot`).
- `RIVERRUN_SHOT_THEME`: `light` | `dark` (with `--screenshot`).

---

## Development

```sh
cargo clippy --all-targets -- -D warnings
cargo test
```

Tests run every condition and action on real files and run the real FSEvents watcher (open-writer detection, retries, restarts, and `older than` sweeps). Two tests are ignored by default:

- `action_import_and_open_report_real_errors`: drives the real Music app.
- `moves_and_undo_work_across_volumes`: set `RIVERRUN_OTHER_VOLUME` to a writable folder on a second volume and run `cargo test -- --ignored`.

### Regenerating icons

The app icon, `.icns`, in-app mark, and the three menu bar icons (`watching`, `paused`, `alert`) are generated by `tools/make_icon.py` (needs Python 3, `numpy`, and `iconutil`):

```sh
python3 tools/make_icon.py
```

### Project layout

```text
src/
  main.rs       CLI flags, single-instance lock, store loading, login item, macOS hooks
  model.rs      Data types (folders, rules, conditions, actions, history, settings) and demo data
  engine.rs     Condition matching, actions, validation, dry run, undo, folder walking
  watcher.rs    FSEvents background thread, settling, open-writer checks, retries, state.json
  tray.rs       Menu bar icon and menu
  ui.rs         Window views (sidebar, rules, editor, dry run, history, settings)
  widgets.rs    Light/dark themes, fonts, icons, and controls
tools/
  install.sh    Builds and signs /Applications/Riverrun.app
  make_icon.py  Draws the app icon and menu bar icons
MECHANICS.md    Reference for storage, matching, retries, and undo behavior
```

---

## License

[MIT](LICENSE)
