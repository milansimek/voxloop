# VoxLoop Native Plugin for OpenCode v2

Stream hands-free voice instructions from [VoxLoop](https://voxloop.sh) directly into live **OpenCode v2** (`@opencode/plugin` 2.x) sessions with zero re-arming and automatic process lifecycle management.

## How It Works

1. Subscribes to OpenCode session lifecycle events (`ctx.event.subscribe()`).
2. Spawns one persistent `voxloop listen --stream` child process per active top-level session (skipping child subagent sessions), passing `OPENCODE=1` and `OPENCODE_SESSION_ID=<sessionID>` so `voxloop` registers the exact session and shares sticky `--peer` routing with agent commands.
3. Reads NDJSON lines from stdout across arbitrary chunk boundaries, deduplicates dispatch IDs across reconnects, formats the spoken text and any downloaded attachment paths, and injects each voice instruction directly into the live session via `ctx.session.synthetic({ ..., resume: true })`.
4. Automatically restarts `voxloop listen --stream` with bounded exponential backoff if it exits unexpectedly while the session is open, and terminates child processes cleanly on `session.deleted` or plugin shutdown.

## Prerequisites

- **VoxLoop CLI** (`voxloop`) installed on `PATH` (or `~/.local/bin/voxloop` / `~/.cargo/bin/voxloop`, or overridden via `VOXLOOP_BIN`) and configured:

  ```bash
  voxloop config set --server https://voice.example.ts.net --token your-bearer-token
  voxloop sessions
  ```

- **OpenCode v2** (`@opencode/plugin` 2.0.26+).

## Installation

Copy or symlink this directory into `~/.config/opencode/native/voxloop`:

```bash
mkdir -p ~/.config/opencode/native
cp -r /path/to/voxloop/integrations/opencode-plugin ~/.config/opencode/native/voxloop
# Or symlink for development:
# ln -s /path/to/voxloop/integrations/opencode-plugin ~/.config/opencode/native/voxloop
```

Register the plugin in `~/.config/opencode/opencode.json`:

```json
{
  "plugins": [
    "file:///home/<user>/.config/opencode/native/voxloop"
  ]
}
```

Restart OpenCode and verify your session appears as listening:

```bash
voxloop sessions
```

## Replying by Voice

This plugin handles **inbound** voice dispatches continuously. To speak back to the user or ask a follow-up question, the OpenCode agent continues using the standard `voxloop` CLI:

```bash
voxloop notify "Build is green. Ready for review."
voxloop ask --wait --choices "Merge,Hold" "Should I merge the branch now?"
```

## Running Unit Tests

Uses Node's built-in `node:test` runner with zero external dependencies (Node 22+):

```bash
node --test tests/plugin.test.mjs
```
