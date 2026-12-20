# Rules

How rules run, the rule editor and dry run, and every condition and action.

## How it works

- **Rules run in order**: New files enter at the top and are checked against rules from top to bottom. Once a rule moves, renames, or deletes a file, later rules stop. After a tag, copy, or script, later rules still run.
- **Safe defaults**: Files already in a folder when you add it are left alone. Riverrun waits for browser downloads (`.part`, `.crdownload`, etc.) and open writers (`lsof`) to finish, and skips dotfiles and macOS packages (`.app`, `.xcodeproj`, `.photoslibrary`). Moving across drives copies to a hidden temporary file, checks the copy, renames it into place, and only then removes the original.
- **Undoable history**: Moves, renames, Trash moves, tags, color labels, copies, ZIP archives, and uncompresses can be undone from History, including across drives. Permanent deletes and shell scripts cannot be undone, and the app notes that up front.
- **External drives and network shares**: If a destination drive is unplugged or a disk is full, pending files stay queued across restarts (`state.json`). Riverrun retries them on a timer (15 s up to 5 min) and again as soon as a drive is plugged back in. Network folders that do not send FSEvents are checked once a minute.
- **Lives in the menu bar**: Riverrun sleeps between filesystem events. Closing the window hides it while watching keeps running from the menu bar, where you can pause watching (1 hour, until tomorrow, or until resumed), see recent files, undo, or run rules now.
- **Plain JSON config**: Settings, rules, and history live in `~/Library/Application Support/Riverrun/store.json`. Saves write to a temporary file and rename it into place, and the last working copy is kept in `store.bak.json`.

## Rule editor and dry run

Each rule combines **all of** (mandatory) and **at least one of** (optional) conditions with a list of actions that run in order. Separating values with a comma or semicolon matches any listed value (or excludes all of them for negative operators).

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="img/editor-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="img/editor-light.png" />
    <img src="img/editor-light.png" alt="Riverrun rule editor" width="880" />
  </picture>
</p>

Before running rules on real files, **Dry run** checks the folder and lists which files match, why they matched, and what would happen without changing anything on disk.

<details>
<summary>See the dry-run view</summary>
<br />
<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="img/preview-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="img/preview-light.png" />
    <img src="img/preview-light.png" alt="Riverrun dry run preview" width="880" />
  </picture>
</p>
</details>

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

Full details on matching, retries, storage, and undo are in [mechanics.md](mechanics.md).
