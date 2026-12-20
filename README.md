<div align="center">

<img src="assets/icon-1024.png" width="92" height="92" alt="Riverrun icon" />

# Riverrun

**Automatic folder rules for macOS.** Watch folders, sort new files, and undo changes.

[![CI](https://github.com/jergensturdley/riverrun/actions/workflows/ci.yml/badge.svg)](https://github.com/jergensturdley/riverrun/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/jergensturdley/riverrun?color=0F6A53)](https://github.com/jergensturdley/riverrun/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-0F6A53?style=flat)](LICENSE)

</div>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/img/rules-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/img/rules-light.png" />
    <img src="docs/img/rules-light.png" alt="Riverrun rules view showing watched folders and rules flowing top to bottom" width="900" />
  </picture>
</p>

Point Riverrun at Downloads, Desktop, or an external drive and write rules for incoming files. Matching files get moved, renamed, tagged, zipped, trashed, imported, or passed to a script or Shortcut.

- **Rules run in order**, top to bottom, automatically as files arrive or on demand with **Run now**.
- **Dry run** shows which files match, why, and what would happen, without touching disk.
- **Undo from History** for moves, renames, Trash, tags, copies, and ZIP actions, even across drives.
- **Safe with downloads and drives**: waits for partial downloads and open writers, and queues files for unplugged or full drives.
- **Menu bar app** that sleeps between FSEvents, with pause, recent files, and undo in the menu.
- **Plain JSON config** in `~/Library/Application Support/Riverrun/store.json`.

## Install

Requires macOS 14 or newer.

**Download:** get `Riverrun-1.3.0-macos-arm64.zip` from [Releases](https://github.com/jergensturdley/riverrun/releases/latest), unzip, and move `Riverrun.app` to `/Applications`. The app is not notarized, so right-click it and choose **Open** the first time, or run `xattr -dr com.apple.quarantine /Applications/Riverrun.app`.

**From source** (needs Rust and Xcode Command Line Tools):

```sh
git clone https://github.com/jergensturdley/riverrun.git
cd riverrun
cargo build --release
./tools/install.sh
open -a /Applications/Riverrun.app
```

## Docs

| Page | Covers |
| --- | --- |
| [Rules](docs/rules.md) | How rules run, the rule editor, dry run, all conditions and actions |
| [Install and command line](docs/install.md) | Release download, building, signing, CLI flags, environment variables |
| [Mechanics](docs/mechanics.md) | Storage, matching, run lifecycle, retries, undo, menu bar, settings |
| [Development](docs/development.md) | Tests, icons, screenshots, project layout |

## Build and test

```sh
cargo clippy --all-targets -- -D warnings
cargo test
```

## License

[MIT](LICENSE)
