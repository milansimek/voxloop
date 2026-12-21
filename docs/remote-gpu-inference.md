# Remote GPU Inference Sidecars (CUDA Whisper STT + Qwen3-TTS)

VoxLoop ships with fast CPU-friendly local speech models out of the box (**Parakeet TDT 0.6B v3** for STT and **Kokoro-82M Q8** for TTS). If you have a dedicated Linux machine with an NVIDIA GPU on your LAN or Tailscale tailnet — even a modest **6 GB GTX 1660 Super or RTX 2060** — you can offload both **Whisper Large v3 Turbo STT** and **Qwen3-TTS** to it while keeping `voxloop-server` right where it is.

## Why Split Inference?

```mermaid
flowchart LR
  subgraph Main["Main Workstation / VPS (voxloop-server)"]
    SRV["voxloop-server :8787\nSQLite WAL · SSE · Web Push · Router"]
    FALLBACK["Local Fallback\nParakeet v3 ONNX (STT)\nKokoro-82M (TTS)"]
    SRV --> FALLBACK
  end

  subgraph GPU["Dedicated GPU Host (100.64.0.10 / gpu-box.example.ts.net)"]
    WHISPER["Whisper Large v3 Turbo\nCUDA int8_float32 :8790\n~1.0 GiB VRAM · ~580 ms"]
    QWEN["Qwen3-TTS (qwentts.cpp)\nCUDA 1.7B Q4_K_M :8789\n~2.8 GiB VRAM · ~0.7–1.0 s"]
  end

  SRV <-->|"Tailscale / LAN (~1 ms RTT)\nPOST /v1/audio/transcriptions"| WHISPER
  SRV <-->|"Tailscale / LAN (~1 ms RTT)\nPOST /v1/audio/speech"| QWEN
```

Keeping `voxloop-server` on your primary workstation or VPS and moving only the heavy speech models to a GPU sidecar gives you:

- **Zero client reconfiguration:** Desktop tray apps, Android companion apps, PWAs, TV remotes, and `voxloop` CLI agents keep talking to the exact same HTTPS URL.
- **Zero state migration:** SQLite WAL history, active-speaker leases, Web Push subscriptions, attachments, and SSE streams remain untouched.
- **Automatic offline resilience:** If the GPU box sleeps, reboots, or loses power, `voxloop-server` transparently falls back to in-process **Parakeet v3** after `STT_TIMEOUT_SECS` instead of dropping your voice reply.
- **Sub-millisecond transport overhead:** Over WireGuard/Tailscale or gigabit LAN, the HTTP round-trip is ~1 ms — negligible next to GPU inference time.

---

## 6 GB GPU VRAM Budget (Side-by-Side Coexistence)

Both sidecars stay resident in VRAM simultaneously on a single **6 GB GPU** with comfortable headroom:

| Component | Quantization / Precision | Typical Latency | Steady-State VRAM |
|---|---|---|---:|
| **Whisper Large v3 Turbo** (`faster-whisper` / CTranslate2) | `int8_float32` (Turing) / `int8_float16` (Ampere+) | ~580 ms (short clip) | ~1.0 GiB |
| **Qwen3-TTS 1.7B-Base** (`qwentts.cpp` + 12Hz Tokenizer Q8_0) | `Q4_K_M` talker + `Q8_0` codec | ~0.7–1.0 s / clip | ~2.8 GiB |
| **Combined GPU compute** | Both resident | — | **~3.8 GiB** |
| **With desktop compositor** (optional X11/Wayland session) | — | — | **~4.3 GiB** |
| **Free headroom on 6 GB card** (e.g. GTX 1660 Super / RTX 2060) | — | — | **>1.4 GiB free** |

---

## 1. Remote CUDA Whisper Large v3 Turbo STT

The reference OpenAI-compatible sidecar lives in [`scripts/sidecars/whisper-stt/server.py`](../scripts/sidecars/whisper-stt/server.py).

### Key Optimizations

- **Single-encoder-pass pipeline:** Standard `faster-whisper` runs the encoder twice when `language` is omitted (once to detect language, again to transcribe). `server.py` encodes clips ≤ 29.5 s **once**, runs `detect_language` directly on the cached encoder output, and decodes with `beam_size=5`, repetition-loop protection, and silence hallucination suppression.
- **Fast-path WAV decode:** `voxloop-server` encodes 16 kHz mono PCM16 WAV in pure Rust and sends it directly; `server.py` parses PCM16 WAV with Python's stdlib `wave` module without spinning up PyAV/FFmpeg.
- **`int8_float32` for Turing / GTX 16-series GPUs:** GTX 1660 / 1660 Super (`sm_75` without FP16 Tensor Cores) fall back to slow emulated paths with `int8_float16` (~2.1 s per utterance). Switching to `WHISPER_COMPUTE_TYPE=int8_float32` cuts inference to **~580 ms** at **~1.0 GiB VRAM**. On Ampere / Ada / Hopper GPUs (RTX 30/40/50), you can set `WHISPER_COMPUTE_TYPE=float16` or `int8_float16`.
- **Automatic Dictionary & Session Prompt Biasing:** On every utterance, `voxloop-server` automatically synthesizes a compact Whisper `prompt` (capped at 650 chars / ~160 tokens, stripping machine-generated hex session IDs) from:
  1. Active coding session nicknames, titles, and project names
  2. Enabled entries in **Settings → Dictionary**
  3. Optional built-in developer vocabulary
- **Transparent Local Fallback:** If `STT_BASE_URL` is unreachable, returns a non-2xx error, or exceeds `STT_TIMEOUT_SECS` (default `15`), `voxloop-server` logs a warning and falls back automatically to local **Parakeet TDT 0.6B v3**.

### Setup on the GPU Host (with `uv`)

```bash
mkdir -p ~/.local/share/voxloop/whisper-stt/models
cp scripts/sidecars/whisper-stt/server.py ~/.local/share/voxloop/whisper-stt/server.py
cd ~/.local/share/voxloop/whisper-stt

uv venv --python 3.12 .venv
uv pip install --python .venv/bin/python \
  faster-whisper==1.2.1 \
  ctranslate2 \
  av==15.1.0 \
  fastapi \
  uvicorn \
  python-multipart \
  nvidia-cublas-cu12 \
  nvidia-cudnn-cu12 \
  nvidia-cuda-nvrtc-cu12
```

Pre-download the CTranslate2 model locally (optional — or set `WHISPER_MODEL=Systran/faster-whisper-large-v3-turbo` to auto-fetch on first boot):

```bash
.venv/bin/python -c '
from huggingface_hub import snapshot_download
snapshot_download(
    "Systran/faster-whisper-large-v3-turbo",
    local_dir="models/large-v3-turbo",
)
'
```

### Install as a `systemd --user` Service

Copy [`scripts/sidecars/whisper-stt/voxloop-whisper-stt.service.example`](../scripts/sidecars/whisper-stt/voxloop-whisper-stt.service.example) to `~/.config/systemd/user/voxloop-whisper-stt.service`, replace `100.64.0.10` with your GPU host's Tailscale or LAN IP, and enable it:

```bash
mkdir -p ~/.config/systemd/user
cp scripts/sidecars/whisper-stt/voxloop-whisper-stt.service.example \
  ~/.config/systemd/user/voxloop-whisper-stt.service

# Edit WHISPER_STT_HOST (and python3.12 in LD_LIBRARY_PATH if needed)
systemctl --user daemon-reload
systemctl --user enable --now voxloop-whisper-stt.service

# Ensure user services survive reboot / logout
sudo loginctl enable-linger "$USER"
```

Verify from the server host:

```bash
curl -s http://100.64.0.10:8790/health
# {"ok":true,"model":"whisper-large-v3-turbo","compute_type":"int8_float32","device":"cuda"}
```

### Cloud STT Alternative (2-Line Setup)

Don't have a spare GPU? Point `voxloop-server` at any OpenAI-compatible transcription API (such as OpenAI `gpt-4o-transcribe`) in `~/.config/voxloop/server.env` — you still get automatic Dictionary + active-session prompt biasing and automatic fallback to local Parakeet v3 if the network drops:

```dotenv
STT_BASE_URL=https://api.openai.com
STT_MODEL=gpt-4o-transcribe
STT_API_KEY=sk-...
```

*(Note: `voxloop-server` normalizes `STT_BASE_URL` automatically, so both `https://api.openai.com` and `https://api.openai.com/v1` work.)*

---

## 2. Remote CUDA Qwen3-TTS (`qwentts.cpp`)

For high-clarity neural voices with fast local GPU synthesis, run `qwentts.cpp`'s native `tts-server` behind an OpenAI-compatible `/v1/audio/speech` wrapper on port `8789`.

### Building `qwentts.cpp` with Native CUDA

Clone and compile [`qwentts.cpp`](https://github.com/ServeurpersoCom/qwentts.cpp) with `-DGGML_CUDA=ON`:

```bash
git clone --recurse-submodules https://github.com/ServeurpersoCom/qwentts.cpp.git
cd qwentts.cpp
```

- **Ampere / Ada / Hopper GPUs (RTX 30/40/50):**
  ```bash
  cmake -B build -DGGML_CUDA=ON
  cmake --build build --target tts-server -j"$(nproc)"
  ```
- **Turing GTX 16-series GPUs without Tensor Cores (e.g. GTX 1650 / 1660 Super):**
  Force MMQ (integer quantized matrix multiplication) kernels on `sm_61` virtual PTX to avoid slow FP16 paths — this brings `1.7B-Base Q4_K_M` synthesis down to **~0.7–1.0 s per clip**:
  ```bash
  cmake -B build \
    -DGGML_CUDA=ON \
    -DCMAKE_CUDA_ARCHITECTURES="61-virtual" \
    -DGGML_CUDA_FORCE_MMQ=ON
  cmake --build build --target tts-server -j"$(nproc)"
  ```

Copy `build/bin/tts-server` and its shared `libggml*.so*` libraries into `~/.local/share/voxloop/qwen3-tts/bin/`, and place your quantized GGUF models in `~/.local/share/voxloop/qwen3-tts/models/`:

- `qwen-talker-0.6b-base-Q4_K_M.gguf` (fastest, smallest footprint)
- `qwen-talker-1.7b-base-Q4_K_M.gguf` (richest prosody and clarity)
- `qwen-tokenizer-12hz-Q8_0.gguf` (12 Hz speech codec)

### Live `0.6B-Base` ↔ `1.7B-Base` Switching & `1.7B-VoiceDesign` Custom Personas

- **Live Model Switcher:** Your OpenAI-compatible TTS sidecar can supervise `tts-server` on loopback (`127.0.0.1:18789`), persist the active model choice (`qwen3-tts-12hz-0.6b-base` or `qwen3-tts-12hz-1.7b-base`) in `active_model.txt`, and hot-swap models cleanly from **VoxLoop Settings → Voices & Routing** without restarting `voxloop-server`.
- **Custom Persona Workflow (`1.7B-VoiceDesign`):**
  1. Run `Qwen3-TTS-12Hz-1.7B-VoiceDesign` offline once with a natural-language voice description (accent, pitch, pacing, tone) to generate a clean 5–10 s reference WAV clip and its exact transcript.
  2. Save the reference WAV + transcript in `~/.local/share/voxloop/qwen3-tts/voices/`.
  3. Register it as a locked ICL speaker voice (`POST /v1/audio/voices` with `ref_text`) in your `0.6B-Base` / `1.7B-Base` sidecar so every live agent announcement synthesizes in sub-second time with that exact persona.

### Install as a `systemd --user` Service

Copy [`scripts/sidecars/qwen3-tts/voxloop-qwen3-tts.service.example`](../scripts/sidecars/qwen3-tts/voxloop-qwen3-tts.service.example) to `~/.config/systemd/user/voxloop-qwen3-tts.service`, set `BIND_HOST` to your GPU host's Tailscale/LAN IP (`100.64.0.10`), and enable it:

```bash
mkdir -p ~/.config/systemd/user
cp scripts/sidecars/qwen3-tts/voxloop-qwen3-tts.service.example \
  ~/.config/systemd/user/voxloop-qwen3-tts.service

systemctl --user daemon-reload
systemctl --user enable --now voxloop-qwen3-tts.service
sudo loginctl enable-linger "$USER"
```

---

## 3. Configure `voxloop-server` (`server.env`)

On the host running `voxloop-server`, add the remote GPU endpoints to `~/.config/voxloop/server.env` (replace `100.64.0.10` with your GPU host's Tailscale IP or MagicDNS name such as `gpu-box.example.ts.net`):

```dotenv
# Remote CUDA Whisper Large v3 Turbo STT (automatic fallback to local Parakeet v3)
STT_BASE_URL=http://100.64.0.10:8790
STT_MODEL=whisper-large-v3-turbo
# STT_API_KEY=                   # Leave unset for private Tailscale/LAN sidecars; set for cloud APIs
STT_TIMEOUT_SECS=15

# Remote CUDA Qwen3-TTS via OpenAI-compatible /v1/audio/speech
TTS_PROVIDER=openai_compat
TTS_BASE_URL=http://100.64.0.10:8789
```

Restart `voxloop-server` to pick up the configuration:

```bash
systemctl --user restart voxloop-server
```

You can confirm active engines immediately in the startup logs (`journalctl --user -u voxloop-server -n 30`) or via `GET /api/health`.
