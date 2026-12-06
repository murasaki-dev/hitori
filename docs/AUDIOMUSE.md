# Embedded AudioMuse-AI, Background Recommendations & Wrapped Stats

Hitori bundles [AudioMuse-AI](https://github.com/NeptuneHub/AudioMuse-AI) inside the same Docker container so sonic analysis, song recommendations, and automatic playlists work locally out of the box without running separate services.

## How it works in Docker / Home Assistant Add-on

When `audiomuse_enabled` is `true` (the default) and no external `audiomuse_url` is set:

1. `run.sh` initializes an embedded PostgreSQL 15 instance under `/data/audiomuse-pg` (listening only on `127.0.0.1:5432`).
2. `run.sh` persists an internal catalog token in `/data/audiomuse-catalog.token` and wires AudioMuse-AI's Navidrome adapter to `http://127.0.0.1:<port>/audiomuse/catalog`.
3. AudioMuse-AI's Flask API (`127.0.0.1:8000`) and background queue workers (`taskqueue.worker` + `taskqueue.maintenance`) start alongside Hitori in the same container.
4. Hitori's background worker automatically triggers library analysis in AudioMuse-AI whenever tracks are added or changed, then pre-computes and caches recommendations in SQLite.

## Background Automatic Playlists & Recommendations

Recommendations are generated automatically in the background (on startup, after library scans, and every 30 minutes) and served instantaneously from Hitori's SQLite cache:

- **Overview page (`/`):** Netflix-style horizontal rows for **Made for you** automatic playlists (**Made For You**, **Because you listen to…**, AudioMuse CLAP mood mixes like **Late Night & Chill**, **Upbeat & Energetic**, **Focus & Deep Work**, top genre mixes, top decade essentials, and **Rediscover**) plus **Recommended for you** songs and hero picks.
- **Playlists page (`/playlists`):** Shows the background-generated **Made for you** mixes alongside your **Saved playlists**. Open any mix to preview, play, shuffle, or click **Save to playlists** to keep a permanent copy.
- **Stats & Wrapped page (`/stats`):** Tracks genres, release decades, listening streaks, sound personas, and AudioMuse-detected moods/vibes, with an interactive **Wrapped Story** card deck for any timeframe or year.

## Optional: External AudioMuse-AI Server

If you prefer to connect Hitori to an existing external AudioMuse-AI instance instead of the embedded one, set `audiomuse_url` / `HITORI_AUDIOMUSE_URL` (plus optional `audiomuse_api_token`, `audiomuse_catalog_token`, and `audiomuse_server`). Setting `audiomuse_enabled: false` disables the embedded AudioMuse-AI runtime entirely.
