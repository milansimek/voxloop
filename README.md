<p align="center">
  <a href="https://voxloop.sh">
    <img src="web/public/icon.svg" width="96" height="96" alt="VoxLoop logo" />
  </a>
</p>

<h1 align="center">VoxLoop</h1>

<p align="center">
  <strong>Talk to all your concurrent coding agents — hands-free, locally, from your desktop tray or phone earbuds.</strong>
</p>

<p align="center">
  <a href="https://voxloop.sh"><strong>voxloop.sh</strong></a> ·
  <a href="#quickstart-1-command-setup">Quickstart</a> ·
  <a href="https://github.com/milansimek/voxloop/releases">Releases</a>
</p>

<p align="center">
  <a href="https://voxloop.sh"><img src="https://img.shields.io/badge/Website-voxloop.sh-ff5a1f.svg" alt="Website: voxloop.sh" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-ea580c.svg" alt="License: MIT" /></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-2024%20Edition-f59e0b.svg" alt="Rust 2024 Edition" /></a>
  <a href="https://github.com/milansimek/voxloop/releases"><img src="https://img.shields.io/github/v/release/milansimek/voxloop?display_name=tag&color=141417" alt="Release" /></a>
  <a href="https://github.com/milansimek/voxloop/actions/workflows/ci.yml"><img src="https://github.com/milansimek/voxloop/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
</p>

> **Watch the Launch Film & Interactive Showcase** — See Hold-to-Talk voice dispatch, parallel agent Q&A, TV Remote, and remote desktop control in action on **[voxloop.sh](https://voxloop.sh/#film)**.

---

## Why VoxLoop?

When you run three or four coding agents in parallel (Claude Code, Codex, Antigravity, OpenCode, Hermes), they constantly block on quick 5-second questions — *"Deploy to staging now or wait?"*, *"Two billing tests failed — inspect or roll back?"* — while you are in another window, grabbing coffee, or walking around with earbuds.

**VoxLoop** replaces tab-juggling with a single spoken inbox:

1. An agent runs `voxloop ask --wait --choices "Deploy,Wait" "Staging tests passed. Deploy now or wait?"`.
2. Your self-hosted Rust server synthesizes speech locally and streams the card over SSE + Web Push to your **active speaker** (desktop tray, native Android companion app, or PWA).
3. You hold one key (or tap a choice / speak into earbuds — optionally attaching screenshots, logs, or files), and the agent receives your reply and local attachment paths immediately.
4. Or speak first at any time — *"Billing API, check webhook retries"* — and Smart Routing delivers your instruction straight to the right live session.

---

## Highlights

- **All-Rust runtime (zero Node.js in production)** — Single `voxloop-server` binary (`axum` + SQLite WAL + SSE + pure-Rust RFC 8291/8292 Web Push), static `voxloop` CLI, and native Tauri v2 desktop companion.
- **100% local speech (STT + TTS) — plus pluggable remote GPU / cloud sidecars** —
  - **STT:** In-process **NVIDIA Parakeet TDT 0.6B v3 (INT8 ONNX)** via `ort` (~100–300 ms on CPU across 25 European languages) with optional spoken filler cleanup (`um`, `uh`, `like`), **plus pluggable OpenAI-compatible STT** (self-hosted CUDA **Whisper Large v3 Turbo** or cloud **`gpt-4o-transcribe`**) with automatic **Dictionary + active-session prompt biasing** and transparent fallback to local Parakeet v3 if the remote host is offline — see [`docs/remote-gpu-inference.md`](docs/remote-gpu-inference.md).
  - **TTS:** Local **Kokoro-82M Q8** out of the box, plus pluggable adapters for **Google Cloud Text-to-Speech (`Chirp 3: HD`)**, **local / remote CUDA Qwen3-TTS** (`0.6B` & `1.7B` live model switcher, 33 voices, instant A/B demos via `openai_compat`; see [`docs/remote-gpu-inference.md`](docs/remote-gpu-inference.md)), any **OpenAI-compatible `/v1/audio/speech`** server, **Fish Audio**, **Deepgram Aura-2**, and **ElevenLabs**.
- **Parallel Intro Playback** — Cached `"New message from <session>."` starts playing immediately while the message body synthesizes, paired with configurable Bluetooth wake lead-in so earbuds never clip the first syllable.
- **Smart Routing for outbound voice commands** — Phonetic/fuzzy session matching, spoken self-correction handling (*"no wait, send that to mobile-app"*), automatic notify-card reply routing, and an optional OpenAI-compatible Stage-2 LLM router (`DISPATCH_LLM_URL` / `DISPATCH_LLM_MODEL`).
- **Screenshots & Universal Dev File Attachments (up to 50 MiB)** —
  - **Desktop capture:** `Active Window`, `Current Monitor`, `Region`, and `Clipboard` capture across KDE (`spectacle` with `-a`/`-m`/`-f` fallback), GNOME (`gnome-screenshot`/`gdbus`/portal), Hyprland/Sway (`grim` + `slurp`), XFCE, X11, Windows (Win32 GDI / `ms-screenclip:`), and macOS.
  - **Voice-triggered capture:** Say *"attach screenshot"*, *"capture monitor"*, *"attach clipboard"*, or *"select region"* right inside your voice reply.
  - **Universal dev files:** Drag-and-drop, file picker, or `Ctrl+V` clipboard paste for screenshots, photos, PDFs, logs, JSON/CSV/SQL/code files, archives, APKs, and more (up to 50 MiB, sanitized filenames, strict `Content-Security-Policy: sandbox` + `X-Content-Type-Options: nosniff` serving, and 7-day auto-prune).
  - **Automatic CLI download:** `voxloop listen` and `voxloop ask` save reply attachments straight to local disk and return their file paths in JSON/stdout, alongside on-demand `voxloop attachment <id>`.
- **Sessions tab, per-session voices & rich cards** — Inspect every live routable session, assign distinct voices with **User override > Agent `--voice` > Server default** precedence, and attach repeatable `--link` buttons, one-tap `--choices`, per-message `--speed` (`0.75`–`1.50`), and an editable auto-send countdown.
- **Redesigned Settings, zoom-scaled windows & live devices** —
  - **5-category Settings:** `General`, `Mic & Capture`, `Dictionary`, `Voices & Routing`, and `Server & Devices`, with a responsive landscape sidebar (`>= 820px`) and always-visible wrapped tabs in narrow tray popover mode.
  - **Proportional desktop scaling & resizing:** Interface scale (`Ctrl+` / `Ctrl-`) scales both Tray Popover and Floating window dimensions proportionally, with native GTK/KWin corner resizing on KDE Wayland.
  - **Live connected devices:** View active clients in real time with automatic stale offline device pruning (5 minutes for idle browser tabs, 4 hours for offline devices).
- **Cross-platform clients with Active Speaker coordination** —
  - **Linux (GNOME, KDE Plasma, Hyprland/Sway, XFCE — Wayland & X11):** Native `.deb`, `.rpm`, `.AppImage`, and Arch `PKGBUILD` packages, tray popover & resizable floating window modes, multi-DE screenshot capture, automatic KDE KWin placement rule, bare-key `evdev` Hold-to-Talk (`RightAlt`, `RightCtrl`, `Pause`, `F13`) + `xdg-desktop-portal` fallback.
  - **Windows 10/11:** Native NSIS installer, `TrayCenter` popover, native single-key Hold-to-Talk via `WH_KEYBOARD_LL` (`RightAlt`, `RightShift`, `RightCtrl`, `F8`, `F13`, `Pause` — no admin needed) plus `Ctrl+Shift+Space`.
  - **macOS:** Native `.dmg` tray companion (Apple Silicon & Intel).
  - **Android Companion App & PWA:** Native Kotlin companion app with a draggable `58×58 dp` Floating Push-to-Talk Overlay Bubble (circular Cancel `×` button, location-aware reply text popover, configurable `20–100%` idle opacity), automatic external media/YouTube pause while speaking (`ExternalMediaDetector`), Always-Listening continuous VAD with self-healing recovery, multi-device active-speaker gating, Play-Protect-clean zero-broad-permission screenshots via folder-scoped SAF picker (`ACTION_OPEN_DOCUMENT_TREE`), universal **Share-to-Record** (`*/*` files + browser URLs from Chrome/Firefox) directly into a voice reply, and background `voxloop open <url>` support across Android 15 / HyperOS — plus an installable HTTPS PWA fallback.
  - **Active Speaker:** Only one claimed device reads messages aloud; Do-Not-Disturb per device.
- **Android TV / Fire OS Companion App & Phone Touchpad Remote (`android/tv/`):** Lightweight zero-Play-Services companion browser (`dev.voxloop.tv`) with a 24/7 background auto-launch service, instant QR-code LAN phone pairing, Web TV Remote with a 60 FPS virtual pointer overlay, one-handed scroll rail + 2-finger scroll + 60 FPS momentum scrolling, and an expandable **TV Picture** panel with live 6-channel GPU `ColorMatrix` controls (**Contrast**, **Brightness**, **Saturation**, **Warmth**, **Black floor**, **White ceiling** + `Standard` / `16–235` / `Soft` / `Vivid` presets).
- **Remote Desktop Window Control & Live Screenshots (`voxloop window`):** Control desktop windows remotely from your phone, earbuds, or coding agents over SSE + native KDE Plasma 6 KWin scripting / X11 fallback (`list`, `monitors`, `focus`, `minimize`, `maximize`, `minimize-all`, `restore-all`, `close`, `launch`, and `screenshot` with automatic local PNG download for agents). Discover connected displays with `voxloop window monitors` and capture any specific monitor independently of mouse pointer position via `--monitor <name|portrait|WxH|index|model>` (using KWin `ScreenShot2.CaptureScreen` on KDE Plasma 6, X11 `import -crop`, or Wayland `grim -o`). Target windows by title/app query **or** stable window ID from `window list` (KWin `{uuid}` with or without braces, or X11 `0x...` hex ID — ideal for browsers whose tab titles change). Packaged `.deb`/`.rpm` installs on KDE Plasma 6 (and X11 via `import -window`) capture targeted windows directly in the background without stealing focus or raising occluded windows, falling back to brief focus-and-restore only for minimized Wayland windows or unprivileged/non-KDE Wayland builds.
- **Mobile & Playback Upgrades:** Keep Screen On (Android wake lock + browser Wake Lock API), pitch-preserving incoming TTS playback speed (`1×`–`1.5×`), Chat view `↗ Sent` / `↙ Replies` follow toggles, bare-session-name voice chat switching, `Recent | Active | A–Z` session sorting, and improved Android Hands-Free VAD & auto-ack reliability.
- **Harness-agnostic + native Hermes Agent Gateway Plugin** — Works with **Claude Code**, **Codex**, **Antigravity**, **OpenCode**, **Hermes**, and any CLI coding agent via standalone `voxloop listen` across any host, with optional local `agent-bus` peer discovery on the server host, plus a native **Hermes Agent Gateway Plugin** ([`integrations/hermes-plugin/`](integrations/hermes-plugin/)) for direct bidirectional voice messaging with Hermes Agent sessions.

---

## Quickstart (1-Command Setup)

### 1. Server (Linux / macOS)

Installs `voxloop-server`, embedded Svelte 5 PWA, local Parakeet v3 + Kokoro-82M models, a random bearer token (`~/.config/voxloop/server.env`, `chmod 600`), and enables a user `systemd` service on Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash -s -- --server
```

Expose over HTTPS (required for Android PWA & Web Push), for example with Tailscale:

```bash
tailscale serve --bg http://127.0.0.1:8787
```

*(Install everything on one workstation — server + desktop + `voxloop` CLI + agent skill — with `--all`.)*

### 2. Linux Desktop (GNOME, KDE Plasma, Hyprland/Sway, XFCE — Wayland & X11)

Supports **Ubuntu / Debian** (`.deb`), **Fedora / openSUSE / RHEL** (`.rpm`), and **Arch Linux & universal Linux** (`.AppImage` or [`packaging/arch/PKGBUILD`](packaging/arch/PKGBUILD)).

The 1-command installer picks the right package for your distro (`.deb` → `.rpm` → `.AppImage`), installs `voxloop` + agent `SKILL.md`, configures autostart, checks `input` group membership for Wayland Hold-to-Talk, and applies the KWin popover rule when running KDE Plasma:

```bash
curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | \
  bash -s -- --desktop --cli --server https://voice.example.ts.net
```

On **Arch Linux**, you can also build & install a native pacman package (CLI + server + desktop) with:

```bash
cd packaging/arch && makepkg -si
```

### 3. Windows 10 / 11

Installs the native VoxLoop desktop app (NSIS) + `voxloop.exe` in `%LOCALAPPDATA%\VoxLoop\bin` (added to user `PATH`) + agent `SKILL.md`:

```powershell
irm https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.ps1 | iex
```

With pre-configured server URL & token:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.ps1))) `
  -ServerUrl "https://voice.example.ts.net" -Token "your-token"
```

### 4. Android Companion App & PWA

**Native Android Companion App** (`android/`):
- Download a signed `voxloop-<version>-android.apk` from [GitHub Releases](https://github.com/milansimek/voxloop/releases) (or build from source with `cd android && ./gradlew :app:assembleRelease`), sideload it, and point it at your HTTPS server URL in **Settings → Server & Devices**.
- Supports the draggable `58×58 dp` Floating Push-to-Talk Overlay Bubble (with Cancel `×` button, location-aware reply popover, and `20–100%` idle opacity), Always-Listening continuous VAD with self-healing recovery, automatic external media/YouTube pause while speaking (`ExternalMediaDetector`), multi-device active-speaker gating, Play-Protect-clean folder-scoped SAF screenshots (`ACTION_OPEN_DOCUMENT_TREE`), universal **Share-to-Record** (`*/*` files and Chrome/Firefox URLs), Keep Screen On, and background `voxloop open <url>` across Android 15 / HyperOS.

**Android PWA (zero-install fallback):**
1. Open your HTTPS server URL (e.g. `https://voice.example.ts.net`) in Chrome on Android.
2. Tap **Install app** / **Add to Home Screen**.
3. Open **Settings → Server & Devices** to enable **Web Push Notifications** and claim **Active Speaker** when wearing earbuds.

### 5. Android TV / Fire OS Companion App

Turn any Android TV, Google TV, or Fire TV stick into a remote-controlled ambient dashboard and browser (`dev.voxloop.tv`, zero Google Play Services required):

1. Download the signed `voxloop-tv-<version>-android.apk` from [GitHub Releases](https://github.com/milansimek/voxloop/releases) (or build from source with `cd android && ./gradlew :tv:assembleRelease`) and install it:
   ```bash
   adb install -r voxloop-tv-<version>-android.apk
   ```
2. Launch **VoxLoop TV** and pair in seconds by scanning the on-screen QR code from your phone over LAN.
3. Control the TV from the **Web TV Remote** on your phone (60 FPS virtual pointer touchpad, one-handed scroll rail + 2-finger momentum scroll, and live **TV Picture** `ColorMatrix` controls) or from any terminal/agent with `voxloop tv`.

### 6. Docker

```bash
# 1. Download local ONNX speech models into a persistent volume
docker run --rm -v voxloop-data:/data \
  ghcr.io/milansimek/voxloop:latest download-models --models all

# 2. Run the server (with embedded Svelte 5 PWA + ffmpeg)
docker run -d --name voxloop --restart unless-stopped \
  -p 127.0.0.1:8787:8787 \
  -v voxloop-data:/data \
  -e VOXLOOP_TOKEN="replace-with-random-token" \
  ghcr.io/milansimek/voxloop:latest
```

### 7. Install with your AI Coding Agent

Copy and paste this prompt into Claude Code, Codex, Antigravity, OpenCode, or Hermes:

```text
Install and configure VoxLoop (https://voxloop.sh | https://github.com/milansimek/voxloop) on this machine:
1. Run `curl -fsSL https://raw.githubusercontent.com/milansimek/voxloop/main/scripts/install.sh | bash -s -- --all` (or `--cli --server https://voice.example.ts.net --token <TOKEN>` if the server already runs elsewhere).
2. Verify `voxloop whoami` and `voxloop voices` succeed, and confirm `~/.agents/skills/voxloop/SKILL.md` is installed.
3. Send me a test spoken message with `voxloop notify "VoxLoop is connected and ready."` and arm `voxloop listen --timeout 12h --json` in the background.
```

---

## Architecture

```mermaid
flowchart LR
  subgraph Agents["Coding Agents (Any Host)"]
    A1["Claude Code / Codex / Antigravity\nOpenCode / Hermes"] -->|voxloop ask / notify / listen| V["voxloop CLI"]
  end

  subgraph Server["voxloop-server (Single Rust Binary)"]
    API["Axum HTTP + SSE\n+ Static Svelte 5 PWA"]
    DB[("SQLite WAL\nMessages & Sessions")]
    TTS["TTS Engine\nKokoro-82M / Chirp 3: HD / Qwen3-TTS /\nOpenAI / Fish / Deepgram / 11Labs"]
    STT["STT Engine\nParakeet v3 ONNX + OpenAI-Compat\n(Whisper Turbo / gpt-4o-transcribe)"]
    ROUTE["Smart Dispatch Router\nFuzzy + Optional Stage-2 LLM"]
    PUSH["Web Push\nRFC 8291 / 8292"]
    API <--> DB
    API --> TTS
    API --> STT
    API --> ROUTE
    API --> PUSH
  end

  subgraph Clients["Human Clients (Active Speaker Coordinated)"]
    LIN["Linux (GNOME / KDE / Hyprland / XFCE)\nTauri v2 Tray App + Window Control + Screenshots"]
    WIN["Windows 10/11 & macOS\nTauri v2 Tray App + Screenshots"]
    AND["Android Companion App / PWA\nFloating Bubble + VAD + Share + TV Remote"]
    TV["Android TV / Fire OS App\n24/7 Browser + 60 FPS Pointer + ColorMatrix"]
  end

  V <-->|HTTP + Long-Poll| API
  API <-->|SSE + Audio + PTT + Files + Windows| LIN
  API <-->|SSE + Audio + PTT + Files| WIN
  API <-->|SSE + Audio + PTT + Files| AND
  API <-->|SSE + TV Remote + Picture| TV
  PUSH -.->|Wake Notification| AND
```

| Path | Responsibility |
|---|---|
| `crates/core` | Shared protocol types, SSE `StreamEvent` schema, duration parser, voice presets |
| `crates/server` | HTTP/SSE API, SQLite WAL store, Parakeet STT, Kokoro + cloud/OpenAI-compat TTS, smart router, 50 MiB sandboxed attachments, live device tracking, Web Push |
| `crates/voxloop` | Static agent CLI (`ask`, `notify`, `listen`, `done`, `open`, `tv`, `window`, `attachment`, `sessions`, `voices`, `whoami`, `config`) |
| `crates/desktop` | Tauri v2 native tray app (`desktop-core` pure-Rust logic + `src-tauri` Linux/Windows/macOS shell, zoom-scaled windows, KDE KWin/X11 window control, multi-DE screenshot capture) |
| `android/` | Native Android Kotlin companion app (floating PTT bubble, continuous VAD, `ExternalMediaDetector`, SAF screenshots, Share-to-Record, Keep Screen On, background `open`, WebView settings bridge) |
| `android/tv/` | Lightweight zero-Play-Services Android TV / Fire OS companion browser (`dev.voxloop.tv`) with 24/7 auto-launch service, QR-code LAN pairing, 60 FPS virtual pointer overlay, and 6-channel GPU `ColorMatrix` picture controls |
| `web/` | Svelte 5 + TypeScript + Vite PWA & desktop/mobile UI (5-category responsive Settings, Web TV Remote, attachment paste/drop/chips, live connected devices) |
| `skill/SKILL.md` | Agent skill teaching spoken-style phrasing, background `voxloop listen`, attachment handling, `tv` / `window` remote control, and link/choice etiquette |
| `integrations/hermes-plugin/` | Native **Hermes Agent Gateway Plugin** bridging Hermes Agent sessions directly to VoxLoop for hands-free bidirectional voice Q&A and notifications |
| `scripts/sidecars/` | Reference GPU sidecar server & `systemd --user` templates for remote CUDA Whisper Large v3 Turbo STT and CUDA Qwen3-TTS (see [`docs/remote-gpu-inference.md`](docs/remote-gpu-inference.md)) |

---

## `voxloop` CLI Cheat Sheet

`voxloop` automatically detects your agent harness, git project, host, and session title.

```bash
# Configure server URL and optional bearer token (stored 0600 in ~/.config/voxloop/config.json)
voxloop config set --server https://voice.example.ts.net --token <token>
voxloop config show

# Ask a short spoken question and wait for voice, choice, or text reply
voxloop ask "Staging deploy passed all checks. Release to production now or wait?" \
  --choices "Release now,Wait" \
  --link "Release plan=https://example.com/releases/42" \
  --wait --timeout 12h

# Fire-and-forget voice notification with clickable links and custom voice/speed
voxloop notify --voice us_deep_male --speed 1.15 \
  "Billing API build finished with zero warnings." \
  --link "Build log=https://example.com/builds/42"

# Close an open prompt if the user replied in chat first
voxloop done msg-01J...

# Stand by for human-initiated voice instructions (works standalone on any host)
# Automatically downloads any attached screenshots/files and returns their local paths
voxloop listen --timeout 12h --json

# Open a URL directly in the browser on the active or targeted device (including Android 15 / HyperOS)
voxloop open https://example.com/pr/42 --device active

# Control paired Android TV / Fire OS companion browsers
voxloop tv devices
voxloop tv open https://example.com/dashboard --label "Dashboard"
voxloop tv scroll down --amount 0.8
voxloop tv display soft
voxloop tv display --contrast 1.1 --warmth 12 --black-level 8
voxloop tv back                         # also: reload, home, forward, zoom, click, type

# Control remote desktop windows & capture live screenshots (auto-downloads local PNG path)
voxloop window list                     # prints STATE, APP, TITLE, and stable ID ({uuid} or 0x...)
voxloop window monitors                 # prints connected monitors (STATE, NAME, GEOMETRY, ORIENTATION, SCALE, MODEL)
voxloop window focus firefox            # also: minimize, maximize, close, launch <app>
voxloop window focus '{uuid}'           # target by stable window ID (with/without braces, or X11 0x...)
voxloop window minimize-all
voxloop window restore-all
voxloop window screenshot               # current pointer monitor (or: --active, --monitor, --full)
voxloop window screenshot --monitor DP-2         # specific monitor by output name (pointer-independent)
voxloop window screenshot --monitor portrait     # also accepts geometry (2160x3840), index (2), or model
voxloop window screenshot firefox       # targeted window by title/app or stable ID (background capture when supported)

# Download a specific attachment by ID (prints its local file path)
voxloop attachment att-01J... --out ./screenshot.png

# Inspect live routable sessions, voice presets, open prompts, and detected identity
voxloop sessions
voxloop voices
voxloop list
voxloop whoami
```

> **Attachments in CLI replies:** When a reply includes screenshots or dev files (up to 50 MiB), `voxloop ask --wait` and `voxloop listen` automatically download them to the local attachments cache and include their local disk paths in JSON/stdout. Server copies auto-prune after 7 days.

**Exit codes:** `0` replied / success · `1` error or dismissed · `4` timeout (`--wait` or `listen`).

---

## Server Environment Variables

All flags can be passed either via CLI (`voxloop-server serve --help`) or environment variables (e.g. `~/.config/voxloop/server.env`):

| Variable | Default | Description |
|---|---|---|
| `VOXLOOP_BIND` | `127.0.0.1:8787` | HTTP listen address (`0.0.0.0:8787` in Docker) |
| `VOXLOOP_DATA_DIR` | `~/.local/share/voxloop` | Persistent directory for SQLite DB, audio cache, and ONNX models |
| `VOXLOOP_WEB_DIR` | `./web/dist` (if present) | Built static Svelte 5 PWA directory |
| `VOXLOOP_TOKEN` | *(unset)* | Optional Bearer write token protecting agent CLI write endpoints |
| `VOXLOOP_VAPID_SUBJECT` | `mailto:voxloop@example.com` | Contact URI for Web Push VAPID JWTs |
| `VOXLOOP_DEFAULT_PREVIEW_SECS` | `5` | Default editable countdown seconds after STT before auto-send |
| `STT_BASE_URL` | *(unset)* | Optional OpenAI-compatible `/v1/audio/transcriptions` base URL (e.g. remote CUDA Whisper Large v3 Turbo sidecar or `https://api.openai.com`) with automatic Dictionary + active-session prompt biasing and local Parakeet v3 fallback (see [`docs/remote-gpu-inference.md`](docs/remote-gpu-inference.md)) |
| `STT_API_KEY` | *(unset)* | Optional Bearer API key for remote OpenAI-compatible STT endpoints |
| `STT_MODEL` | `whisper-large-v3-turbo` | Model identifier sent to the remote OpenAI-compatible STT endpoint (e.g. `whisper-large-v3-turbo` or `gpt-4o-transcribe`) |
| `STT_TIMEOUT_SECS` | `15` | Timeout in seconds for remote OpenAI-compatible STT requests before automatically falling back to local Parakeet v3 |
| `TTS_PROVIDER` | `local_kokoro` | `local_kokoro`, `google_chirp`, `openai_compat`, `fish_audio`, `deepgram`, `elevenlabs`, or `none` |
| `TTS_DEFAULT_VOICE` | *(auto per peer)* | Override deterministic per-peer voice assignment |
| `TTS_INTRO_VOICE` | `bf_emma` | Announcer voice for `"New message from <session>."` (`none` disables) |
| `TTS_LEAD_IN_MS` | `500` | Silent lead-in (ms) prepended to wake Bluetooth audio (`0` disables) |
| `GOOGLE_TTS_API_KEY` / `GOOGLE_TTS_ACCESS_TOKEN` / `GOOGLE_TTS_VOICE` / `GOOGLE_TTS_QUOTA_PROJECT` / `GOOGLE_TTS_LANGUAGE_CODE` / `GOOGLE_TTS_LOCALES` | `en-GB-Chirp3-HD-Charon` · `en-GB,en-AU,en-US,nl-NL` | Used standalone with `TTS_PROVIDER=google_chirp` **or** alongside any local/other provider — dynamically discovers all 30 Google Chirp 3: HD speakers via `GET /v1/voices` (cached 6h, with a full 30-speaker fallback) across `GOOGLE_TTS_LOCALES` (`4 × 30 = 120` UK/AU/US/NL voices by default, or `*`/`all` for every locale) and merges them alongside your local voices |
| `TTS_BASE_URL` / `TTS_API_KEY` / `TTS_MODEL` / `TTS_VOICE` | — | Used when `TTS_PROVIDER=openai_compat` (works with local Qwen3-TTS server, Kokoro-FastAPI, OpenAI) |
| `FISH_API_KEY` / `FISH_MODEL` / `FISH_VOICE_ID` | `s3-pro` | Used when `TTS_PROVIDER=fish_audio` |
| `DEEPGRAM_API_KEY` / `DEEPGRAM_MODEL` | `aura-2-thalia-en` | Used when `TTS_PROVIDER=deepgram` |
| `ELEVENLABS_API_KEY` / `ELEVENLABS_MODEL` / `ELEVENLABS_VOICE_ID` | `eleven_flash_v2_5` | Used when `TTS_PROVIDER=elevenlabs` |
| `DISPATCH_LLM_URL` | *(unset)* | Optional OpenAI-compatible base URL (e.g. Ollama/vLLM/OpenAI) for Stage-2 smart routing |
| `DISPATCH_LLM_MODEL` | *(unset)* | Model name for Stage-2 dispatch LLM routing |
| `DISPATCH_LLM_API_KEY` | *(unset)* | Optional Bearer API key for Stage-2 dispatch LLM |
| `DISPATCH_LLM_TIMEOUT_MS` | `1500` | Timeout in milliseconds for Stage-2 LLM routing fallback |

---

## Wayland & Troubleshooting FAQ

- **Hold-to-Talk on Linux Wayland (`evdev` vs `xdg-desktop-portal`):**
  - Default `evdev` supports bare single keys (`RightAlt`, `RightCtrl`, `Pause`, `F13`) and requires your user to be in the `input` group (`sudo usermod -aG input "$USER"`) — works identically across Ubuntu, Fedora, openSUSE, and Arch.
  - **Zero-reboot start:** Run `sg input -c "voxloop-desktop >/dev/null 2>&1 &"` right after adding yourself to `input` — or switch the Push-to-Talk backend to **`xdg-desktop-portal`** in VoxLoop Settings, which works immediately without logging out.
- **Desktop environment notes (GNOME / KDE Plasma / Hyprland / Sway / XFCE):**
  - **GNOME:** Enable the *AppIndicator and KStatusNotifierItem Support* extension for the tray icon (preinstalled on Ubuntu; `gnome-shell-extension-appindicator` on Fedora/Arch). Screenshots automatically use `gnome-screenshot`, `gdbus`, or GNOME's `xdg-desktop-portal`.
  - **KDE Plasma 6:** `scripts/install.sh` automatically applies the KWin bottom-right popover rule and reloads KWin (`qdbus6`/`qdbus`). General desktop screenshots use `spectacle` with `-a`/`-m`/`-f` fallback; see below for background targeted window capture. Switch monitors, resize natively via GTK/KWin window corners on Wayland, scale the interface (`Ctrl+` / `Ctrl-`, proportionally scaling both Tray Popover and Floating windows), or toggle **Floating Window** mode live from **Settings** — or re-anchor via `./scripts/install-linux-desktop.sh --apply-kwin-rule --monitor DP-2`.
  - **Hyprland / Sway / wlroots:** Install `grim`, `slurp`, and `wl-clipboard` for native Wayland screenshots (active-window capture uses `hyprctl`/`swaymsg` automatically).
  - **XFCE / X11:** Native screenshot capture falls back cleanly to XFCE / X11 utilities.
- **Monitor & targeted window screenshots (`voxloop window monitors` / `voxloop window screenshot`):**
  - **Pointer-independent monitor capture:** Run `voxloop window monitors` to list connected displays with stable hardware output names (`DP-2`, `HDMI-A-1`), geometries (`WxH+X+Y`), orientation (`portrait` / `landscape`), scale, and model. Pass `--monitor <SELECTOR>` (output name, `portrait` / `vertical` / `landscape`, `WxH` geometry like `2160x3840`, 1-based index, or model substring) to capture a specific monitor regardless of mouse pointer location — via KWin `ScreenShot2.CaptureScreen` on KDE Plasma 6 (packaged `.deb`/`.rpm`), `import -crop` on X11, or `grim -o` on wlroots Wayland. Bare `--monitor` (or no target) captures the monitor under the current pointer.
  - **Stable window-ID targeting:** `screenshot <query>`, `focus`, `minimize`, `maximize`, and `close` all accept either a title/app query or a stable window ID from `voxloop window list` (KWin `{uuid}` with or without braces, or X11 `0x...` hex ID) — reliable even for browser windows whose tab title changes during navigation.
  - **Background capture without focus stealing:**
    - On **KDE Plasma 6 (Wayland & X11)** installed via the `.deb`/`.rpm` package (which registers `X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2`), targeted window screenshots capture directly from KWin by window ID in the background with **no focus change or window raising**, even if occluded behind other windows.
    - On **X11** without KWin `ScreenShot2`, captures directly via `import -window <id>` with no focus change.
  - **Platform limitations & fallback:** Minimized Wayland windows (whose surfaces are unmapped by KWin) or unprivileged dev/non-KDE Wayland binaries fall back to briefly activating the window, capturing strictly active-window mode, and restoring the previously active window, desktop, and minimized state. Targeted `--monitor <SELECTOR>` capture requires KWin `ScreenShot2` (packaged KDE Plasma 6), X11 (`xrandr` + `import`), or wlroots Wayland (`grim`); GNOME Wayland without a direct per-output CLI backend cannot select non-pointer monitors non-interactively. The command's result message reports whether background capture or fallback was used.
- **Voice transcription fails on Linux server:**
  - Ensure `ffmpeg` is installed (`sudo apt install -y ffmpeg` / `brew install ffmpeg`) — the server pipes uploaded WebM/WAV audio through `ffmpeg` into 16 kHz mono PCM for Parakeet.
- **Android Web Push / microphone blocked:**
  - Browsers require a secure HTTPS origin (or `localhost`) for `getUserMedia` and PushManager. Use `tailscale serve`, Caddy, or Nginx with TLS in front of `127.0.0.1:8787`.
- **Bluetooth earbuds clip the beginning of spoken messages:**
  - Increase **Bluetooth Wake** in Settings (or `TTS_LEAD_IN_MS=500` on the server) to prepend a short silent wake buffer before playback.

---

## Building from Source & Verification

```bash
# 1. Build web PWA + Rust server & CLI
npm --prefix web ci
npm --prefix web run check && npm --prefix web run build
cargo build --release --workspace

# 2. Run test suites
cargo test --workspace
cargo test --manifest-path crates/desktop/desktop-core/Cargo.toml

# 3. Build native desktop tray bundle (see crates/desktop/README.md for OS deps)
cd crates/desktop && cargo tauri build

# 4. Build native Android phone & TV companion APKs
cd android && ./gradlew assembleRelease
```

## License

[MIT](LICENSE)
