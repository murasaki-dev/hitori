# Hitori REST API Contract

All JSON responses use `Content-Type: application/json`. Error responses return an appropriate HTTP 4xx/5xx status with `{ "error": "<message>" }`.

## Health, Library & Settings

### `GET /api/health`
Returns `{ "status": "ok", "version": "0.1.0", "tracks": number }`.

### `GET /api/library`
Returns library overview counts and facet metadata.

### `GET /api/library/duplicates`
Scans the library for likely duplicate tracks. Returns groups with recommended keep track IDs.

### `GET /api/library/source` & `PUT /api/library/source`
The library may be a local directory (default) or a share reached directly over SMB2/SMB3 (no OS mount required). `GET` returns configuration; `PUT` accepts a JSON object to change the source, including auto-scan and poll interval.

### `GET /api/library/scan` & `POST /api/library/smb/test`, `POST /api/library/smb/browse`
Additional library exploration endpoints for testing SMB connectivity and browsing shares/directories.

### `POST /api/library/scan`, `POST /api/metadata/enrich`
Starts a library scan or triggers artwork & lyrics enrichment.

### `GET /api/folders`, `GET /api/settings` & `PUT /api/settings`
Returns folder counts and appearance settings; both are updatable.

## Tracks, Streaming, Lyrics, Albums & Artists

### Track Object
Includes full metadata plus stream URL, browser-native flag, file tags, artwork URLs, lyrics source, tags, play count, and relPath.

### `GET /api/tracks`
Query params: filters (`q`, `tag`, `artist`, `album`, etc.), sort options, and pagination (`limit`, `offset`). Returns up to 5000 tracks with optional matched-in fields and lyric snippets for query results.

### `GET /api/tracks/{id}`
Returns a single track or 404.

### `DELETE /api/tracks/{id}`
Deletes the audio file + .lrc sidecar, prunes empty parent folders, and removes the DB row. Returns `fileDeleted: false` if the file is already missing on disk (treated as success).

### `GET /api/tags`
Returns custom tags sorted by count descending.

### `PUT /api/tracks/{id}/tags`, `DELETE /api/tracks/{id}/artwork`, `POST /api/albums`, `GET /api/artists`
Per-track tag editing, album artwork removal, playlist operations, and artist discovery endpoints.

### `GET /api/tracks/{id}/stream`, `GET /api/tracks/{id}/lyrics` & `PUT /api/tracks/{id}/lyrics`
Streams raw audio with Range support; gets or sets lyrics (synced/plain).

### `POST /api/tracks/{id}/refresh/lyrics/artwork`
Forces external lookup for lyrics or artwork.

### `POST /api/tracks/{id}/recognize`, `POST /api/recognition/search`, `POST /api/tracks/{id}/match`, & more
Recognition and metadata acquisition endpoints using MusicBrainz, iTunes, Deezer, LRCLib, Obscura browser, yt-dlp, and spotdl.

### `GET /api/albums`, `GET /api/artists`
Album and artist discovery with query support.

## Playlists

- `GET /api/playlists` -> `{ "playlists": PlaylistSummary[] }` — lists all playlists with metadata.
- `POST /api/playlists` ({ name, description, coverUrl, trackIds }) -> 201 Created with full playlist detail and tracks.
- `PATCH /api/playlists/{id}` ({ name, description, coverUrl }) -> updates only the supplied fields.
- `DELETE /api/playlists/{id}` -> { deleted: true, id }.
- `POST /api/playlists/{id}/tracks` — adds/removes track IDs from a playlist.
- `PUT /api/playlists/{id}/reorder` ({ entryIds }) -> reorders by ID.

## Listening Stats

### `POST /api/stats/play`
Records an event: `{ "trackId": number, "source"?: string, "listenedSecs"?: number, "completed"?: boolean, "playedAt"?: number }`. Returns 201 with an eventId.

### `GET /api/stats`
Query params: `range` (7d/30d/90d/year/all), optional timezone offset, and optional year/from/to filters. Returns totals, top tracks/artists/albums by plays and listened seconds, hour/weekday/date/month distributions, recent plays, and play count by track.

## Appearance, Site Identity & Uploads

### `GET /api/appearance` & `PUT /api/appearance`
Returns all appearance settings: site name, tagline, theme (dark/light/system), accent color, opacity levels, glass blur, sidebar configuration, view mode, and uploaded branding assets. Validated ranges apply to numeric fields.

### `POST /api/appearance/reset`, `GET /api/appearance/export`, & `POST /api/appearance/import`
Resets appearance settings or imports an exported JSON object.

### `GET /api/uploads/{name}`, `GET /artwork/{name}`
Serves uploaded branding images with secure cache headers.

## Companion Devices, Chromecast & Providers

- **Companion API:** device registration, heartbeats, commands, and playback control via `/api/devices` endpoints (see COMPANION_API.md).
- **Chromecast bridge:** `GET /api/cast/discover`, `POST /api/cast/pair/unpair`, `POST /api/cast/play/command/status`. The disconnect command closes the active Default Media Receiver without changing `castPaired`. If the Chromecast bridge process is not running (e.g., after Hitori restart), it does not spawn a new one — a cast that survived the restart may keep playing until disconnected or restarted manually.
- **Providers:** `GET /api/providers` lists configured providers with status; `PUT /api/providers/{id}` toggles enabled/disabled.

## MediaBridge output and client management

All routes below require the existing administrator session/authentication. Missing or invalid authentication returns 401. Cookie-authenticated writes also require `X-Hitori-CSRF: 1` and must not be cross-site (otherwise 403). Client selection does not replace authentication.

### Clients

- `GET /api/mediabridge/clients` returns `{ "clients": [{ "id": "...", "name": "...", "url": "http://192.168.1.50:8765/", "source": "settings" }] }`. `source` is `"settings"` or `"environment"`; an empty configuration returns `{ "clients": [] }`. Listing does not probe receivers.
- `POST /api/mediabridge/clients` accepts `{ "name": "Living room", "url": "http://192.168.1.50:8765" }`; returns 201 with the created `{id,name,url,source}` entry directly.
- `PUT /api/mediabridge/clients/{id}` accepts the same required `{name,url}` fields and returns 200 with the updated entry directly.
- `DELETE /api/mediabridge/clients/{id}` returns 204 with no body. Unknown saved IDs return 404 on update/delete. Deleting configuration does not send a stop command to the receiver.

Settings entries persist in Hitori's existing SQLite database. Names are trimmed and must contain 1 to 120 bytes. URLs are normalized HTTP(S) origins: scheme and host are required, with the actual receiver port when needed; no credentials, non-root path, query, or fragment. Bare IPs are rejected with full-origin guidance. Duplicate normalized origins, including the configured environment origin, return 409; invalid input returns 400.

`HITORI_MEDIABRIDGE_URL` and optional `HITORI_MEDIABRIDGE_NAME` supply an additional read-only entry with stable ID `environment`. Updating or deleting it returns 400; change the environment/Home Assistant configuration instead. Invalid environment URLs remain configured so status can explain the problem. The listing replaces invalid URLs with `[invalid MediaBridge origin]`, except bare IPs which remain visible; credentials and URL tokens are never returned from an invalid environment URL.

### Receiver selection and status

The three playback routes accept optional `?clientId=<id>` in the URL query, not the JSON body. An unknown ID returns 404. When omitted, the environment entry is selected first, otherwise the first saved client. With neither, status reports unconfigured; playback cannot reach an unconfigured receiver. Playback state and operation locks are isolated per client and are not persisted across Hitori restarts.

`GET /api/mediabridge/status?clientId=<id>` returns:

```json
{"configured":true,"available":true,"name":"Living room","playback":{"playbackId":"...","trackId":42,"state":"playing","position":2.0,"duration":30.0},"error":null}
```

`playback` is null when Hitori has no load for that client. Its state is `playing`, `paused`, `loading`, `finished`, `idle`, `error`, or `unrelated`; position and duration are seconds. An unrelated receiver load clears progress. An unconfigured receiver returns `configured:false`, `available:false`, `playback:null`, and `error:null`, with the configured/default display name still present.

Receiver failures normally return status JSON with `available:false` and a safe actionable `error` string distinguishing invalid origin, connection failure, HTTP rejection, and incompatible `/status` JSON. A busy playback lock can return 503. A valid receiver response can have `available:true` while playback is `error`. Raw HTTP client errors, receiver bodies, signed stream URLs, and playback tokens are not exposed in diagnostics.

### Playback and commands

- `POST /api/mediabridge/play?clientId=<id>` accepts `{ "trackId": 42, "position": 0, "autoplay": true }`. Only `trackId` is required; position defaults to zero and must be finite and non-negative. Returns `{ "playbackId": "..." }`. The track must exist. Hitori sends a signed library stream URL to the receiver's `/play` endpoint. `autoplay:false` waits for the matched load to become controllable and pauses it; confirmation failures return an error.
- `POST /api/mediabridge/command?clientId=<id>` accepts `{ "command": "pause", "playbackId": "..." }`, with optional `playbackId`. Commands are `pause`, `resume`, `stop`, `seek` with non-negative finite `value` in seconds, and `volume` with `value` from 0 to 1. Pause/resume/stop do not accept a numeric value. Success returns `{ "accepted": true }`.

Commands require an active Hitori load still owned by that client. A supplied stale playback ID, missing active load, or unrelated/replaced receiver load returns 409; omitting `playbackId` alone does not cause a conflict. Stop is refused while receiver mirroring or Steam is active. Receiver HTTP failures and connectivity failures return safe errors; command validation failures return 400.

### Connectivity and auto-finish limits

The native MediaBridge server uses HTTP on default TCP port 8765, for example `http://192.168.1.50:8765`; use its actual port if customized. Hitori requests `GET /status` and posts to `/play`, `/pause`, `/resume`, `/close`, `/seek`, and `/volume`. Redirects are not followed and environment HTTP proxies are not used. The status response must match the receiver schema, including `playback_epoch` and `playback_state`.

Hitori must reach the receiver origin. Separately, the receiver must reach Hitori's public HTTP(S) origin (`HITORI_PUBLIC_URL` or the appearance public base URL) to fetch signed streams. `localhost` inside Docker refers to that container, not another host or container. Configure addresses, published ports, routing, and firewalls for both directions.

Auto-finish is an inference, because the receiver does not distinguish EOF from a clean mpv quit. It requires the same playback epoch, no current receiver item, idle state, no playback error, and the matching Hitori load at the head of receiver history. Before the first `finished` observation, Hitori must have observed matching playback in `playing` state within the last 8 seconds, at a position no greater than duration and within `min(3 seconds, duration / 4)` of its end. Once inferred, `finished` persists while those identity/epoch/history conditions hold. Seeking, pausing, stopping, failed status requests, or unrelated loads clear the recent near-end evidence. A clean manual quit near the end can therefore look like completion; missing a recent near-end observation can prevent completion detection. Queue consumers should advance once for the matching current playback ID, not once per repeated `finished` poll.

### `GET /api/acquisition/tools`
Returns detection of obscura, yt-dlp, spotdl, ffmpeg, and whether the library is writable.

### `GET /api/web-search`
Query params: `q` (ordinary text: 1..160 printable characters), `sources` (comma-separated; default `youtube,spotify,soundcloud`), and `type` (`tracks` or `playlists`). Ordinary searches use Obscura and retain their existing source/type filters and cache behavior. A supported YouTube, Spotify, or SoundCloud track URL in `q` instead performs an exact metadata lookup before text-length, source/type, browser-tool, or text-cache branching; full provider URLs may be up to 4096 bytes. URL mode derives the provider from the link regardless of the selected filters and returns the existing `{query,sourcesUsed,warnings,results}` envelope with one `kind:"track"` result on success. It supports common YouTube watch/short/live/embed links, Spotify localized track URLs and `spotify:track:` URIs, SoundCloud desktop/mobile permalinks, and allowlisted `spotify.link`/`on.soundcloud.com` HTTP redirects (at most four hops, same provider only), including Spotify's allowlisted `spotify.app.link` intermediary and exact web-destination action on its share page. A specific YouTube video wins over an accompanying playlist parameter. Tracking parameters are removed from canonical track URLs; SoundCloud private-link path tokens are retained. YouTube/SoundCloud results use `yt-dlp`; Spotify results use `spotdl`. Metadata includes title, artist/channel, portable canonical URL, and optional artwork, duration, publication date, or explicit flag when available. Unavailable/private/restricted metadata, unsafe redirects, or expired short links without an exact destination return an error with no fuzzy-search fallback. Lookup performs no downloads or persistent writes, limits metadata responses to 2 MiB, and has a 20-second overall timeout. Playlist-only links and ordinary playlist searches retain the existing path; playlist search results can include `kind:"playlist"` and track counts, with SoundCloud using `yt-dlp`.
### `POST /api/downloads`, `GET /api/downloads/{id}`, & `DELETE /api/downloads/{id}`
Downloads tracks from YouTube, Spotify, or SoundCloud URLs using yt-dlp (SoundCloud only) or spotdl. Background workers download via --write-info-json and --add-metadata (yt-dlp), extract metadata + cover artwork, import into the library, auto-match against MusicBrainz/iTunes/Deezer/LRCLib when autoMatch is true, and organize based on user settings. Returns job status with message: queued/downloading/importing/matching/completed/failed.

### `GET`, `PUT`, & `DELETE /api/downloads/cookies`
Manages a server-side Netscape-format cookies.txt used by yt-dlp and spotdl for headless YouTube access. Contents are never returned; the pairing token is stored atomically with 0600 permissions.

### `GET`, `PUT`, & `DELETE /api/downloads/spotify-cookies`
Manages normalized JSON cookie array for authenticated Obscura CDP Spotify playlist expansion. The pairings with `/downloads/cookies` share the same lazy-generated 32-char hex token stored in download-cookie-token.txt (0600).

### `GET`, `PUT`, & `DELETE /api/radio/{id}`
Radio bookmarking and metadata retrieval via ICY metadata parsing over stream connections. Returns title, artist, stream title for each station with cached per-station results.
