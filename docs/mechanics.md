# Riverrun mechanics

How Riverrun stores rules and what every condition and action does. Everything below is
checked against the running build; the notes at the end record what was proven by test
rather than assumed.

## What Riverrun is

A macOS folder watcher. Point it at a folder, write rules, and matching files get moved,
copied, renamed, tagged, compressed, trashed, or handed to a script or Shortcut. Rules run
automatically when files land, or on demand with **Run now**.

## Store

One JSON file: `~/Library/Application Support/Riverrun/store.json`, written when the
in-memory store differs from disk (after an edit, after rules ran, on Quit). Every write goes
to a temporary file that is renamed into place, so a crash never leaves half a store.

- Sections: `folders`, `rules`, `history`, `custom_tags`, `settings`.
- Every struct field is `#[serde(default)]`, so a store written by an older build still
  loads instead of silently resetting to an empty config.
- `store.bak.json` is the store as of the last launch that could read it. A store that cannot
  be parsed is copied to `store.unreadable.json`, the backup is loaded instead, and the
  reason is shown. A store that cannot be *opened* is never overwritten.
- `state.json` belongs to the watcher: when each folder was last accounted for, files still
  waiting, and what "older than" rules already handled. Deleting it is safe; files that
  arrived while Riverrun wasn't running are then treated as already known.
- `lock` and `show.sock` keep Riverrun to one running copy. A second launch shows the first
  one's window and exits.
- `RIVERRUN_STORE_DIR` moves all of this elsewhere, for tests and trial runs.
- `--screenshot` and `--check` open the store read-only; neither writes it.

## Rule model

- `mandatory` conditions must all hold; `optional` conditions need any one to hold.
- Rows sharing the same **field and operator** inside `mandatory` are alternatives:
  `extension is .stl`, `.3mf`, `.step` means any of the three, not all three at once.
  Different fields are still ANDed. Negative operators are the exception: `extension is not
  pdf` plus `extension is not docx` excludes both.
- `recursion_depth`: `0` = source folder only, `N` = N levels down, `u32::MAX` = all levels.
  New rules default to all levels; a top-level-only rule silently misses anything inside a
  downloaded folder.
- `enabled` and `auto_run` are independent: a disabled rule never runs; an `auto_run=false`
  rule only runs from **Run now**.
- Rules run in list order, which is priority order; drag a rule, or use Move up and
  Move down in its menu.
- A rule with no conditions matches every file. A rule with no actions matches but reports
  "no actions configured".

## Conditions

Fields: `name`, `path`, `parent`, `extension`, `kind`, `size_bytes`, `tags`, `color_label`,
`contents`, `created_at`, `date_modified`, `date_added`, `downloaded_from`,
`downloaded_with`, `where_from`.

String operators: `is`, `is_not`, `contains`, `does_not_contain`, `starts_with`,
`not_starts_with`, `ends_with`, `not_ends_with`, `matches_regex`.
Numeric: `greater_than`, `less_than`. Date: `before`, `after`, `older_than`, `within_last`.

- One condition value may list several alternatives separated by `,` or `;`. Negative
  operators exclude every listed value. A regex is never split.
- Name matching is case-sensitive. Extensions are compared lowercase with any leading dot
  stripped, so `.STL` and `stl` are the same condition.
- `kind` compares the detected file kind (image, video, audio, document, archive, code,
  other) and only takes `is` / `is_not`.
- `color_label` takes the Finder colour names, with `gray`/`grey` accepted as aliases for
  `graphite`; `is` / `is_not` only.
- `tags` matches when any tag on the file matches; Finder's hidden colour suffix is ignored.
- `date_added` is when the file landed in its current folder, as Finder shows it.
- `contents` reads plain text directly, PDF through PDFKit, doc/docx/rtf/odt through
  `textutil`, and xlsx/pptx from their XML, up to 100 MB. iWork files and image OCR are not
  supported. A file without readable text matches no `contents` condition, not even a
  negative one.
- Sizes accept `kb`/`mb`/`gb` (×1024); no unit means bytes; negatives clamp to zero.
- Dates are local. They accept `yyyy-MM-dd`; relative operators take `<N> <unit>`, e.g. `30 days`.
- An invalid regex, size or date is reported by the validator and matches nothing.

## Actions

`move_to_folder`, `copy_to_folder`, `move_to_trash`, `delete`, `rename`, `add_tag`,
`remove_tag`, `set_color_label`, `run_script`, `run_shortcut`, `compress`, `uncompress`,
`import_to_library`, `open_application`, `pass_file_to_application`.

- **move/copy**: `destination` must be an absolute path; existing files are handled by the
  conflict mode (`skip`, `replace`, `rename`). Destinations also expand `{year}`, `{month}`,
  `{day}`. Between volumes the file is copied to a hidden name, checked, renamed into place,
  and only then removed from the source. A file already in the destination is left alone.
- **trash** goes to `$HOME/.Trash`, so a test HOME never touches the real trash.
- **delete** is permanent: the one action with no undo.
- **rename**: `pattern` supports `{name}`, `{extension}`, `{ext}`, `{size}`, `{year}`,
  `{month}`, `{day}`, `{fyear}`, `{fmonth}`, `{fday}`, `{current_date}`, `{timestamp}`,
  `{date_created}`, `{date_modified}`. The original extension is appended unless the pattern
  already contains `{extension}`/`{ext}`. Optional `clean_file_name` slugs the result
  (kebab-case, Latin-ASCII). Patterns are rejected for empty text, `/`, trailing `.`/space,
  over 255 characters, or a bare `.`/`..`.
- **tags**: written as a binary plist into `com.apple.metadata:_kMDItemUserTags` (XML there
  is invisible to Finder). Removing a tag is case-insensitive.
- **set_color_label**: `clear` removes the label.
- **run_script**: bash body, matched file's path in `$RIVERRUN_FILE`, 60 s timeout, one run
  per matching file. Homebrew's folders are on `PATH`; the last line of stderr is the error. Dry run never executes it and script side effects are not undoable.
- **run_shortcut**: `/usr/bin/shortcuts`, needs a shortcut name, 60 s timeout, input mode
  `matched_file`.
- **compress**: ZIP next to the source by default; `{name}-{timestamp}.zip` when numbering,
  `{timestamp}` = `yyyy-MM-dd_HH-mm-ss`. Optional "delete source after" is
  permanent, and such a run can't be undone.
- **uncompress**: ZIP only, extracted into a `.riverrun-uncompress-*` folder; the
  `--keepParent` wrapper is flattened so a single-file ZIP lands its file directly.
- **import_to_library**: Photos/Music/TV via AppleScript, default library `music`. The first
  run needs Automation permission and the error says so instead of leaking `-1743`.
- **open_application / pass_file_to_application**: path to an app, optionally handing it the
  matched file.

## Run lifecycle

- Rules run in order on each matching file. Once a rule moves, renames or deletes the file,
  later rules are done with it; after a tag, copy or script they still get their turn.
- Files a rule creates inside the folder (copies, archives, extracted files) go through the
  other rules, never through a rule that already handled the file they came from.
- The watcher sleeps until FSEvents reports a change. It hands a file to the rules once the
  file has been unchanged for the settle time and no process has it open for writing.
- Skipped: dotfiles, unfinished downloads (`.part`, `.crdownload`, ...), symlinked folders, and
  everything inside packages such as `.app`, `.photoslibrary` or `.xcodeproj`.
- Files already in a folder when it is added are never touched automatically. Files that
  arrive while Riverrun is closed, or while the folder's drive is away, are handled later.
- When an action can't start for a reason that may pass (drive not connected, disk full), the
  file stays queued. It is retried after 15 s, backing off to every 5 minutes, and whenever a
  drive is mounted. History shows the failure once. Lower-priority rules don't get the file
  meanwhile. Scripts, shortcuts, imports and half-finished rules are never retried.
- Rules with an `older than` condition are checked hourly against files already in the
  folder, once per rule and file.
- Every minute the watcher checks that folders and drives are still there. Folders on network
  shares, which send no events, are scanned then too.
- History entry statuses: `applied`, `undone`, `failed`, `skipped`. Preview statuses:
  `would_run`, `would_skip`, `needs_confirmation`.
- History rows carry the real `rule_id` (never a name lookup, which misfiled duplicates),
  the path before and after, and a `reversible` flag. Old entries are pruned by
  `history_max_days`.
- Dry run reports `would_run` / `would_skip` / `needs_confirmation` and touches nothing;
  `preview_limit` truncates the result list.

## Undo

- Every applied rule records an undo entry, also when a later action of that rule failed.
- Move/copy/rename/trash/tag/colour-label/compress/uncompress restore the file to its
  pre-rule path, so a move → rename → tag pipeline undoes back to the original name and
  folder, also from another drive. Copies, archives and extracted folders go to the Trash.
- `delete` and `run_script` are not reversible, and history says so.
- Undo refuses when the file is gone, when another file took its old place, when a drive is
  missing, or when the entry is already undone. A restored file is not processed again until
  it changes.

## Menu bar

`src/tray.rs`. The menu is built at the moment it is opened, so it is always current and costs
nothing in between.

- The icon has three looks: watching, paused, and a badge when a folder can't be watched or an
  automatic run failed. Opening the History tab clears the failures. The tooltip says why.
- The menu lists the status, problems (a click goes to the folder or the failure), the latest
  five files with Show in Finder and Undo, Pause, Run rules now, Show folder in Finder, Open,
  Settings and Quit.
- A pause lasts an hour, until tomorrow, or until it is resumed. `settings.paused_until` holds
  the end (0 = open-ended) and survives a restart; watching resumes within a minute of it.

## Window

- Closing the window (or Cmd-W) hides it; watching goes on. Only Quit ends the app.
- The close event is removed in `raw_input_hook`. While the window is hidden, eframe keeps
  unused input for later, so a close left in there could end the app at the next wake-up.
- The bundle has `LSUIElement` set, and the Dock icon is switched on while the window is open.
  Both matter: utilities that quit apps after their last window closes (Vorssaint was seen
  doing it) quit Riverrun when either the flag is missing or it is started outside a bundle.
- Opening the app again from Finder or Spotlight sends a reopen event, handled in `on_reopen`.
- Colours follow the system's light or dark mode. `src/widgets.rs` holds both palettes, and a
  test keeps text at a contrast of 4.5:1 or better.

## Settings

Watch folders automatically, settle time, notifications (`osascript display notification`),
how long history is kept, dry run limit, open at login, show in the Dock (while the window is
open), and saved tags.

The login item always starts the installed app, restarts it after a crash (not after Quit),
and is corrected by the installed app if it points at another binary.

## Diagnostics

- `riverrun --help` / `riverrun --version` print CLI usage and version without opening a window.
- `riverrun --check` loads the store read-only, validates folders and rules, dry-runs every rule and
  prints the match count plus folder scope. Exit code 1 when something is wrong. This is the
  fastest answer to "why did nothing happen": missing or unreadable folder or drive, corrupt store,
  zero matches, a rule that cannot match, or a login item that starts the wrong binary.
- `riverrun --screenshot <path>` renders one frame to PNG;
  `RIVERRUN_SHOT_VIEW=editor|settings|preview|history|empty` picks the view and
  `RIVERRUN_SHOT_THEME=light|dark` the colours. Screenshot runs never write the store.
- A watched folder that can't be read gets a warning sign and the reason in the sidebar.

## Art and packaging

- `tools/make_icon.py` (Python with numpy, plus `iconutil`) draws all the art: a folder with a
  river running out of it. It writes `assets/icon-1024.png`, the iconset and
  `assets/Riverrun.icns`, the raw RGBA for the mark inside the app, and the three menu bar
  glyphs (`assets/tray-*.a8`, 44x44 alpha, drawn by macOS as template images).
- `tools/install.sh` puts the build and the icon into `/Applications/Riverrun.app` (creating the
  bundle on first install), keeps the previous binary as `Riverrun.bak`, marks it as a menu bar app,
  signs the bundle (`RIVERRUN_SIGN_ID`, ad hoc by default) and re-registers it with Launch Services.

## Tests

`cargo test` covers every condition and action on real files and runs the real watcher,
including restarts. Two tests are ignored by default: one drives the Music app, the other
needs `RIVERRUN_OTHER_VOLUME` set to a folder on a second volume.
