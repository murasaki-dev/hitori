# Changelog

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
