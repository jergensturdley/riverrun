# Install and command line

## Download a release

Download `Riverrun-<version>-macos-arm64.zip` from [Releases](https://github.com/jergensturdley/riverrun/releases), unzip it, and move `Riverrun.app` to `/Applications`. The build is Apple Silicon only and is not notarized (ad hoc signed), so macOS blocks the first launch. Right-click the app and choose **Open**, or run:

```sh
xattr -dr com.apple.quarantine /Applications/Riverrun.app
```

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
