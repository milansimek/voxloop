# VoxLoop Plugin for Claude Code

Stream hands-free voice instructions from [VoxLoop](https://voxloop.sh) directly into your live **Claude Code** session with zero re-arming and no background command timeout.

## How It Works

This plugin declares a persistent `"when": "always"` monitor in [`monitors/monitors.json`](monitors/monitors.json) that Claude Code arms automatically at session start (and on `/reload-plugins`):

1. Resolves the `voxloop` binary from `PATH` (falling back to `~/.local/bin/voxloop` and `~/.cargo/bin/voxloop`).
2. Runs `exec "$BIN" listen --stream` for the full lifetime of the Claude Code session.
3. Emits one NDJSON line per inbound voice dispatch on stdout, which Claude Code delivers to the active session as a `<task_notification>` event.
4. Tears down the monitor automatically when the Claude Code session ends — no manual `voxloop listen` loops, no 30-minute cap, and no orphan processes.

## Prerequisites

- **VoxLoop CLI** (`voxloop`) installed and configured with your server URL and token:

  ```bash
  voxloop config set --server https://voice.example.ts.net --token your-bearer-token
  voxloop sessions
  ```

- **Claude Code** with plugin monitors support (`2.1.332` or newer).

## Usage

### Run for a single session

```bash
claude --plugin-dir /path/to/voxloop/integrations/claude-plugin
```

### Install for persistent local use

Copy or symlink the plugin directory into a stable local path and load it via `--plugin-dir` (or register it in your Claude Code plugin marketplace/settings):

```bash
mkdir -p ~/.local/share/claude-plugins
cp -r /path/to/voxloop/integrations/claude-plugin ~/.local/share/claude-plugins/voxloop
claude --plugin-dir ~/.local/share/claude-plugins/voxloop
```

To verify the plugin manifest and monitors file with Claude Code:

```bash
claude plugin validate /path/to/voxloop/integrations/claude-plugin
```

## Replying by Voice

This plugin handles **inbound** voice dispatches continuously. To speak back to the user or ask a follow-up question, Claude Code continues using the standard `voxloop` CLI:

```bash
voxloop notify "Tests passed. Ready to deploy when you are."
voxloop ask --wait --choices "Deploy,Wait" "Should I roll out to staging now?"
```

Because the persistent monitor is always listening, the agent does **not** need to run `voxloop listen` after replying.
