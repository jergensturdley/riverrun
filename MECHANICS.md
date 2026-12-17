# Riverrun mechanics

How Riverrun stores rules and what every condition and action does. Everything below is
checked against the running build; the notes at the end record what was proven by test
rather than assumed.

## What Riverrun is

A macOS folder watcher. Point it at a folder, write rules, and matching files get moved,
copied, renamed, tagged, compressed, trashed, or handed to a script or Shortcut. Rules run
automatically when files land, or on demand with **Run now**.

## Store

One JSON file: `~/Library/Application Support/Riverrun/store.json`, written by a throttled
autosave (500 ms) whenever the in-memory store differs from disk, plus on Quit.

- Sections: `folders`, `rules`, `history`, `undo`, `settings`.
- Every struct field is `#[serde(default)]`, so a store written by an older build still
  loads instead of silently resetting to an empty config.
- A file that cannot be parsed is copied to `store.unreadable.json` and the reason is shown
  in the header. Never overwrite a store you failed to read.
- `--screenshot` and `--check` open the store read-only; neither writes it.

## Rule model

- `mandatory` conditions must all hold; `optional` conditions need any one to hold.
- Rows sharing the same **field and operator** inside `mandatory` are alternatives:
  `extension is .stl`, `.3mf`, `.step` means any of the three, not all three at once.
  Different fields are still ANDed.
- `recursion_depth`: `0` = source folder only, `N` = N levels down, `u32::MAX` = all levels.
  New rules default to all levels; a top-level-only rule silently misses anything inside a
  downloaded folder.
- `enabled` and `auto_run` are independent: a disabled rule never runs; an `auto_run=false`
  rule only runs from **Run now**.
- Rules run in list order, which is priority order; drag the grip to reorder.
- A rule with no conditions matches every file. A rule with no actions matches but reports
  "no actions configured".

## Conditions

Fields: `name`, `path`, `parent`, `extension`, `kind`, `size_bytes`, `tags`, `color_label`,
`contents`, `created_at`, `date_modified`, `date_added`, `downloaded_from`,
`downloaded_with`, `where_from`.

String operators: `is`, `is_not`, `contains`, `does_not_contain`, `starts_with`,
`not_starts_with`, `ends_with`, `not_ends_with`, `matches_regex`.
Numeric: `greater_than`, `less_than`. Date: `before`, `after`, `older_than`, `within_last`.

- One condition value may list several alternatives separated by `,` or `;`.
- Name matching is case-sensitive. Extensions are compared lowercase with any leading dot
  stripped, so `.STL` and `stl` are the same condition.
- `kind` compares the detected file kind (image, video, audio, document, archive, code,
  other) and only takes `is` / `is_not`.
- `color_label` takes the Finder colour names, with `gray`/`grey` accepted as aliases for
  `graphite`; `is` / `is_not` only.
- `tags` matches when any tag on the file matches.
- `contents` reads plain text directly and falls back to Spotlight (`kMDItemTextContent`)
  for PDF/Office/iWork. Image OCR is not implemented and the editor does not claim it is.
- Sizes accept `kb`/`mb`/`gb` (×1024); no unit means bytes; negatives clamp to zero.
- Dates accept `yyyy-MM-dd`; relative operators take `<N> <unit>`, e.g. `30 days`.
- An invalid regex is reported by the validator and matches nothing.

## Actions

`move_to_folder`, `copy_to_folder`, `move_to_trash`, `delete`, `rename`, `add_tag`,
`remove_tag`, `set_color_label`, `run_script`, `run_shortcut`, `compress`, `uncompress`,
`import_to_library`, `open_application`, `pass_file_to_application`.

- **move/copy**: `destination` must be an absolute path; existing files are handled by the
  conflict mode (`skip`, `replace`, `rename`). Destinations also expand `{year}`, `{month}`,
  `{day}`.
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
  per matching file. Dry run never executes it and script side effects are not undoable.
- **run_shortcut**: `/usr/bin/shortcuts`, needs a shortcut name, 60 s timeout, input mode
  `matched_file`.
- **compress**: ZIP next to the source by default; `{name}-{timestamp}.zip` when numbering,
  `{timestamp}` = `yyyy-MM-dd_HH-mm-ss`. Optional "delete source after" asks for
  confirmation first, and a ZIP is never written inside its own source.
- **uncompress**: ZIP only, extracted into a `.riverrun-uncompress-*` folder; the
  `--keepParent` wrapper is flattened so a single-file ZIP lands its file directly.
- **import_to_library**: Photos/Music/TV via AppleScript, default library `music`. The first
  run needs Automation permission and the error says so instead of leaking `-1743`.
- **open_application / pass_file_to_application**: path to an app, optionally handing it the
  matched file.

## Run lifecycle

- A run resolves every file in scope, evaluates rules in order, and stops at the first rule
  whose actions all apply.
- The watcher settles for 1 s (max stall 60 s) before touching a file, skips dotfiles,
  `.part` files and files with no data blocks plus a sibling `.part`, and never follows
  symlinked folders. Disconnected volumes are retried until they are ready.
- A rule's own output path is marked seen, so a rename cannot re-fire on its result (that
  loop produced `log-2026-11-20 (1).log` files forever).
- History entry statuses: `applied`, `undone`, `failed`, `skipped`. Preview statuses:
  `would_run`, `would_skip`, `needs_confirmation`.
- History rows carry the real `rule_id` (never a name lookup, which misfiled duplicates),
  the path before and after, and a `reversible` flag. Old entries are pruned by
  `history_max_days`.
- Dry run reports `would_run` / `would_skip` / `needs_confirmation` and touches nothing;
  `preview_limit` truncates the result list.

## Undo

- Every applied action records an undo entry; **Undo** pops the newest one.
- Move/copy/rename/trash/tag/colour-label/compress/uncompress restore the file to its
  pre-rule path, so a move → rename → tag pipeline undoes back to the original name and
  folder.
- `delete` and `run_script` are not reversible, and history says so.
- Undo refuses when the file is gone, when the entry is already undone, or when restoring
  would immediately be reprocessed by the same rule.

## Settings

Automatic watching toggle, "Open Riverrun automatically when you log in", "Keep Riverrun
visible in the Dock while it runs" (LSUIElement flipped at runtime), watcher notifications
(`osascript display notification`), history retention in days, and the settle interval.
Pausing shows "Rules only run when you choose Run now".

## Diagnostics

- `riverrun --check` loads the store, validates folders and rules, dry-runs every rule and
  prints the match count plus folder scope. Exit code 1 when something is wrong. This is the
  fastest answer to "why did nothing happen": missing folder, zero matches, or a rule that
  cannot match.
- `riverrun --screenshot <path>` renders one frame to PNG;
  `RIVERRUN_SHOT_VIEW=editor|settings|preview` picks the view. Screenshot runs never write
  the store.
- A watched folder that no longer exists gets a red dot in the sidebar.

## Art and packaging

- Icon art is rendered by `tools/make_icon.py` (pure Python, 3× supersampled superellipse +
  page + wave, no image library). It writes `assets/icon-1024.png`, the iconset behind
  `assets/Riverrun.icns`, and the raw RGBA the binary embeds for the in-app mark.
- `tools/install.sh` copies the build and the icon into `/Applications/Riverrun.app`, keeps
  the previous binary as `Riverrun.bak`, and re-registers the bundle with Launch Services.
