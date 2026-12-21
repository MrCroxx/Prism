# Stage 1: Build Frontend (React + TypeScript + Vite)
FROM node:24-slim AS web-builder
WORKDIR /app/web
RUN corepack enable && corepack prepare pnpm@11 --activate
COPY web/package.json web/pnpm-lock.yaml* web/pnpm-workspace.yaml* ./
RUN pnpm install --frozen-lockfile || pnpm install
COPY web/ ./
RUN pnpm build

# Stage 2: Build Rust Backend
FROM rust:1-bookworm AS rust-builder
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    libssl-dev \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock* ./
COPY crates/ ./crates/
RUN cargo build --release --bin prism-server

# Stage 3: Production Runtime (Docker-first, zero-config FFmpeg + VA-API + NVIDIA runtime ready)
FROM ubuntu:24.04 AS runtime

ENV DEBIAN_FRONTEND=noninteractive \
    PRISM_BIND=0.0.0.0:8096 \
    PRISM_DATA_DIR=/data \
    PRISM_CACHE_DIR=/cache \
    PRISM_WEB_DIR=/app/web \
    PRISM_HW_ACCEL=auto \
    NVIDIA_VISIBLE_DEVICES=all \
    NVIDIA_DRIVER_CAPABILITIES=compute,video,utility \
    RUST_LOG=prism_server=info,prism_scanner=info,prism_media=info,tower_http=info

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    ffmpeg \
    libva2 \
    libva-drm2 \
    mesa-va-drivers \
    intel-media-va-driver \
    vainfo \
    fonts-noto-cjk \
    fonts-dejavu-core \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=rust-builder /app/target/release/prism-server /usr/local/bin/prism-server
COPY --from=web-builder /app/web/dist /app/web

RUN mkdir -p /data /cache /media

VOLUME ["/data", "/cache"]
EXPOSE 8096

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["prism-server", "--healthcheck"]

ENTRYPOINT ["prism-server"]
