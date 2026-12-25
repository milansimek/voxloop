---
name: voxloop
description: Ask the user short spoken questions and send concise voice notifications via the `voxloop` CLI across Claude Code, Codex, Antigravity, OpenCode, Hermes, and other CLI coding agents. Use when you need a quick human decision, approval, or milestone heads-up while the user may be away from the keyboard or wearing earbuds.
---

# VoxLoop (`voxloop`)

Use `voxloop` to reach the user by voice on their desktop tray or phone PWA and receive a fast spoken, quick-choice, or text reply.

> **Always stay listening (mandatory for top-level sessions):** Once a top-level interactive session uses VoxLoop, keep it continuously reachable for the entire lifetime of the session so user voice commands and follow-up replies to `voxloop notify` cards never sit queued unread:
> - **Antigravity & one-shot harnesses:** Keep `voxloop listen --timeout 12h --json` armed in the background, or reply and re-arm in **one command** with `voxloop notify --listen "..."` (default `--listen-timeout 12h`). Whenever a one-shot listener exits (`exit 0` on dispatch, `exit 4` on timeout, or transient error), re-arm immediately.
> - **Claude Code / OpenCode with streaming plugin monitor (`voxloop listen --stream`):** When the persistent plugin monitor is active (`voxloop` plugin in Claude Code or `~/.config/opencode/native/voxloop` in OpenCode v2), it streams dispatches continuously without re-arming. **Never run a manual `voxloop listen` or `voxloop notify --listen` alongside an active streaming plugin monitor for the same peer** — the two listeners will race for dispatches. Just reply with plain `voxloop notify "..."` or `voxloop ask --wait "..."`.
> - Skip listening only in subagents.

## When to Use What

- **`voxloop ask --wait`**: Quick binary or multiple-choice decisions, deploy approvals, or blockers where a short spoken question unblocks your work (e.g. "Staging tests passed. Should I deploy to production now or hold?"). Supports `--choices`, `--link`, and repeatable `--attach <PATH>` (up to 4 local images/files).
- **`voxloop notify`**: Fire-and-forget milestone updates or finished long-running jobs (e.g. "Nightly migration finished cleanly with zero errors."). Supports `--link` and repeatable `--attach <PATH>` (up to 4 local images/files rendered inline with click-to-lightbox in Milan's thread).
- **`voxloop notify --listen "..."`**: Send a spoken reply/update and immediately transition into a 12-hour one-shot JSON dispatch listener in a **single command** — recommended for Antigravity and other one-shot harnesses so replying and re-arming take one tool call (`WaitMsBeforeAsync: 500`, `NotificationTimeoutSeconds: 43200`).
- **`voxloop listen --timeout 12h --json`**: Standalone one-shot listener for **human-initiated voice instructions** spoken from the desktop tray or phone PWA (works across any host reachable from the VoxLoop server, with zero local bus dependency).
- **`voxloop listen --stream`**: Persistent NDJSON line-by-line listener (auto-reconnects, never exits until SIGINT/EOF) used by the Claude Code plugin monitor (`integrations/claude-plugin`), Claude Code's `Monitor` tool, and the OpenCode v2 native plugin (`integrations/opencode-plugin`).
- **Chat or artifacts (not `voxloop`)**: Long reports, diffs, code snippets, multi-question reviews, or anything the user needs to read visually.

## Write for the Ear (Natural Speech Formatting)

Everything passed to `voxloop ask` or `voxloop notify` is synthesized aloud by TTS. Write for ears, not eyes:

1. **Speak first, write chat text second (latency rule).** Whenever you reply to a voice message, ask a voice question, or report a milestone, fire `voxloop notify` or `voxloop ask` **before** composing your detailed text response in chat. That kicks off TTS synthesis immediately while you write the chat summary, cutting perceived response delay by several seconds.
2. **Sound human, not robotic.** Write like a teammate talking over a walkie-talkie, not a ticket dump or log summary.
3. **Use contractions.** Write `"we've"`, `"it's"`, `"don't"`, `"that's"`, `"I'm"`, `"we're"` — contractions eliminate stiff cadence on both Google Chirp 3: HD and local Qwen3-TTS.
4. **Use ellipses (`...`) for natural beats & emphasis pauses.** Examples: `"Staging passed... ready to ship?"` or `"Quick heads-up... migrations are green, and RAM stayed low."` Ellipses produce natural breathing pauses natively on both Google Chirp 3: HD and local Qwen3-TTS without audio stitching.
5. **Natural conversational lead-ins & rhythm.** Keep it to **1–2 short sentences (`<= 320` chars)**, lead with the impact or outcome, end with a clear choice, and use occasional warm transitions (`"Good news..."`, `"Quick check..."`, `"Well, one small catch..."`).
6. **Plain spoken words only — never read URLs, paths, or markdown aloud.** Never put backticks, code fences, file paths, CLI flags, URLs, or stack traces in spoken text. Spell out awkward symbols or acronyms naturally (say `"the billing tests failed on checkout"` instead of `` `cargo test -p billing` failed at `src/checkout.rs:142` ``). Add `--choices` (2–4 short tap labels) for decisions, attach clickable URLs with repeatable `--link "Label=https://..."` (or bare `--link "https://..."`, up to 8 per message), and attach local images/files with repeatable `--attach <PATH>` (up to 4 per message).
7. **Follow voice persona hints when shown.** If `voxloop` prints a `voxloop hint: voice persona (<name>) — <instructions>` line, adopt that voice's writing style, tone, and verbal fillers in your spoken text while keeping the real technical update concise and accurate.

**Before (robotic) vs After (natural):**
- **Before (robotic):** `"The staging deployment has completed and all checks have passed. Please confirm whether I should release to production now or wait. Plan: https://artifacts.example.com/artifacts/release-plan/"`
- **After (natural):** `"Good news... staging's green and all checks passed. Ready to ship to prod, or should we hold?"` *(with `--choices "Ship now,Hold" --link "Release plan=https://artifacts.example.com/artifacts/release-plan/"`)*

Good:
```bash
voxloop ask "Good news... staging's green and all checks passed. Ready to ship to prod, or should we hold?" \
  --choices "Ship now,Hold" \
  --link "Review release plan=https://artifacts.example.com/artifacts/release-plan/" \
  --wait --timeout 12h
```

Bad:
```bash
# Too robotic, too long, contains markdown/code/paths — do NOT do this:
voxloop ask "Ran `cargo test --workspace` and hit panic in `crates/api/src/routes.rs:88` ```error...```"
```

## Background Execution & Closing Open Prompts

When asking a question while remaining responsive in chat:

1. Launch `voxloop ask ... --wait --timeout 12h` as a **background task first** (before writing a long chat reply) so TTS synthesis starts right away (do not block or poll in a loop; wait for completion notification).
   - `voxloop` prints `voxloop: waiting for reply to <id>` to stderr as soon as the prompt is created.
2. Also write the same question concisely in chat (so the user can reply there if at the keyboard).
3. **If the user answers in chat first**, stop the background wait and close the open voice card immediately so it disappears from their phone/desktop queue:
   ```bash
   voxloop done <id>
   ```
4. **If `voxloop ask --wait` returns first**:
   - Exit `0`: stdout contains the user's reply (or JSON with `--json`). Repeat the answer briefly in chat and act on it.
   - Exit `4`: timed out without a reply.
   - Exit `1`: error or message was dismissed.

## Receiving Human-Initiated Voice Instructions (`voxloop listen`)

Any agent session on any host can receive outbound voice commands dispatched by the user (for example, the user speaks *"VoxLoop, add a retry button"* or *"Send this to the billing session: check webhook retries"*), as well as follow-up voice replies sent on any `voxloop notify` card. **Replies to `voxloop notify` cards and direct voice dispatches are only delivered while a listener is armed — leaving your session unarmed causes replies to sit queued unread.**

### Option A: Single-command reply + re-arm (`voxloop notify --listen`, recommended for Antigravity & one-shot harnesses)

Instead of firing two separate background commands (`voxloop notify` + `voxloop listen`), reply and re-arm in **one tool call**:

```bash
voxloop notify --listen "Got it... looking into that now."
```

- Sends the spoken notification first (printing a short status line to **stderr**), then immediately transitions into one-shot JSON dispatch listening (`--listen-timeout 12h` default; pure JSON on **stdout** when the next dispatch arrives).
- **Antigravity:** run in background with `WaitMsBeforeAsync: 500` and `NotificationTimeoutSeconds: 43200`.
- **Exit `0`:** stdout contains pure JSON `{ "peer", "dispatches": [{ "id", "peer", "text", "from_device", "created_at", "attachments" }], "timed_out": false }`.
- **Exit `4`:** `--listen-timeout` elapsed with no dispatches — re-arm immediately with `voxloop listen --timeout 12h --json`.
- Supports all standard `voxloop notify` flags (`--link`, `--attach`, `--voice`, `--speed`, `--name`, `--peer`, `--project`, `--listen-timeout`).

### Option B: Persistent streaming (`voxloop listen --stream`, for Claude Code & OpenCode plugins)

For harnesses that support long-lived streaming monitors, run a single persistent stream instead of re-arming one-shot listeners:

```bash
voxloop listen --stream
```

- Emits one compact **NDJSON** object per line on stdout as each dispatch arrives, auto-reconnects on transient network or server restarts, and **never exits** until `SIGINT` / `SIGTERM` / EOF (`--timeout` is ignored).
- **Claude Code plugin monitor (`integrations/claude-plugin`):** declares a `"when": "always"` monitor (`voxloop-stream`) that runs `voxloop listen --stream` automatically for the lifetime of every session. You can also run `voxloop listen --stream` directly via Claude Code's `Monitor` tool in a session without the plugin.
- **OpenCode v2 native plugin (`integrations/opencode-plugin`, `~/.config/opencode/native/voxloop`):** automatically spawns `voxloop listen --stream` per top-level session and injects each dispatch into the live session via `ctx.session.synthetic`.
- **CRITICAL — never double-listen:** Do **NOT** run a manual `voxloop listen` or `voxloop notify --listen` when a streaming plugin monitor (`voxloop-stream` / OpenCode native plugin / `Monitor` tool) is already active for the same peer. Two concurrent listeners on the same peer will race for dispatches. When a streaming monitor is active, reply with plain `voxloop notify "..."` (or `voxloop ask --wait "..."`).

### Option C: Standalone one-shot listener (`voxloop listen --timeout 12h --json`)

1. **Arm on session start (when no streaming plugin monitor is active):** Launch a standalone listener as a **background task** (never poll in a loop; skip in subagents):
   ```bash
   voxloop listen --timeout 12h --json
   ```
   - **Antigravity:** run in background with `WaitMsBeforeAsync: 500` and `NotificationTimeoutSeconds: 43200`.
   - **Claude Code (without plugin/`Monitor`):** run via `Bash` with `run_in_background: true`.
   - `voxloop listen` registers your auto-detected identity (`peer`, `harness`, `host`, `project`, `session_title`) with the VoxLoop server and long-polls until a voice dispatch arrives or the timeout elapses.
   - **Exit `0`:** stdout contains JSON `{ "peer", "dispatches": [{ "id", "peer", "text", "from_device", "created_at" }], "timed_out": false }` (or plain text lines without `--json`). **Re-arm immediately** (or reply + re-arm with `voxloop notify --listen`).
   - **Exit `4`:** 12-hour timeout elapsed with no dispatches — **re-arm immediately** so the session stays reachable.
   - **Non-zero error:** inspect briefly (e.g., server restart or transient disconnect) and **re-arm** once the server is reachable.
2. **Immediately re-arm AND speak first on every wake:** Whenever a dispatch arrives:
   - **One-shot harnesses (Antigravity, etc.):** Fire `voxloop notify --listen "<short spoken ack>"` in the background as your very first tool call — before writing detailed chat text or starting multi-step work — so TTS synthesis begins immediately and follow-up voice messages are never missed. Keep the confirmation brief and natural (e.g., *"Got it, looking into that now."*, *"On it, updating the config."*, or *"Sounds good, starting the build."*).
   - **Streaming plugin/monitor harnesses (Claude Code / OpenCode):** Fire plain `voxloop notify "<short spoken ack>"` first; do not re-arm manually because the streaming monitor stays open.
   - **Never end a turn unarmed** in a one-shot harness if your previous listener exited. Do not assume `voxloop ask --wait` replaces `voxloop listen` — keep a listener armed alongside normal work.
   - **Update by voice first on completion or blockers:** Fire a concise `voxloop notify` (or `voxloop notify --listen` / `voxloop ask --wait`) first, then write the detailed findings in chat.
3. Inspect all currently routable sessions (standalone `voxloop` listeners plus any optional local `agent-bus` peers on the server host):
   ```bash
   voxloop sessions
   voxloop sessions --json
   ```

### Image & File Attachments (Outbound & Inbound)

- **Sending attachments (`--attach <PATH>`):** Pass repeatable `--attach <PATH>` on `voxloop notify` or `voxloop ask` (up to **4** local images/files per message). Images render inline with click-to-lightbox directly inside Milan's VoxLoop thread.
  ```bash
  voxloop notify "Here's the updated dashboard preview." \
    --attach /path/to/desktop-view.png \
    --attach /path/to/mobile-view.png
  ```
- **Receiving attachments:** Dispatches and prompt replies may include screenshots in `attachments[].local_path` (downloaded automatically into the local cache by `voxloop listen`).
- When a message arrives via `agent-bus` with a `[Screenshot attachment: ...]` line, inspect the listed local path directly if it exists on your host, or fetch it remotely with `voxloop attachment <id>` (prints the downloaded absolute file path).
- Inspect attached images directly with your file/image reading tool before replying.
- Keep your spoken reply concise — summarize what you see rather than reciting raw file paths.

## Relaying Instructions to Other Agents

If a voice instruction is meant for another agent or needs delegation to a specialist:

- **Within the same harness**: Prefer your harness's native agent/subagent messaging (e.g. Antigravity or Claude Code subagents and peer messaging tools) so work stays tracked inside the active conversation hierarchy.
- **Across different harnesses on the same host (optional)**: If `agent-bus` is installed locally, you can check live peers with `agent-bus list --json` and relay cleanly with `agent-bus send <peer> --from <your-peer> --stdin --json`. Never assume `agent-bus` is present — VoxLoop itself is fully standalone via `voxloop listen`.

## Remote browser open (`voxloop open`)

- **Explicit opt-in ONLY — NEVER auto-open URLs unsolicited.**
- **Default to `--link "Label=URL"`** on `voxloop notify` / `voxloop ask` so the user clicks when ready.
- Only run `voxloop open <url>` when the user **explicitly asks** (*"open it in my browser"*, *"pop that open on Windows"*) OR **confirms** after you ask (*"want me to open that in your browser?"*).
- Strictly `http://` and `https://` URLs only (all other schemes are rejected at every layer).
- Target device selection via `--device`:
  - `active` *(default)* — most recently active device (last reply, dispatch, active speaker, or connected client)
  - `tv` | `windows` | `linux` | `macos` | `android` — most recently active/connected device on that platform
  - `<device_id>` or custom device name (e.g. `"Living Room"`, `"Bedroom"`) — exact ID or case-insensitive device label match
- Optional `--label "<short label>"` sets the prompt/notification label (e.g., for mobile push or Notify-only mode).

```bash
voxloop open "https://artifacts.example.com/artifacts/release-plan/" \
  --device active \
  --label "Release plan"
```

## Remote TV browser control (`voxloop tv`)

When the user has paired an Android TV or Fire OS companion device (or asks to open/control a page on their TV):

- **Explicit opt-in ONLY** for opening URLs (`voxloop tv open`), just like `voxloop open`.
- Target defaults to `--device tv` (most recently active TV), or pass `--device "<TV Name>"` / `--device <device_id>` (e.g. `--device "Living Room"` or `--device "Bedroom"`).

```bash
# List paired TV devices and their custom names
voxloop tv devices

# Open a URL on the default TV or a specific named TV
voxloop tv open "https://artifacts.example.com/artifacts/release-plan/" --label "Release plan"
voxloop tv open "https://example.com" --device "Bedroom"

# Scroll, zoom, navigate, click, or type into focused inputs
voxloop tv scroll down --amount 0.8
voxloop tv scroll up
voxloop tv scroll top
voxloop tv zoom in
voxloop tv zoom set 125
voxloop tv back
voxloop tv reload
voxloop tv click "Continue"
voxloop tv type "search query" --submit
# Switch TV picture preset (standard, tv-range, soft, vivid, cycle) or adjust 6-channel ColorMatrix controls
voxloop tv display soft
voxloop tv display --contrast 1.1 --warmth 12 --black-level 8 --white-level 245

voxloop tv home
```

## Remote desktop window control (`voxloop window`)

When the user asks to list windows/monitors, focus, minimize, maximize, close windows, launch an app, or capture a screenshot on their Linux desktop (running the VoxLoop desktop app):

- **Explicit opt-in ONLY** — only run `voxloop window` when the user asks (never close or disrupt windows unsolicited).
- Target defaults to `--device linux`, or pass `--device <device_id>` / custom device name.
- **Monitor discovery & pointer-independent monitor screenshots:** Run `voxloop window monitors` to list connected displays (output name like `DP-2` / `HDMI-A-1`, geometry `WxH+X+Y`, orientation `portrait` / `landscape`, scale, model, with `*` marking the active monitor). Use `voxloop window screenshot --monitor <SELECTOR>` (output name, `portrait` / `vertical` / `landscape`, geometry like `2160x3840`, 1-based index, or model substring) to capture a specific monitor completely independent of mouse pointer position via KWin `ScreenShot2.CaptureScreen` on KDE Plasma 6 (packaged `.deb`/`.rpm`), X11 `import -crop`, or wlroots Wayland `grim -o`. Bare `--monitor` captures the monitor currently under the pointer.
- **Stable window-ID targeting:** `screenshot <query>`, `focus`, `minimize`, `maximize`, and `close` all accept either a title/app query **or** a stable window ID from `voxloop window list` (e.g. KWin `{uuid}` with or without braces, or X11 `0x...` hex ID). Prefer the stable window ID for browser windows or apps whose tab title changes during navigation.
- **Background capture without focus stealing & platform limitations:**
  - **KDE Plasma 6 (Wayland & X11, `.deb`/`.rpm` package):** The packaged desktop app registers `X-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2` and captures targeted windows (and named monitors) directly from KWin in the background with **no focus change or window raising** (even if occluded behind other windows).
  - **X11 (without KWin `ScreenShot2`):** Captures windows directly via `import -window <id>` and specific monitors via `import -crop` with no focus change.
  - **Limitations:** Minimized Wayland windows (whose surfaces are unmapped by KWin) or unprivileged dev/non-KDE Wayland binaries fall back to briefly activating the window, capturing strictly active-window mode, and restoring the previously active window, desktop, and minimized state. Targeted `--monitor <SELECTOR>` capture requires KWin `ScreenShot2` (packaged KDE Plasma 6), X11, or wlroots `grim` (non-interactive per-output capture is not available on GNOME Wayland). The result message (and `--json` output) states which capture path was used.

```bash
# List open windows on the desktop (prints STATE, APP, TITLE, and stable ID)
voxloop window list

# List connected monitors (prints STATE, NAME, GEOMETRY, ORIENTATION, SCALE, MODEL)
voxloop window monitors

# Minimize or restore all windows
voxloop window minimize-all
voxloop window restore-all

# Focus, minimize, maximize, or gracefully close by app/title query OR stable window ID
voxloop window focus firefox
voxloop window focus '{12345678-1234-5678-9abc-def012345678}'   # KWin {uuid} (braces optional)
voxloop window minimize konsole
voxloop window maximize 0x04a00007                               # X11 hex window ID
voxloop window close spotify

# Launch a desktop application
voxloop window launch dolphin

# Capture a screenshot on the desktop (downloads to local cache and prints its file path)
voxloop window screenshot                                        # current pointer monitor
voxloop window screenshot --monitor DP-2                         # specific monitor by output name (pointer-independent)
voxloop window screenshot --monitor portrait                     # specific monitor by orientation (or vertical / landscape)
voxloop window screenshot --monitor 2160x3840                    # specific monitor by geometry (or 1-based index / model)
voxloop window screenshot --active                               # currently active window
voxloop window screenshot --full                                 # all monitors
voxloop window screenshot firefox                                # by title/app query (background capture when supported)
voxloop window screenshot '{12345678-1234-5678-9abc-def012345678}' # by stable window ID (ideal for changing browser tabs)
```

## Common Commands

```bash
# Ask and wait with quick choices, link, and attached screenshot (prints reply to stdout on exit 0; exit 4 on timeout)
voxloop ask "Two migration tests failed on staging. Should I roll back or inspect first?" \
  --choices "Roll back,Inspect first" \
  --link "Migration report=https://artifacts.example.com/artifacts/migration-report/" \
  --attach /path/to/failure-diff.png \
  --wait --timeout 12h

# Fire-and-forget voice notification with clickable links and inline image attachments (repeatable --link / --attach; exits 0 immediately)
voxloop notify "Production build finished and passed smoke checks." \
  --link "Build log=https://example.com/builds/42" \
  --attach /path/to/smoke-test.png

# Reply by voice AND immediately re-arm 12h one-shot JSON listener in ONE command (Antigravity / one-shot harnesses)
voxloop notify --listen "Got it... kicking off the build now."

# Close an open prompt after the user answered in chat
voxloop done msg-01J...

# Listen for human-initiated voice instructions (one-shot JSON vs persistent NDJSON stream)
voxloop listen --timeout 12h --json
voxloop listen --stream
voxloop sessions

# List available voice presets and override a session's voice, speed, or friendly callsign
voxloop voices
voxloop notify --voice us_deep_male --speed 1.15 "Switched to a faster baritone voice for this session."
voxloop listen --name Atlas --timeout 12h --json
voxloop notify --name Atlas "Got it, I'll go by Atlas from now on."

# Inspect open prompts or current auto-detected identity & voice
voxloop list
voxloop whoami

# Open an http(s) URL in the user's browser (ONLY when explicitly requested or confirmed)
voxloop open "https://artifacts.example.com/artifacts/release-plan/" --device windows --label "Release plan"

# Download an attached screenshot by ID and print its local path
voxloop attachment att-01J...

# Configure server URL and optional bearer token (stored with 0600 permissions)
voxloop config set --server https://voice.example.ts.net --token <token>
voxloop config show
```

## Notes for Multi-Agent Sessions

- `voxloop` automatically detects your harness (`agy`, `claude`, `opencode`, `hermes`), git worktree project name, host, and session title, and assigns a stable voice per agent peer (or uses the server's configured main voice).
- **Per-session custom voice:** If the user asks you to use a different voice for this session (e.g., *"use a female voice from now on"* or *"switch to Late-Night Baritone"*), run `voxloop voices` to see the live preset IDs, pick the matching preset ID, and pass `--voice <preset_id>` on all subsequent `voxloop ask` and `voxloop notify` calls in this session.
- **Per-message speech speed:** Pass `--speed <0.75..1.50>` (e.g., `--speed 1.15`) on `voxloop ask` or `voxloop notify` to override the voice's configured speed for that message.
- **Friendly callsign (`--name <NAME>`):** Optional on `voxloop ask`, `voxloop notify`, and `voxloop listen`. If the user asks you by voice to change your name (e.g., *"Call yourself Atlas from now on"*), pass `--name Atlas` immediately on your reply and re-armed `voxloop listen` so the Sessions tab, intro announcements, and voice routing update right away.
- Override peer/project only when needed with `--peer <name>` or `--project <name>`.
- For piped input, pass `-` or `--stdin` (e.g. `printf 'Ready to ship?' | voxloop ask --stdin --wait`).
