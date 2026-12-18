# VoxLoop Desktop (Tauri v2)

Native system tray companion for **Linux (KDE Plasma 6 Wayland)** and **Windows 10**, wrapping the compiled Svelte 5 web bundle (`web/dist`) with dynamic RGBA unread/recording tray icons and global Push-to-Talk hotkeys.

## Layout

- **`desktop-core/`** — Pure-Rust headless-testable library (zero GTK/WebKit dependencies):
  - Dynamic 32x32 / 64x64 RGBA tray icon renderer (`0` clean, `1..=9` vermilion numeral badge, `10+` `9+` badge, `recording` vermilion dot)
  - 150 ms blur-hide race guard state machine (click-outside blur vs tray toggle)
  - Linux `evdev` key mapping (`RightAlt`, `RightCtrl`, `Pause`, `F13`, `F8`) and press/release/repeat filter (`value == 2` repeats ignored)
  - `HotkeyConfig` validation and JSON persistence
- **`src-tauri/`** — Tauri v2 desktop shell (`dev.voxloop.desktop`) with:
  - `linux-ksni` tray backend on Linux (KDE Plasma 6 left-click + tooltips)
  - Selectable Linux Push-to-Talk backends: `evdev` (default, with USB/BT hotplug rescan) and `xdg-desktop-portal` GlobalShortcuts (`ashpd`)
  - Windows 10 `tauri-plugin-positioner` (`TrayCenter`) + `tauri-plugin-global-shortcut` (`Ctrl+Shift+Space`, `F8`, etc.)
  - Single-instance support including `--toggle`

## Running Pure-Rust Unit Tests (Headless)

No GTK or WebKit headers are required to test `desktop-core`:

```bash
cargo test --manifest-path crates/desktop/desktop-core/Cargo.toml
```

## Building on Linux (Kubuntu / KDE Plasma 6 Wayland)

1. Install system build dependencies:

```bash
sudo apt update
sudo apt install -y \
  build-essential \
  pkg-config \
  libssl-dev \
  libwebkit2gtk-4.1-dev \
  libgtk-3-dev \
  librsvg2-dev \
  patchelf
```

2. Install the Tauri v2 CLI (if not already installed):

```bash
cargo install tauri-cli --version "^2"
```

3. Build the Svelte 5 frontend and Tauri desktop app:

```bash
npm --prefix web ci
npm --prefix web run build
cd crates/desktop
cargo tauri build
```

4. Install the reverse-DNS `.desktop` entry (required by KDE Plasma 6 for `xdg-desktop-portal` app matching), check `input` group membership for `evdev`, and install the KWin Window Rule:

```bash
./scripts/install-linux-desktop.sh --apply-kwin-rule
```

If you use the default `evdev` Push-to-Talk backend and your user is not yet in the `input` group:

```bash
sudo usermod -aG input "$USER"
# Log out and back in for group membership to take effect
```

Alternatively, select **xdg-desktop-portal** in VoxLoop Settings to bind Push-to-Talk via KDE System Settings without `input` group membership.

## Building on Windows 10

1. Prerequisites:
   - Rust toolchain (`rustup`, MSVC target) + Visual Studio Build Tools ("Desktop development with C++")
   - Node.js 20+
   - Microsoft Edge WebView2 Runtime (included on updated Windows 10 / 11)
   - Tauri v2 CLI: `cargo install tauri-cli --version "^2"`

2. Build the frontend and native `.msi` / `.exe` bundle:

```powershell
npm --prefix web ci
npm --prefix web run build
cd crates\desktop
cargo tauri build
```

The popover automatically anchors above the Windows system tray (`TrayCenter`) with native DWM shadow, hides cleanly on click-outside with a 150 ms blur-hide guard, and listens for the configured global Push-to-Talk shortcut (default `Ctrl+Shift+Space`).
