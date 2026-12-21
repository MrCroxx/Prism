# Prism Architecture & Roadmap

## 1. Core Requirements & Design Decisions

### 1.1 Restraint-First Media Scanning & Metadata
- **Folder-First**: Every media file and directory is browseable cleanly via real filesystem paths regardless of metadata status.
- **Metadata State Machine**:
  - `unmatched`: Clean parsed filename/folder title + `ffprobe` specs (codec, resolution, HDR, audio, chapters) + extracted thumbnail frame. No guessed metadata.
  - `pending_review`: Candidate matches saved for optional one-click confirmation; never auto-applied.
  - `matched`: Applied only on deterministic/high-confidence signals (`.nfo`, explicit `{tmdb-xxx}` / `{bgm-xxx}` tags, exact title + year, or manual confirmation).
- **Blu-ray Support**: BDMV directories (`BDMV/index.bdmv`) are detected as a single Blu-ray entry rather than exploding `STREAM/*.m2ts` into dozens of spurious items.
- **Strict Read-Only Media Mounts**: All media roots (e.g. `/path/to/movies:/media/movies:ro`, `/path/to/tv:/media/tv:ro`) are strictly read-only. Prism **never** writes files into media mounts. All state lives under dedicated volumes:
  - `/data`: SQLite DB (`/data/db/prism.db`), metadata & thumbnails (`/data/metadata`), extracted subtitles & fonts (`/data/subtitles`, `/data/fonts`), trickplay sprites (`/data/trickplay`).
  - `/cache`: Ephemeral transcode segments (`/cache/transcode`, ideal on `tmpfs`).

### 1.2 Multi-User & Strict Resource Isolation
- Roles: `admin` and `user`.
- `user_library_access` join table controls which libraries each user can access.
- Every read/stream/search/thumbnail/subtitle/event endpoint enforces library ACL checks; unauthorized items return `404` / `403` with zero metadata leakage.
- Watch progress, resume timestamps, subtitle offsets, and player preferences are strictly scoped per `(user_id, media_item_id)`.

### 1.3 Zero-Config Hardware Transcoding & Safari Strategy
- **Auto-Probed HW Matrix**: On startup, `prism-media` probes available encoders/decoders automatically:
  1. **NVIDIA NVENC / NVDEC / CUDA** (first-class reserved support; auto-activated when container receives NVIDIA GPU via `--profile nvidia` / NVIDIA Container Toolkit, including `h264_nvenc`, `hevc_nvenc`, `av1_nvenc`, `tonemap_cuda`).
  2. **VA-API / Intel QSV** (`/dev/dri/renderD*`, Intel iGPU/Arc and AMD GPUs).
  3. **VideoToolbox** (macOS native builds).
  4. **CPU Software Fallback** (automatically tuned for available CPU threads).
- **No Checkbox Soup**: Zero manual codec/decoder matrix configuration required. Admin UI displays a clean read-only capability summary with a single optional `Auto / NVENC / VA-API / CPU` mode selector.
- **Three-Tier Playback Decision Engine**:
  1. **Direct Play**: Native browser container + video + audio -> HTTP Range streaming.
  2. **Direct Stream (Remux + Audio-Only Transcode)**: Crucial for Safari playing 4K UHD Blu-ray Remux (`HEVC 10-bit + TrueHD/DTS-HD MA`). Video is copied lossless with `-tag:v hvc1` into fMP4/CMAF HLS while only lossless audio is transcoded to AAC/Opus.
  3. **Hardware Transcode**: Triggered only for incompatible codecs, bitrate caps, or HDR-to-SDR tone mapping on SDR displays.

### 1.4 Custom Safari-First Web Player & Client-Side Subtitles
- Never calls `webkitEnterFullscreen()` on `<video>` (which hands control to Safari's native player and destroys custom overlays/subtitles/gestures).
- Uses `hls.js` with `ManagedMediaSource` (iOS 17.1+ / macOS / iPadOS Safari) + PWA `standalone` mode + `requestFullscreen()` on the player wrapper (macOS/iPadOS) and `100dvh × 100dvw` viewport fullscreen (iPhone Safari).
- Client-side subtitle rendering prevents unnecessary video transcoding:
  - ASS/SSA via `jassub` (libass WASM + embedded MKV fonts + bundled CJK fallback fonts)
  - Blu-ray PGS via Rust-compiled WASM decoder onto `<canvas>`
  - SRT/WebVTT via unified custom overlay with dual-subtitle, delay offset, and styling controls

## 2. Repository Structure

```text
prism/
├── Cargo.toml                  # Rust workspace
├── Dockerfile                  # Multi-stage production container (Web + Rust + FFmpeg + drivers)
├── docker-compose.yml          # Ready-to-run compose with RO media mounts & dedicated volumes
├── docs/
│   └── ARCHITECTURE.md
├── crates/
│   ├── prism-core/             # Config, SQLite (sqlx) schema/migrations, domain models, naming, ACLs
│   ├── prism-media/            # ffprobe, HW auto-prober, Blu-ray MPLS, thumbnailer, transcode/HLS engine
│   ├── prism-metadata/         # Local .nfo, TMDB & Bangumi restraint-first metadata pipeline
│   ├── prism-scanner/          # RO directory walker, BDMV detector, subtitle matching, partial hash
│   └── prism-server/           # Axum HTTP API, OpenAPI (utoipa), Auth, Range streaming, job queue, SSE
└── web/                        # React 19 + TS + Vite + TanStack Router/Query + Zustand + Tailwind v4
```

## 3. Delivery Phases

1. **Phase 1 (Foundation & MVP)**: Repo, Docker-first setup, Rust Workspace, SQLite schema with multi-user ACLs, RO scanner + BDMV detection + `ffprobe` + thumbnail extraction to `/data`, HW auto-prober (NVENC/VA-API/CPU), HTTP Range Direct Play, React/TS frontend with Setup/Login, Admin (Users/Libraries/HW status), Folder-first browser, and custom `<video>` player shell.
2. **Phase 2 (Transcoding & Blu-ray Engine)**: Three-tier decision engine, on-demand CMAF/fMP4 HLS transcoding with `hvc1` Safari remux, NVENC/VA-API/CPU pipelines, HDR tone mapping, BDMV `.mpls` playlist/chapter parsing, TrueHD/DTS audio transcoding, trickplay sprites.
3. **Phase 3 (Custom Mobile/Safari Player)**: `hls.js` + ManagedMediaSource, mobile gesture engine (brightness/volume/scrub+preview/double-tap/long-press 2x/pinch/lock), chapter timeline, track/quality drawer, Stats for Nerds, Media Session API, desktop shortcuts.
4. **Phase 4 (Subtitle Engine)**: External subtitle matching, embedded MKV/M2TS subtitle & font extraction cache, `jassub` ASS/SSA renderer, Rust->WASM PGS renderer, unified SRT/VTT renderer, dual subtitles, real-time offset, style customization.
5. **Phase 5 (Restraint-First Metadata & Polish)**: Local `.nfo`, TMDB, Bangumi providers, confidence scoring, PendingReview confirmation UI, series next-episode playback, production hardening.
