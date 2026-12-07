# Changelog

## 0.3.12

- Relax automatic lyrics matching by falling back to LRCLIB's fuzzy `?q=` search with cleaned titles (stripping `(feat. ...)`, `[...]`, `【...】`, version tags) and primary artist names — and apply the same cleaning to NetEase and Lyricsify lookups.
- Add a **Search** button & manual text lyrics search modal in the Lyrics panel so you can type any query (e.g. Japanese, romaji, or simplified title), filter by provider (`All`, `LRCLIB`, `NetEase`, `Lyricsify`), preview the synced/plain results, and apply the exact match you want in one click.

## 0.3.11

- Fix embedded PostgreSQL taking 90+ seconds in crash-recovery `fsync` on restart and causing AudioMuse-AI to be skipped:
  - Use clean `pg_ctl -m fast stop` on shutdown (falling back to `-m immediate` only on timeout) so restarts don't trigger crash recovery.
  - Enable `recovery_init_sync_method = syncfs` in `postgresql.auto.conf` so recovery syncs in ~1s even after an unexpected power loss.
  - Increase startup readiness wait to 90s with non-blocking `pg_ctl -W start`.

## 0.3.10

- Add a quick **Save for later** bookmark button (in the Now Playing bar, expanded player, Recent Plays, and track context menus) that toggles tracks in an auto-created **Saved for Later** playlist for manual review.
- Add direct **Edit metadata** and full track actions (lyrics, playlists, match, tags, Save for Later) to **Recent plays** and **Top tracks** on the Stats page, **Playlists**, and the **Now Playing / Lyrics** panel.
- Add **NetEase Cloud Music** (strong Japanese/Anime/Asian synced LRC coverage) and **Lyricsify.com** as new lyrics providers, available both in the automatic fallback chain (`LRCLIB → NetEase → Lyricsify → Spotify`) and directly in the Lyrics source selector.
- Add optional **Split view** side-by-side dual-language lyrics mode in the Lyrics panel so you can view and scroll two languages together (e.g., Original + English or Original + Romaji), synchronized line-by-line.
- Keep original full-resolution artwork intact on disk (`?size=original`) while automatically caching and serving client-friendly 600×600 JPEGs by default (and 256×256 via `?size=thumb`) so mobile and Chromecast clients load covers reliably.

## 0.3.9

- Fix Spotify lyrics fetching via Obscura CDP by also capturing Spotify's `client-token` header (from both `fetch` and `XHR`), enabling `Page.enable` before injecting the hook, and falling back to Spotify's web search DOM when resolving a track ID.
- Fix non-English Latin translations from LRCLIB (such as Spanish lyrics on Japanese songs) being mislabeled as **English** — they are now labeled **Translation**, and the automatic **English** translation tab still appears with synced timestamps.

## 0.3.8

- Add **Spotify synced lyrics** as an automatic fallback when LRCLIB does not have synced lyrics (using your synced Spotify cookies via Obscura).
- Add a source selector (`Auto`, `LRCLIB`, `Spotify`) and **Redownload** button in the Lyrics panel so you can re-fetch lyrics from a specific provider whenever the current match is wrong or unsynced, along with a badge showing the active lyrics source.

## 0.3.7

- Dismiss old failed download jobs automatically when retrying (single retry or Retry failed) so duplicate failed entries no longer stay in the queue.
- Add a **Clear failed** button to the Downloads header and a **Search** button on every failed download card to quickly find an alternative source.
- Update playlist preview tracks live to **Already in library** as soon as their download completes (and re-enable Download if a track fails).

## 0.3.6

- Add a **Spotify For You** tab on the Discover page that uses your synced Spotify cookies via Obscura to display your personalized Spotify Home (Daily Mixes, Discover Weekly, Release Radar, and Recommended Radio) in a Spotify-style shelf layout, with one-click playlist preview and direct downloading into Hitori.

## 0.3.5

- Expand `spotdl` Spotify download audio providers to `--audio youtube-music youtube soundcloud bandcamp` (keeping strict match filtering enabled) so tracks missing from YouTube Music can still be found on YouTube, SoundCloud, or Bandcamp.
- Add automatic **English** lyrics translation tab alongside **Original** and **Romaji** for foreign-language songs, preserving synced LRC timestamps and caching translations in SQLite.

## 0.3.4

- Move embedded PostgreSQL and AudioMuse-AI to dedicated internal loopback ports (`5439` and `8109`), automatically clean up stale `postmaster.pid` lockfiles, and wait cleanly for `pg_isready` so Postgres starts reliably across restarts.
- Isolate AudioMuse-AI processes in their own `setsid` sessions so worker signals cannot reach Hitori, bound `cleanup()` shutdown with `timeout 5` so the container never hangs in a dead-port "Running" state, and enable `RUST_BACKTRACE=1` + exit-code logging if Hitori ever exits unexpectedly.

## 0.3.3

- Cap embedded AudioMuse-AI thread counts (`OMP/OPENBLAS/MKL/NUMEXPR_NUM_THREADS=1`), job queue depth (`MAX_QUEUED_ANALYSIS_JOBS=4`, `MAX_CONCURRENT_BATCH_JOBS=1`), Gunicorn threads, and PostgreSQL buffers, and run AudioMuse workers at lower CPU priority (`nice`) to prevent OOM kills while analyzing large libraries.

## 0.3.2

- Fix Docker build failure caused by an unsupported `--prefer-binary` flag passed to `uv pip install`.
- Disable AudioMuse-AI's Whisper/GTE lyrics models (`LYRICS_ENABLED=false`, since Hitori handles lyrics natively) and trim ~900 MB of unused model files from the image for smaller size and faster analysis.

## 0.3.1

- Fix embedded PostgreSQL startup permission error by writing `postgres.log` inside `/data/audiomuse-pg/` and make embedded AudioMuse-AI startup non-fatal so Hitori always boots cleanly.
- Optimize Docker image layer caching (pre-compiled Rust dependency layer, `--prefer-binary` for AudioMuse-AI Python packages, and stable layer ordering) so rebuilds are dramatically faster.
- Add a Match button directly to the Now Playing bar and expanded player sheet; applying a match now live-updates title, artist, album, artwork, queue entry, Media Session, and synced lyrics without interrupting playback.

## 0.3.0

- Bundle AudioMuse-AI and an embedded PostgreSQL 15 database inside the Hitori add-on container (`audiomuse_enabled: true` by default) with automatic local catalog wiring and background sonic analysis.
- Generate automatic playlists (Made For You, Because you listen to…, mood mixes, top genre mixes, era essentials, and Rediscover) and song recommendations in the background and display them as Netflix-style rows on the Overview page and in Playlists.
- Add Spotify Wrapped-style Stats with Top Genres, Eras/Decades, AudioMuse sound vibes, listening streaks, Sound Persona, and an interactive Wrapped Story card deck.

## 0.2.8

- Clarify that an automatic mix is not saved until you choose Save as playlist, and link the playlist after saving.
- Associate automatic-playlist filter validation with every criteria field so screen readers announce the error on the focused input.

## 0.2.7

- Optional AudioMuse-AI automatic playlists: generate recommendations from listening history or a mood, preview temporary mixes, and save them as ordered playlists.
- Add a read-only AudioMuse catalog for indexed local and SMB tracks, protected by a separate catalog token, with original-audio streaming for analysis.
- Document `audiomuse_url`, `audiomuse_api_token`, `audiomuse_catalog_token`, and `audiomuse_server`, including the Navidrome API-key source setup.

## 0.2.6

- Add MediaBridge as an optional playback output.
- Prebuffer the next queued song in the browser player and listening rooms.
- Play only the selected song when clicked in the Dashboard or Library.
- Retry transient MusicBrainz failures during matching and lookup.
- Match more tracks in Library search and page beyond 5,000 results.
- Reuse unchanged artwork, uploaded images, and static assets from the browser cache.

## 0.2.5

- Fix Hitori Cookie Sync on authenticated instances: the extension's pairing token is accepted only on the cookie endpoints, so cross-site cookie sync works again.
- Expired or rotated YouTube cookies now return a clear re-sync message instead of raw downloader warnings.

## 0.2.4

- DJs can Queue or Play now from the library Request results and from Discover; Discover supports Download only, Download & queue, and Download & play.
- DJs get a server-synced seek timeline in the guest room.
- Every guest can switch the queue card between Queue and Lyrics, with synced-line highlighting.

## 0.2.3

- Guest room uses a full-width two-column layout: the shared queue stays visible while library requests and DJ Discover sit in a side rail.
- Use the host's Settings wallpaper as the guest-room background with a dark scrim; track art stays in the now-playing card.
- Every guest gets a persisted local volume slider and mute control.
- Promoted DJs can search Discover (YouTube/Spotify/SoundCloud) and download songs directly to the host library. This replaces the 0.2.2 queue-file download.
- Removed the saved-room background picker; the guest background now comes from Settings.
- Discover search allows longer Obscura searches and surfaces server errors.

## 0.2.2

- Hosts can promote guests to DJ; DJs can play/pause, skip, jump to a queue track, and reorder the shared queue.
- DJs can download tracks already in the shared queue, with queue-only permission enforcement.
- Guests see a sync-delay chip, can dismiss search results with Clear/Escape, and get clearer role, queue, and host-file error feedback.

## 0.2.1

- Save listening rooms with a managed background, guest-only artwork, library requests, host moderation, and a published queue that survives room reopens.
- Guest room: force a consistent dark theme, use contrast-safe artwork-derived accent text, show a visible invalid-name state, compact Request actions, focus-managed moderation confirms, and 320px-safe request rows.

## 0.2.0

- Require first-launch administrator setup and authenticated access to the library and private HTTP API.
- Share an invite link for a synchronized library listening session.
- Add optional genre-based Auto-queue.
- Preserve failed Discover downloads when clearing finished jobs.
- Support Android bearer authentication and HTTP playback on the existing service.

## 0.1.4

- Download queue now shows every active job plus recent history, with server-wide **Cancel queued**, **Retry failed**, exact error text, and a no-progress warning for stalled jobs.
- Chromecast popover now confirms disconnects, keeps the active session on failure for retry, removes the duplicate active receiver, and supports Escape/focus handling.
- Radio stations can use an uploaded icon, with per-track artwork auto-discovered from metadata providers when a confident match is found.
- Albums are grouped by album name (multi-artist albums appear as Various Artists) and Library sort order is remembered per tab.
- Discover adds SoundCloud search and downloads via yt-dlp.

## 0.1.3

- Keep duplicate song cards visible and scrollable in large libraries.
- Mark playlist tracks already in the library and skip downloading them again.

## 0.1.2

- Import full SoundCloud playlists by resolving numeric track references and fetching titles, artists, artwork, and durations in batches.

## 0.1.1

- Add SoundCloud playlist support in Discover.
- Remember the last Library tab and improve Library loading and SMB probing.
- Match tracks directly from MusicBrainz, Apple Music, or Deezer links.

## 0.1.0

- Initial self-contained Home Assistant local add-on release (`amd64` and `aarch64`).
- Multi-stage Debian Bookworm image bundling Hitori with embedded SvelteKit web UI, Obscura (`0.2.7`), Deno (`2.9.8`), `yt-dlp`, `spotdl`, `ffmpeg`, `pykakasi`, and `pychromecast`.
- Host-networked mDNS Chromecast support, persistent `/data` storage, and `/media` + `/share` mounts.
