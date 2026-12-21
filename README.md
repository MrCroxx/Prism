<p align="center">
  <img src="docs/assets/logo.svg" alt="Prism Logo" width="88" height="88" />
</p>

<h1 align="center">Prism</h1>

<p align="center">
  A modern, Docker-first, self-hosted media server built with <strong>Rust</strong> and <strong>React + TypeScript</strong>.
</p>

## Highlights

- **Unified Smart Library & Folder-First Browsing**: Browse all authorized media sources in one clean view (or filter by source / drill into nested folders). Single-file release folders automatically unwrap into playable cards; multi-episode directories stay neatly grouped.
- **Bilingual Titles & Clear Version Differentiation**: Automatically extracts Chinese + English/original titles and structured version cues (Director's Cut, Extended, IMAX, REMUX, WEB-DL, DV/HDR, release group, size) without merging distinct versions. Colliding same-title cards highlight their exact differences automatically, and admins can customize bilingual titles or version notes in SQLite without touching media files.
- **Restraint-First Metadata**: Only auto-applies TMDB/Bangumi/local `.nfo` metadata on high-confidence matches; ambiguous matches go to a review queue; unmatched files remain clean with real `ffprobe` specs and extracted thumbnails—never polluted with false posters.
- **Zero-Config Hardware Transcoding & Blu-ray MPLS**: Bundles FFmpeg in Docker and auto-probes available acceleration (NVIDIA NVENC/NVDEC, VA-API, QSV, VideoToolbox, or multi-threaded CPU fallback) at startup. Parses Blu-ray `BDMV` playlists and chapters cleanly.
- **Safari & Mobile-First Custom Player**: Uses `hls.js` + ManagedMediaSource with `hvc1` HEVC remuxing, custom viewport fullscreen & PWA standalone mode, touch gestures, trickplay previews, and client-side ASS (`jassub` + embedded/fallback fonts), Blu-ray PGS, and dual-subtitle rendering.
- **Multi-User Isolation & Strict Read-Only Mounts**: Per-user library ACLs enforced across browsing, search, streaming, thumbnails, and metadata. Prism **never** writes to your media directories—all state lives in dedicated `/data` and `/cache` volumes.

## Quick Start (Docker)

1. Copy the override template and point it at your read-only media directories:

   ```bash
   cp docker-compose.override.example.yml docker-compose.override.yml
   ```

2. Build and start Prism:

   ```bash
   docker compose up -d --build
   ```

3. Open `http://localhost:8096` to create the initial admin account and add your mounted read-only media libraries (e.g. `/media/movies`, `/media/tv`).

> `docker-compose.override.yml` is listed in `.gitignore` so your local paths, ports, and optional CIDR auth-bypass settings stay out of Git.

## Local Development

```bash
# Backend tests & server
cargo test --workspace
cargo run --bin prism-server

# Frontend dev server (proxies /api to http://127.0.0.1:8096)
cd web && pnpm install && pnpm dev
```

## Documentation & License

- Architecture & design overview: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- Licensed under the [MIT License](LICENSE).
