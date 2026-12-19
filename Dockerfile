# syntax=docker/dockerfile:1

# Stage 1: Build Svelte 5 PWA static bundle
FROM node:22-trixie-slim AS web-builder
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

# Stage 2: Compile voxloop-server and voxloop (Rust 2024 edition)
FROM rust:1-trixie AS rust-builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/core ./crates/core
COPY crates/server ./crates/server
COPY crates/voxloop ./crates/voxloop
RUN cargo build --release --bin voxloop-server --bin voxloop

# Stage 3: Minimal Debian runtime with embedded PWA + ffmpeg (for STT decode)
FROM debian:trixie-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates \
      curl \
      ffmpeg \
      libstdc++6 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --home-dir /home/voxloop voxloop \
    && mkdir -p /data /srv/voxloop/web \
    && chown -R voxloop:voxloop /data /srv/voxloop

COPY --from=rust-builder /src/target/release/voxloop-server /usr/local/bin/voxloop-server
COPY --from=rust-builder /src/target/release/voxloop /usr/local/bin/voxloop
COPY --from=web-builder /src/web/dist /srv/voxloop/web/dist
COPY assets/voice-previews /srv/voxloop/assets/voice-previews

ENV VOXLOOP_BIND=0.0.0.0:8787 \
    VOXLOOP_DATA_DIR=/data \
    VOXLOOP_WEB_DIR=/srv/voxloop/web/dist \
    TTS_PROVIDER=local_kokoro \
    TTS_INTRO_VOICE=bf_emma \
    TTS_LEAD_IN_MS=500

USER voxloop
WORKDIR /data
VOLUME ["/data"]
EXPOSE 8787

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
  CMD curl -fsS http://127.0.0.1:8787/api/v1/voice/health >/dev/null || exit 1

ENTRYPOINT ["/usr/local/bin/voxloop-server"]
CMD ["serve"]
