# VoxLoop Platform Plugin for Hermes Agent

Talk to [Hermes Agent](https://hermes-agent.nousresearch.com) hands-free over a self-hosted **VoxLoop** voice server — with zero extra Python dependencies (uses `httpx`, already installed with Hermes).

## Features

- **Routable Hermes session**: automatically registers as a `hermes` session in VoxLoop and refreshes on a 60-second heartbeat so you can address it by voice from any VoxLoop client.
- **Inbound dispatches + attachments**: long-polls `GET /api/v1/voice/sessions/{peer}/wait` and forwards transcripts and downloaded attachments directly to the Hermes gateway.
- **Spoken TTS replies + link cards**: cleans markdown and code fences for natural speech synthesis and extracts up to 4 HTTP(S) URLs into clickable VoxLoop link buttons.
- **Non-blocking Ask cards**: renders Hermes `clarify` prompts and exec-approval requests as interactive VoxLoop `ask` cards with tappable choices or voice replies.
- **Cron voice delivery**: includes a standalone sender so scheduled Hermes cron jobs can speak updates aloud via `deliver="voxloop"`.

## Installation

Copy this plugin directory into your Hermes plugins folder:

```bash
mkdir -p ~/.hermes/plugins/voxloop
cp plugin.yaml __init__.py adapter.py ~/.hermes/plugins/voxloop/
```

Validate the plugin manifest and registration:

```bash
hermes plugins validate ~/.hermes/plugins/voxloop
```

Enable the plugin:

```bash
hermes plugins enable voxloop
```

## Configuration

Add your VoxLoop server settings to `~/.hermes/.env` (keep `chmod 600 ~/.hermes/.env`):

```env
VOXLOOP_SERVER_URL=https://voice.example.ts.net
VOXLOOP_TOKEN=your-bearer-token
VOXLOOP_PEER=hermes-workstation
VOXLOOP_TITLE=Hermes
# Optional: override the server-assigned voice ID
# VOXLOOP_VOICE=af_heart
# Optional: default peer for cron delivery (defaults to VOXLOOP_PEER)
# VOXLOOP_HOME_CHANNEL=hermes-workstation
```

Alternatively, configure the same fields under `platforms.voxloop` in `~/.hermes/config.yaml` (environment variables take precedence over YAML):

```yaml
platforms:
  voxloop:
    enabled: true
    server_url: https://voice.example.ts.net
    peer: hermes-workstation
    title: Hermes
```

Restart the Hermes gateway to connect:

```bash
systemctl --user restart hermes-gateway.service
```

Verify the session is registered and listening:

```bash
voxloop sessions
```

## Cron Delivery Example

Once `VOXLOOP_SERVER_URL` is configured, Hermes cron jobs can deliver spoken updates directly to VoxLoop:

```text
Create a daily 8am cron job that summarizes my calendar and delivers to voxloop.
```

Cron jobs target `VOXLOOP_HOME_CHANNEL` (falling back to `VOXLOOP_PEER` / `hermes-<hostname>`).

## Running Unit Tests

```bash
python3 -m unittest discover -s tests -v
```
