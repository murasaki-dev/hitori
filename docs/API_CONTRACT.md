# Hitori REST API Contract

All JSON responses use `Content-Type: application/json`. Error responses return an appropriate HTTP 4xx/5xx status with `{ "error": "<message>" }`.

## Health, Library & Settings

### `GET /api/health`
Returns `{ "status": "ok", "version": "0.1.0", "tracks": number }`.

### `GET /api/library`
Returns library overview counts and facet metadata:
```json
{
  "libraryPath": "/music",
  "libraryMode": "local",
  "libraryError": null,
  "libraryAvailable": true,
  "libraryWritable": true,
  "scanning": false,
  "lastScan": { "added": 0, "updated": 0, "removed": 0, "unchanged": 12, "errors": 0, "total": 12, "libraryAvailable": true, "finishedAt": 1700000000 },
  "tracks": 12,
  "unmatchedTracks": 4,
  "albums": 2,
  "artists": 2,
  "playlists": 1,
  "totalDurationSecs": 2410.5,
  "totalSizeBytes": 120540000,
  "pendingArtwork": 0,
  "pendingLyrics": 0,
  "genres": ["Electronic", "Rock"],
  "tags": ["Chill", "Road Trip"],
  "formats": ["flac", "mp3"]
}
```
`libraryMode` is `"local"` or `"smb"`. `libraryError` is a human-readable string when the library source is unreachable, otherwise `null`. `tags` lists all distinct custom tags, sorted case-insensitively.

### `GET /api/library/duplicates`
Scans the library for likely duplicate tracks using normalized titles (+artist), normalized filename stems, and identical file sizes with near-identical durations. Distinct versions (remix/live/instrumental/etc.) are kept separate because version words are preserved in the normalized keys.
Returns:
```json
{
  "groupCount": 1,
  "duplicateTrackCount": 1,
  "reclaimableBytes": 5242880,
  "groups": [
    {
      "key": "title:bluebird",
      "reason": "Same title and artist",
      "keepTrackId": 12,
      "suggestedDeleteIds": [11],
      "reclaimableBytes": 5242880,
      "tracks": [
        { "...": "full Track JSON", "recommendedKeep": true, "qualityNotes": ["Lossless", "900 kbps"] },
        { "...": "full Track JSON", "recommendedKeep": false, "qualityNotes": ["320 kbps"] }
      ]
    }
  ]
}
```
Groups are sorted by `reclaimableBytes` descending; within a group the recommended keep track (highest quality score) is first and `suggestedDeleteIds` lists the rest. Quality scoring prefers lossless formats, higher bitrate, known albums/artwork/lyrics/locked metadata, and penalizes garbled (`???` / `�`) tags; ties break on larger file size then lower id.

### `GET /api/library/source` & `PUT /api/library/source`
The library may be a local directory (default) or a share reached directly over SMB2/SMB3 (no OS mount required).

`GET` returns:
```json
{
  "mode": "smb",
  "localPath": "/music",
  "displayPath": "smb://nas.local/Music/FLAC",
  "available": true,
  "writable": true,
  "lastError": null,
  "envConfigured": false,
  "smb": {
    "host": "nas.local",
    "port": 445,
    "share": "Music",
    "path": "FLAC",
    "username": "hitori",
    "domain": "WORKGROUP",
    "guest": false,
    "hasPassword": true,
    "pollIntervalSecs": 300
  }
}
```
The SMB password is never returned. `envConfigured` is `true` when `HITORI_SMB_HOST` and `HITORI_SMB_SHARE` are set.

`PUT` accepts:
```json
{
  "mode": "smb",
  "autoScan": true,
  "smb": {
    "host": "nas.local",
    "port": 445,
    "share": "Music",
    "path": "FLAC",
    "username": "hitori",
    "password": "secret",
    "clearPassword": false,
    "domain": "WORKGROUP",
    "guest": false,
    "pollIntervalSecs": 300
  }
}
```
- `mode`: `"local" | "smb"` (required).
- `smb.host` and `smb.share` are required in `"smb"` mode.
- `path` is normalised (`\` -> `/`, leading/trailing separators trimmed); `..` traversal is rejected.
- Omit `password` (or send an empty string) to keep the saved password; set `clearPassword: true` to remove it; `guest: true` clears credentials.
- `pollIntervalSecs`: `0` (manual scans only) or `10..=86400` (default `300`). SMB libraries are polled incrementally; local libraries use filesystem events.
- Returns the same payload as `GET` plus `scanStarted` (boolean). A scan is started unless `autoScan` is `false`.
- Persisting a source resets the SMB connection pool, re-arms the watcher immediately, and probes connectivity.

Environment defaults (used only when no SMB source is saved yet): `HITORI_SMB_HOST`, `HITORI_SMB_PORT` (default `445`), `HITORI_SMB_SHARE`, `HITORI_SMB_PATH` (default `""`), `HITORI_SMB_USERNAME`, `HITORI_SMB_PASSWORD`, `HITORI_SMB_DOMAIN`, `HITORI_SMB_GUEST`. When `HITORI_SMB_HOST` and `HITORI_SMB_SHARE` are present, the default mode is `"smb"`.

### `POST /api/library/smb/test`
Accepts the same `smb` object fields as `PUT` (top-level or under `smb`). The saved password is reused when `password` is omitted, unless `guest` is `true`. Returns `200 OK`:
```json
{
  "ok": true,
  "displayPath": "smb://nas.local/Music/FLAC",
  "writable": true,
  "folderCount": 4,
  "audioCount": 12,
  "shares": [{ "name": "Music", "comment": "Media" }],
  "error": null
}
```
Returns `400` only for a missing `host` or an invalid port/path. Connection failures are reported with `ok: false` and `error`.

### `POST /api/library/smb/browse`
Accepts SMB params. With an empty `share`, lists disk shares:
`{ "kind": "shares", "host": "nas.local", "port": 445, "shares": [{ "name": "Music", "comment": "Media" }] }`.

With a `share`, lists sub-directories:
```json
{
  "kind": "directory",
  "host": "nas.local",
  "port": 445,
  "share": "Music",
  "path": "FLAC",
  "parentPath": "",
  "audioCount": 3,
  "directories": [{ "name": "Artist", "path": "FLAC/Artist" }]
}
```
IPC/print/admin and hidden (`$`) shares are filtered out.

### `POST /api/library/scan`
Starts a library scan (`202 Accepted` -> `{ "started": true, "scanning": true }`). Pass `?wait=true` (or `?wait=1`) to block until completion and return `200 OK` with the scan report.

### `POST /api/metadata/enrich`
Triggers a background artwork & lyrics enrichment pass (`202 Accepted` -> `{ "started": true }`).

### `GET /api/folders`
Returns `{ "folders": [{ "path": "Artist/Album", "name": "Album", "trackCount": 10, "durationSecs": 2100.0 }] }`.

### `GET /api/settings` & `PUT /api/settings`
- `autoFetchArtwork`: boolean (default `true`)
- `autoFetchLyrics`: boolean (default `true`)
- `scrobbleThresholdSecs`: integer `5..=300` (default `30`)
- `autoRecognize`: boolean (default `false`)
- `writeTagsToFiles`: boolean (default `false`)
- `organizeTemplate`: string (default `"{albumArtist}/{album}/{trackNo:02} - {title}"`)
- `pruneEmptyDirs`: boolean (default `true`)
- `downloadFormat`: `"mp3" | "flac" | "opus" | "m4a" | "ogg" | "wav"` (default `"mp3"`)
- `autoMatchDownloads`: boolean (default `true`)
- `organizeDownloads`: boolean (default `true`)
- `spotifyClientId`: string (default `""`)
- `hasSpotifyClientSecret`: boolean (read-only indicator)
- `spotifyClientSecret`: string (write-only on `PUT`, never echoed back)

## Tracks, Streaming, Lyrics, Albums & Artists

### `Track` Object
```json
{
  "id": 1,
  "title": "Song Title",
  "artist": "Artist",
  "albumArtist": "Album Artist",
  "album": "Album",
  "trackNo": 1,
  "discNo": 1,
  "year": 2024,
  "releaseDate": "2024-05-17",
  "genre": "Electronic",
  "durationSecs": 215.4,
  "bitrate": 320,
  "sampleRate": 44100,
  "format": "mp3",
  "sizeBytes": 8640000,
  "artworkUrl": "/artwork/<sha256>.jpg",
  "artworkSource": "embedded",
  "lyricsSource": "embedded",
  "hasLyrics": true,
  "mbid": "mbid-uuid-optional",
  "providerSource": "musicbrainz",
  "metadataLocked": false,
  "recognitionStatus": "matched",
  "tags": ["Chill", "Road Trip"],
  "playCount": 3,
  "lastPlayedAt": 1700000000,
  "addedAt": 1699990000,
  "relPath": "Artist/Album/01 - Song Title.mp3",
  "folder": "Artist/Album",
  "streamUrl": "/api/tracks/1/stream",
  "browserNative": true
}
```

### `GET /api/tracks`
Query params:
- Filters: `q`, `tag`, `artist`, `album`, `albumArtist`, `genre`, `format`, `folder`
- `tag`: case-insensitive exact tag match (`?tag=Chill`).
- `sort`: `default` | `title_asc` | `title` | `title_desc` | `artist_asc` | `artist_desc` | `album_asc` | `album_desc` | `added_desc` | `recent` | `added_asc` | `plays_desc` | `plays` | `plays_asc` | `last_played_desc` | `duration_desc` | `duration_asc` | `year_desc` | `year_asc` | `random`
- Pagination: `limit` (`1..5000`, default `500`), `offset` (`>= 0`, default `0`)

`q` is matched against `title`, `artist`, `albumArtist`, `album`, `genre`, custom tags, and lyrics. It supports both a full-phrase match and a multi-token AND match (up to 8 whitespace-separated tokens); a token beginning with `#` matches **only** custom tags (for example `q=#chill`). SQL `LIKE` wildcards (`%`, `_`, `\`) in user input are escaped and matched literally.

When `q` is non-empty, each returned track also includes:
- `matchedIn`: subset of `["title", "artist", "album", "genre", "tag", "lyrics", "romaji"]` describing where the query matched. `"romaji"` means the Japanese search index (`search_romaji`) matched even though the direct metadata/lyrics fields did not.
- `lyricSnippet`: `string | null` — a ~100-character excerpt centred on the first matching lyric line (LRC timestamps stripped, linebreaks collapsed, `…` marks truncation). `null` when no lyric line matched.

Both fields are omitted when `q` is absent/empty (lyrics text is not fetched in that case).

Returns `{ "tracks": Track[], "total": number, "limit": number, "offset": number }`.

### `GET /api/tracks/{id}`
Returns a single `Track` object (`404` if missing).

### `DELETE /api/tracks/{id}`
Deletes one track's audio file (plus a sibling `.lrc` when present), prunes now-empty parent folders, and removes the DB row (cascading `playlist_tracks` and `track_tags`, nulling `play_events.track_id`).
- `409` when the library storage is read-only.
- A file that is already missing on disk is treated as success: the DB row is still removed and `fileDeleted` is `false`.
- `404` when the track row does not exist.
- Returns `200 OK` `{ "deleted": true, "id": number, "fileDeleted": boolean, "path": string }` (`path` is the library-relative audio path).

### `GET /api/tags`
Returns every custom tag with its track count, ordered by `count DESC, tag` (case-insensitive):
```json
{ "tags": [{ "tag": "Chill", "count": 12 }, { "tag": "Road Trip", "count": 3 }] }
```

### `PUT /api/tracks/{id}/tags`
Body: `{ "tags": string[] }`. Replaces all custom tags for one track.
- Tags are trimmed, internal whitespace is collapsed, a leading `#` is stripped, empty values are dropped, duplicates are removed case-insensitively (first-seen casing wins), control characters are rejected (`400`), tags are limited to 64 characters and 50 tags per track (`400`).
- Verifies the track exists (`404` otherwise).
- Only `track_tags` rows change: `metadataLocked`, `recognitionStatus`, lyrics and the audio file are untouched, so this works on read-only libraries.
- Returns `{ "track": Track, "tags": string[] }` (`track.tags` is sorted case-insensitively).

### `POST /api/tracks/tags/batch`
Body: `{ "trackIds": number[], "add"?: string[], "remove"?: string[] }`.
- `trackIds` must be a non-empty array of at most 500 ids; at least one non-empty `add` or `remove` entry is required (`400` otherwise).
- Adds/removes tags case-insensitively in a single transaction; existing casing is preserved. Enforces the 50-tags-per-track limit and rolls back the whole batch on violation. Missing track ids are skipped.
- Returns `{ "updatedTracks": number, "tags": string[] }` where `tags` is the updated distinct library tag list.

### `POST /api/tracks/delete/batch`
Body: `{ "trackIds": number[] }`. Deletes multiple tracks through the same file + sidecar + DB cleanup as `DELETE /api/tracks/{id}`.
- Rejects an empty list or more than 1000 unique ids with `400`; duplicates are removed preserving first-seen order.
- `409` when the library storage is read-only.
- Returns `200 OK` `{ "deletedIds": number[], "deletedCount": number, "notFoundIds": number[], "failed": [{ "id": number, "error": string }] }`. Missing rows are reported in `notFoundIds`; per-track storage/DB errors are reported in `failed` and do not abort the rest of the batch.

### `GET /api/tracks/{id}/stream`
Streams the raw audio file with full HTTP `Range` support (`200 OK`, `206 Partial Content`, `416 Range Not Satisfiable`, `Accept-Ranges: bytes`). Pass `?transcode=mp3` to stream an FFmpeg MP3 256k transcode.

### `GET /api/tracks/{id}/lyrics` & `PUT /api/tracks/{id}/lyrics`
- `GET`: returns `{ "trackId": 1, "synced": "[00:12.00]...", "plain": "...", "source": "embedded|sidecar|lrclib|manual|null" }`.
- `PUT`: accepts `{ "text"?: string, "synced"?: string, "plain"?: string }`. Sets `source = "manual"` (or clears lyrics when empty).

### `POST /api/tracks/{id}/refresh/lyrics` & `POST /api/tracks/{id}/refresh/artwork`
Forces a fresh external lookup (LRCLIB for lyrics; iTunes Search / MusicBrainz + Cover Art Archive for artwork) and returns `{ "found": boolean, "track": Track }`.

### `POST /api/lyrics/romaji`
Converts Japanese lyrics to Hepburn romaji using the server's `pykakasi` install.
- Request: `{ "text": string }` (maximum 100,000 bytes; `400` if larger).
- Response: `{ "text": string }`. Empty or whitespace-only input returns `{ "text": "" }`.
- `503` when romaji conversion is unavailable (for example `pykakasi` is not installed).

### `PATCH /api/tracks/{id}`
Manually edits any track metadata or lyrics fields. Body (all fields optional):
`{ "title"?, "artist"?, "albumArtist"?, "album"?, "releaseDate"?, "year"?, "trackNo"?, "discNo"?, "genre"?, "lyricsSynced"?, "lyricsPlain"?, "tags"?: string[], "metadataLocked"?: boolean (default true), "writeFileTags"?: boolean (default false) }`.
- Automatically parses leading 4-digit `year` from `releaseDate` when `year` is omitted.
- When `tags` is provided, the track's custom tags are replaced in the same database transaction (same normalization/limits as `PUT /api/tracks/{id}/tags`). Omit the field to leave tags unchanged.
- Marks `providerSource = "manual"`, `recognitionStatus = "manual"`, and protects edits across rescans when `metadataLocked` is `true`.
- When `writeFileTags: true`, writes tags + cover art into the audio file on disk (`409` if library is read-only).
Returns `{ "track": Track, "fileTagsWritten": boolean, "warning"?: string }`.

### `POST /api/tracks/{id}/artwork` & `DELETE /api/tracks/{id}/artwork`
Query params: `scope` (`"track"` | `"album"`, default `"track"`), `writeFileTags` (boolean, default `false`, `POST` only).
- `POST`: accepts raw image bytes, `multipart/form-data` (`file`), or JSON `{ "url": "https://..." }`. Validates PNG/JPEG/WebP/GIF magic bytes (`<= 10 MiB`, `415` on unsupported image, `413` if too large). Sets `artworkSource = "custom"`, locks metadata, and optionally embeds `CoverFront` into target audio files (`409` if `writeFileTags=true` and read-only). Returns `{ "track": Track, "updatedTracks": number, "artworkUrl": string, "fileTagsWritten": boolean }`.
- `DELETE`: clears `artworkUrl` and `artworkSource` on target track or album (`{ "track": Track, "updatedTracks": number }`).

## Song Recognition & File Organizer

### `RecognitionCandidate` Object
```json
{
  "provider": "musicbrainz",
  "providerId": "recording-mbid",
  "title": "Song Title",
  "artist": "Artist",
  "albumArtist": "Album Artist",
  "album": "Album",
  "releaseDate": "2024-05-17",
  "year": 2024,
  "trackNo": 1,
  "discNo": 1,
  "genre": "Electronic",
  "durationSecs": 215.0,
  "artworkUrl": "https://coverartarchive.org/release/.../front-500",
  "score": 0.96,
  "durationDiffSecs": -0.4
}
```

### `GET /api/recognition/search`
Query params: `q`, `title`, `artist`, `album`, `providers` (comma list from `musicbrainz,itunes,deezer`), `trackId` (optional, provides track duration/tags for scoring).
Returns `{ "query": string, "providersUsed": string[], "warnings": string[], "candidates": RecognitionCandidate[] }`.

### `POST /api/tracks/{id}/recognize`
Body (optional): `{ "providers"?: string[], "applyIfConfident"?: boolean, "minConfidence"?: number (default 0.78), "writeFileTags"?: boolean, "organizeFile"?: boolean }`.
Returns `{ "status": "matched" | "needs_review" | "unmatched", "applied": boolean, "best": RecognitionCandidate | null, "candidates": RecognitionCandidate[], "warnings": string[], "track": Track }`.

### `POST /api/tracks/{id}/match`
Body: `{ "candidate": RecognitionCandidate, "applyMetadata"?: boolean (default true), "applyArtwork"?: boolean (default true), "fetchLyrics"?: boolean (default true), "writeFileTags"?: boolean (default false), "organizeFile"?: boolean (default false), "lockMetadata"?: boolean (default true) }`.
Returns `{ "track": Track, "artworkApplied": boolean, "lyricsFound": boolean, "fileTagsWritten": boolean, "movedTo": string | null, "warnings": string[] }`.

### `POST /api/recognition/auto`, `GET /api/recognition/status`, & `POST /api/recognition/cancel`
- `POST /api/recognition/auto`: optional body `{ "minConfidence"?: number (default 0.80), "writeFileTags"?: boolean, "organizeFile"?: boolean, "trackIds"?: number[] }`. Returns `202 Accepted` `{ "started": boolean, "status": AutoRecognitionStatus }`.
- `GET /api/recognition/status`: returns `{ "running": boolean, "processed": number, "total": number, "matched": number, "needsReview": number, "failed": number }`.
- `POST /api/recognition/cancel`: requests cancellation -> `{ "cancelling": true }`.

### `POST /api/tracks/{id}/organize/preview` & `POST /api/tracks/{id}/organize`
Body (optional): `{ "template"?: string, "targetFolder"?: string, "fileName"?: string, "pruneEmptyDirs"?: boolean }`.
- `preview`: returns `{ "trackId": number, "fromRelPath": string, "toRelPath": string, "unchanged": boolean, "collision": boolean, "writable": boolean, "sidecars": string[] }` (`400` on path traversal).
- `organize`: moves audio file + matching `.lrc`/`.txt` sidecars (`409` on collision or read-only library), updates `relPath` in DB, and optionally prunes empty parent directories below library root. Returns `{ "moved": boolean, "fromRelPath": string, "toRelPath": string, "sidecarsMoved": string[], "track": Track }`.

### `POST /api/tracks/organize/batch`
Body: `{ "trackIds": number[], "template"?: string, "targetFolder"?: string, "dryRun"?: boolean (default false), "pruneEmptyDirs"?: boolean }`.
Returns `{ "dryRun": boolean, "writable": boolean, "items": [...], "movedCount": number, "unchangedCount": number, "collisionCount": number, "errorCount": number }`.

### `GET /api/albums`
Query params: `q`, `sort` (`title_asc` | `title_desc` | `artist_asc` | `year_desc` | `year_asc` | `added_desc` | `plays_desc` | `tracks_desc`).
`q` matches album title, album artist, or any custom tag on the album's tracks.
Returns `{ "albums": [{ "album", "albumArtist", "trackCount", "durationSecs", "year", "firstTrackId", "artworkUrl", "addedAt", "playCount" }] }`.

### `GET /api/artists`
Query params: `q`, `sort` (`name_asc` | `name_desc` | `tracks_desc` | `albums_desc` | `plays_desc`).
Returns `{ "artists": [{ "artist", "trackCount", "albumCount", "artworkUrl", "playCount", "durationSecs" }] }`.

## Playlists

- `GET /api/playlists` -> `{ "playlists": PlaylistSummary[] }` where `PlaylistSummary` includes `{ "id", "name", "description", "coverUrl", "previewArtworks": string[], "trackCount", "durationSecs", "createdAt", "updatedAt" }`.
- `POST /api/playlists` (`{ "name", "description"?, "coverUrl"?, "trackIds"? }`) -> `201 Created` with `PlaylistDetail` (`...PlaylistSummary, "tracks": [{ "entryId", "position", "addedAt", "track": Track }]`).
- `GET /api/playlists/{id}` -> `PlaylistDetail`.
- `PATCH /api/playlists/{id}` (`{ "name"?, "description"?, "coverUrl"? }`) -> `PlaylistDetail`.
- `DELETE /api/playlists/{id}` -> `{ "deleted": true, "id": number }`.
- `POST /api/playlists/{id}/tracks` (`{ "trackIds"?: number[], "trackId"?: number }`) -> `201 Created` with `PlaylistDetail`.
- `DELETE /api/playlists/{id}/tracks/{entry_id}` -> `PlaylistDetail`.
- `PUT /api/playlists/{id}/reorder` (`{ "entryIds": number[] }`) -> `PlaylistDetail`.

## Listening Stats

### `POST /api/stats/play`
Body: `{ "trackId": number, "source"?: string, "listenedSecs"?: number, "completed"?: boolean, "playedAt"?: number, "tzOffsetMinutes"?: number }`.
Returns `201 Created` `{ "ok": true, "eventId": number }`.

### `GET /api/stats`
Query params:
- `range`: `7d` | `30d` | `90d` | `year` | `all` (default `30d`)
- `tzOffsetMinutes`: optional client timezone offset (JS `getTimezoneOffset()`).
- `year`: optional `YYYY` (`1970..=2100`, inclusive local-year filter). Cannot be combined with `from`/`to`.
- `from` / `to`: optional `YYYY-MM-DD` dates (inclusive custom range; either side may be omitted). `400` when malformed or `from > to`.

When `year` is set the response `range` is `"year"`; when `from`/`to` is set it is `"custom"`.
Returns:
```json
{
  "range": "30d",
  "availableYears": [2026, 2025, 2024],
  "year": null,
  "from": null,
  "to": null,
  "totals": { "plays": 0, "completedPlays": 0, "listenedSecs": 0, "uniqueTracks": 0, "uniqueArtists": 0, "uniqueAlbums": 0 },
  "topTracks": [{ "trackId": 1, "title": "...", "artist": "...", "album": "...", "artworkUrl": null, "plays": 1, "listenedSecs": 120.0 }],
  "topArtists": [{ "artist": "...", "plays": 1, "listenedSecs": 120.0 }],
  "topAlbums": [{ "album": "...", "albumArtist": "...", "artworkUrl": null, "plays": 1, "listenedSecs": 120.0 }],
  "byHour": [{ "hour": 0, "plays": 0, "listenedSecs": 0 }],
  "byWeekday": [{ "weekday": 0, "plays": 0, "listenedSecs": 0 }],
  "byDate": [{ "date": "2026-11-27", "plays": 1, "listenedSecs": 120.0 }],
  "byMonth": [{ "month": "2026-11", "plays": 1, "listenedSecs": 120.0 }],
  "recentPlays": [{ "eventId": 1, "trackId": 1, "title": "...", "artist": "...", "album": "...", "artworkUrl": null, "playedAt": 1700000000, "source": "web", "listenedSecs": 120.0, "completed": true }]
}
```
`availableYears` contains descending distinct local years across all play events. `year`, `from`, and `to` echo the active filter (`null` when unused).

## Appearance, Site Identity & Uploads

### `GET /api/appearance` & `PUT /api/appearance`
Default fields & validated ranges:
- `siteName`: string (default `"Hitori"`)
- `tagline`: string (default `""`)
- `theme`: `"dark" | "light" | "system"` (default `"dark"`)
- `accentColor`: string (default `"#b6a0ff"`)
- `uiOpacity`: number `40..=100` (default `94`)
- `glassBlur`: number `0..=40` (default `16`)
- `backgroundDim`: number `0..=85` (default `35`)
- `nowPlayingOpacity`: number `40..=100` (default `88`)
- `sidebarSide`: `"left" | "right"` (default `"left"`)
- `sidebarCollapsed`: boolean (default `false`)
- `sidebarWidth`: number `180..=340` (default `220`)
- `defaultView`: `"grid" | "list"` (default `"grid"`)
- `backgroundUrl`, `bannerUrl`, `logoUrl`, `faviconUrl`, `publicBaseUrl`: string (empty, `/uploads/...`, or `http(s)://`)

### `POST /api/appearance/reset`
Resets all appearance settings to defaults and returns the `Appearance` object.

### `GET /api/appearance/export` & `POST /api/appearance/import`
Exports `{ "hitori": "appearance", "version": 1, "appearance": ... }` or imports a JSON export object.

### `POST /api/uploads/{kind}`
Valid `kind`: `background` | `banner` | `logo` | `favicon` | `playlist` | `radio`. Accepts either raw image body or `multipart/form-data` with a `file` field. Validates PNG, JPEG, WebP, GIF, or ICO magic bytes up to 10 MiB (`415` on unsupported bytes, `413` if oversized).
Returns `201 Created` `{ "kind": "...", "name": "<uuid>.<ext>", "url": "/uploads/<uuid>.<ext>", "size": number }`.

### `GET /uploads/{name}` & `GET /artwork/{name}`
Serves uploaded branding images and cached album artwork with `X-Content-Type-Options: nosniff` and immutable cache headers.

## Companion Devices, Chromecast & Providers

- `GET /api/devices`, `POST /api/devices/register`, `POST /api/devices/{id}/heartbeat`, `POST /api/devices/{id}/command` — see [COMPANION_API.md](COMPANION_API.md).
- `GET /api/cast/discover` -> `{ "available": boolean, "receivers": [...], "paired": [...], "error"?: string }`
- `POST /api/cast/pair` (`{ "receiver": "<uuid>" }`) -> `{ "ready": true, "id", "name", "paired" }`
- `POST /api/cast/unpair` (`{ "receiver": "<uuid>" }`) -> `{ "disconnected": boolean, "paired", "warning"?: string }`
- `GET /api/cast/status?receiver=<uuid>` -> receiver status + `trackId` + `paired`
- `POST /api/cast/play` (`{ "receiver": "<uuid>", "trackId": number, "position"?: number, "paused"?: boolean }`)
- `POST /api/cast/command` (`{ "receiver": "<uuid>", "command": "play|pause|seek|volume|stop|disconnect", "value"?: number }`)
  - `disconnect` closes the active Default Media Receiver and socket using the bridge's unpair cleanup, but **does not** change the persisted `castPaired` list. It returns `{ "disconnected": true, "receiver": "<uuid>", "wasConnected": boolean, "paired": [...], "warning"?: string }` and is safe to call repeatedly.
  - If the Chromecast bridge process is not running (for example immediately after a Hitori restart), `disconnect` does not spawn/reconnect it; it returns `wasConnected: false` with a warning while keeping the pairing. This means a cast that survived the server restart may keep playing until it is disconnected from the device or a new cast command starts a fresh bridge.
- `GET /api/providers` -> `{ "downloadsEnabled": boolean, "providers": [{ "id", "name", "kind", "status", "capabilities", "enabled", "configurable", "version", "description" }] }` (`status` is `"active" | "unavailable" | "planned"`)
- `PUT /api/providers/{id}` (`{ "enabled": boolean }`) -> toggles configurable providers (`musicbrainz`, `itunes`, `deezer`, `lrclib`, `obscura-browser`, `yt-dlp`, `spotdl`); returns `{ "provider": ProviderInfo, "downloadsEnabled": boolean, "providers": ProviderInfo[] }`.

## Web Search (Obscura) & Downloads (`yt-dlp` / `spotDL` / SoundCloud)

### `GET /api/acquisition/tools`
Returns server-side tool detection and writability:
```json
{
  "obscura": { "available": true, "command": "obscura", "version": "obscura 0.2.7" },
  "ytdlp": { "available": true, "command": "yt-dlp", "version": "2025.03.27" },
  "spotdl": { "available": true, "command": "spotdl", "version": "4.2.10" },
  "ffmpeg": { "available": true, "command": "ffmpeg", "version": "ffmpeg version ..." },
  "libraryWritable": true
}
```

### `GET /api/web-search`
Query params: `q` (1..160 chars), `sources` (comma list from `youtube,spotify,soundcloud`, default `youtube,spotify,soundcloud`), `type` (`"tracks"` default | `"playlists"`; unknown values return `400`).
Runs Obscura headless browser queries against YouTube (`www.youtube.com/results`), Spotify (`open.spotify.com/search/<query>/tracks`, or `/playlists` when `type=playlists`; YouTube playlist searches add `sp=EgIQAw%3D%3D`), and SoundCloud (`soundcloud.com/search/sounds?q=<query>`) and returns:
`{ "query": string, "sourcesUsed": string[], "warnings": string[], "results": WebSearchResult[] }`
where `WebSearchResult` includes `{ "source": "youtube"|"spotify"|"soundcloud", "id", "url", "title", "artist", "album", "durationSecs", "thumbnailUrl", "published", "downloader": "yt-dlp"|"spotdl", "explicit", "kind": "track"|"playlist", "trackCount": number | null }`.
- `type=tracks` (default) keeps the existing behaviour and emits `kind: "track"`, `trackCount: null`. SoundCloud results are `kind: "track"` with `downloader: "yt-dlp"` and canonical URLs on `soundcloud.com/<user>/<slug>` (or `on.soundcloud.com` short links); SoundCloud app routes such as `/search`, `/discover`, `/you`, and `/stream` are rejected, and duplicate tracks are removed.
- `type=playlists` returns up to 16 playlists per source with `kind: "playlist"`, canonical playlist URLs (`youtube.com/playlist?list=…`, `open.spotify.com/playlist/…`), the channel/creator as `artist`, and YouTube `trackCount` when the result exposes a video count. `soundcloud` is accepted in `sources` but contributes no playlist results (SoundCloud playlist downloads are not supported).
- When more than one source is selected, results are interleaved so each source is represented near the top; the 120-second cache key includes `type`, the ordered source list, and the lowercased query.

### `POST /api/downloads/playlist/preview`
Read-only playlist preview; writes nothing and works with a read-only library.
- Body: `{ "url": string }` (must be a supported YouTube/Spotify playlist URL, otherwise `400`).
- Spotify previews use the public embed expansion (or the authenticated Obscura CDP expansion when Spotify cookies are saved and Obscura is available); YouTube previews require `yt-dlp` (`503` when missing).
- Returns `200 OK` with the playlist metadata plus normalized entries:
```json
{
  "playlist": {
    "name": "Playlist name",
    "source": "youtube",
    "downloader": "yt-dlp",
    "url": "https://www.youtube.com/playlist?list=...",
    "thumbnailUrl": "https://... | null",
    "count": 24,
    "totalCount": 120,
    "truncated": true,
    "authenticated": false
  },
  "tracks": [
    {
      "index": 1,
      "url": "https://www.youtube.com/watch?v=...",
      "title": "Song",
      "artist": "Channel / Artist",
      "durationSecs": 215.4,
      "thumbnailUrl": "https://... | null",
      "previewUrl": "https://p.scdn.co/mp3-preview/... | null",
      "source": "youtube",
      "downloader": "yt-dlp"
    }
  ]
}
```
- At most 5000 tracks are returned (`count`); `totalCount` is the source-reported size and `truncated` is true when it exceeds 5000. Spotify durations come from the embed `duration` field (milliseconds) and YouTube durations from yt-dlp seconds.
- `previewUrl` is the Spotify 30-second MP3 preview from the embed `audioPreview.url` when it is a valid `https://` URL; otherwise `null` (always `null` for YouTube).
- Spotify per-track `thumbnailUrl` covers are hydrated on preview via the public oEmbed endpoint (`https://open.spotify.com/oembed?url=<track>`), with at most 12 concurrent requests, a 4s per-request timeout, a 6s overall batch timeout, and a bounded in-memory cache. When hydration fails or times out, the playlist-level cover is kept as fallback. Hydration runs only for this preview endpoint; playlist queueing does not call oEmbed.

### `POST /api/downloads`, `GET /api/downloads`, `GET /api/downloads/{id}`, & `DELETE /api/downloads/{id}`
- `POST /api/downloads`: body `{ "source": "youtube"|"spotify"|"soundcloud", "url": string, "title": string, "artist"?: string, "album"?: string|null, "thumbnailUrl"?: string|null, "downloader"?: "yt-dlp"|"spotdl", "audioFormat"?: "mp3"|"flac"|"opus"|"m4a"|"ogg"|"wav", "autoMatch"?: boolean, "writeFileTags"?: boolean, "organizeFile"?: boolean }`.
  Validates URL and tool availability (`400` invalid input, `409` read-only library, `503` missing server binary) and returns `202 Accepted` `{ "job": DownloadJob }`.
  SoundCloud accepts `soundcloud.com/<user>/<slug>` track URLs and `on.soundcloud.com` short links only (`/search`, `/discover`, `/you`, `/stream`, and playlist/set paths are rejected) and always uses `yt-dlp`; requesting `spotdl` returns `400`.
  Background worker downloads via `yt-dlp` (with `--write-info-json --add-metadata --embed-thumbnail`) or `spotdl`, pulls all extracted metadata + cover artwork, imports & organizes the track into the library, and auto-matches against MusicBrainz/iTunes/Deezer + LRCLIB when `autoMatch` is true. SoundCloud metadata and artwork come from the same yt-dlp info JSON path.
- `GET /api/downloads`: returns newest 50 jobs `{ "jobs": DownloadJob[] }` where `DownloadJob` includes `{ "id", "source", "downloader", "sourceUrl", "sourceTitle", "sourceArtist", "sourceAlbum", "thumbnailUrl", "audioFormat", "status": "queued"|"downloading"|"importing"|"matching"|"completed"|"failed", "stageMessage", "trackId", "fileRelPath", "extractedMeta", "matchStatus", "matchScore", "matchProvider", "error", "createdAt", "updatedAt", "track": Track | null }`.
- `GET /api/downloads/{id}` -> `{ "job": DownloadJob }`.
- `DELETE /api/downloads/{id}` -> removes finished/failed job (`{ "deleted": true, "id" }`, `409` if still running).

### `POST /api/downloads/playlist`
Expands a public YouTube or Spotify playlist and queues one normal download job per track, reusing the single-track pipeline. Supports queueing only a selected subset without re-scraping. SoundCloud playlist/set URLs are not supported (single SoundCloud tracks use `POST /api/downloads`).
- Request body:
  ```json
  {
    "url": "https://...",
    "audioFormat"?: "mp3"|"flac"|"opus"|"m4a"|"ogg"|"wav",
    "autoMatch"?: boolean,
    "writeFileTags"?: boolean,
    "organizeFile"?: boolean,
    "tracks"?: [{ "url": string, "title"?: string, "artist"?: string, "thumbnailUrl"?: string, "downloader"?: "yt-dlp"|"spotdl" }],
    "playlistName"?: string,
    "selectedUrls"?: string[]
  }
  ```
- URL detection: `open.spotify.com` playlist URLs (including `/intl-xx/playlist/<id>`); YouTube `youtube.com`, `www.youtube.com`, `music.youtube.com`, and `youtu.be` URLs that include a non-empty `list` query parameter (`watch?list=…` or `/playlist?list=…`). Spotify track/album URLs and YouTube watch URLs without `list` are rejected with `400` (`"Only playlist URLs are supported"`).
- **`tracks` provided and non-empty:** validates each track URL against the playlist source (`youtube` → watch/shorts/youtu.be; `spotify` → track URLs), deduplicates by canonical URL, and enqueues only those tracks immediately without re-scraping the playlist. Capped at 5000 input tracks. `downloader` may be overridden per track (`yt-dlp`/`spotdl`; YouTube tracks require `yt-dlp`); the album name is `playlistName` or `"Selected Tracks"`.
- **`selectedUrls` provided and non-empty:** expands the playlist with the normal path and keeps only entries whose canonical URL is selected (`400` when none match).
- Otherwise expands and enqueues all entries (existing behaviour).
- Spotify expansion reads the public embed page (`https://open.spotify.com/embed/playlist/<id>`) and its `__NEXT_DATA__` payload; no Spotify API key is required. When saved Spotify cookies are present and Obscura is installed, expansion also runs an authenticated loopback CDP browser session (`obscura serve`) to load the full virtualized playlist (up to 5000 tracks), merging `previewUrl` from the public embed and falling back to the embed if the authenticated result is unavailable or shorter. YouTube expansion runs `yt-dlp --flat-playlist --dump-single-json` (120s timeout).
- `playlist.authenticated` is `true` only for playlists expanded through that authenticated Spotify CDP session. Successful Spotify expansions are cached for 5 minutes (32 playlists max) and the cache is cleared whenever the Spotify cookies change.
- At most **5000** tracks are expanded per playlist (`MAX_PLAYLIST_TRACKS`, playlist-end / track list truncation); canonical track URLs are deduplicated while preserving playlist order. Unplayable Spotify tracks and null/missing YouTube entries are skipped.
- Validates the library, provider(s), and required tool (`tracks` selections validate providers but defer binary probing to the worker) and returns `202 Accepted`:
```json
{
  "playlist": { "source": "youtube" | "spotify", "name": "Playlist name", "count": 12 },
  "jobs": [DownloadJob]
}
```
- Errors: `400` invalid/unsupported URL, mismatched track URL, invalid downloader override, oversized selection, empty playlist source or no matching selected URLs; `409` read-only library; `503` required server tool missing; `502` upstream expansion failure (Spotify embed fetch/parse or yt-dlp exit error).

### `GET`, `PUT`, & `DELETE /api/downloads/cookies`
Manages a server-side Netscape-format YouTube `cookies.txt` used by both `yt-dlp` (`--cookies`) and `spotdl` (`--cookie-file`) to bypass headless YouTube bot checks. Contents are never returned.
- `GET` -> `{ "present": boolean, "updatedAt": number | null, "bytes": number | null, "pairingToken": string }` (`updatedAt` is Unix seconds; both time/size null when absent). `pairingToken` is a lazily generated 32-char hex secret used by the browser extension and the Settings UI; it is stored in `<data>/download-cookie-token.txt` with `0600` permissions.
- `PUT` body `{ "content": string }` -> validates Netscape format (at least one 7-field tab-separated, non-comment line; max 1 MiB), stores atomically with `0600` permissions, returns the same status object. `400` with `{ "error": ... }` on invalid content.
- `DELETE` -> removes the stored cookie file and returns the same status object (`present: false`).
- `PUT` and `DELETE` require the header `X-Hitori-Cookie-Token: <pairingToken>`; missing or invalid returns `401` `{ "error": "Invalid or missing cookie pairing token" }`. `GET` is unauthenticated.
- The companion Chrome/Edge extension in `extensions/hitori-cookie-sync/` reads `*.youtube.com` cookies and pushes them through this endpoint with the pairing token.

### `GET`, `PUT`, & `DELETE /api/downloads/spotify-cookies`
Manages `<data>/spotify-cookies.json`, a normalized JSON cookie array used by the authenticated Obscura CDP Spotify playlist expansion. Contents are never returned.
- `GET` -> `{ "present": boolean, "updatedAt": number | null, "bytes": number | null, "cookieCount": number, "hasAuthCookie": boolean, "pairingToken": string }`. `hasAuthCookie` is true only when a cookie named `sp_dc` has a non-empty trimmed value. `pairingToken` is the same lazy 32-char hex token used by `/api/downloads/cookies` (`X-Hitori-Cookie-Token`).
- `PUT` accepts either:
  - `{ "cookies": Cookie[] }` — browser-extension JSON cookie objects, or
  - `{ "content": string }` — a raw JSON cookie array string or a Netscape `cookies.txt` file.
  Only cookies whose domain is `spotify.com` or `*.spotify.com` (leading `.` stripped, case-insensitive) and that have a non-empty `name` are kept. `sameSite` normalizes to `"None" | "Lax" | "Strict"`, `path` defaults to `/`, and `secure`/`httpOnly`/`hostOnly` are booleans. `expires` is a Unix timestamp or `null` for session cookies. Zero valid cookies returns `400`; payloads over 256 KiB return `413`. The normalized array is written atomically with `0600` permissions and clears the Spotify playlist cache.
- `DELETE` removes the file (ignoring `NotFound`), clears the Spotify playlist cache, and returns the empty status object.
- `PUT` and `DELETE` require `X-Hitori-Cookie-Token: <pairingToken>`; missing or invalid returns `401`.

## Internet Radio

Bookmarked internet-radio stations with playlist import and ICY now-playing metadata.

### `Station` Object
```json
{
  "id": 1,
  "name": "Radio One",
  "url": "https://stream.example/live",
  "genre": "Electronic",
  "logoUrl": "https://example/logo.png",
  "createdAt": 1700000000,
  "lastPlayedAt": 1700000100,
  "playCount": 3
}
```
`genre`, `logoUrl`, and `lastPlayedAt` are `null` when unset. `createdAt` and `lastPlayedAt` are Unix seconds. Only `http`/`https` stream URLs are accepted.

### `GET /api/radio`
Returns `{ "stations": Station[] }`, sorted case-insensitively by name.

### `POST /api/radio`
Body `{ "url": string, "name"?: string, "genre"?: string, "logoUrl"?: string }`. When `name` is omitted or blank it defaults to the URL host (without a leading `www.`). Returns `201` with `{ "station": Station }`.
- `400` when the URL is missing/invalid or the name is not 1-200 characters.
- `409` when the URL is already bookmarked.

### `POST /api/radio/import`
Body `{ "url": string }`. Fetches the URL (10s timeout, maximum 512 KB) and imports the stations it describes. Returns `{ "stations": Station[], "imported": number, "skipped": number }`, where `stations` are the newly created entries and `skipped` counts invalid entries, duplicates, and entries beyond the 200-entry cap.
- Detects M3U/M3U8 (`#EXTM3U`, `#EXTINF:<secs>,<name>` followed by a stream URL) and PLS (`[playlist]`, `FileN=`, `TitleN=`). Relative stream URLs are resolved against the playlist URL.
- When the response is a single direct stream URL/body with no playlist markers (or an audio content type), one station is created named from the URL host.
- Only valid `http`/`https` URLs are inserted; URLs already in the library are skipped. At most 200 stations are imported per request.
- Errors: `400` invalid URL or no stream URLs found; `502` upstream fetch failure, timeout, or a playlist larger than 512 KB.

### `PATCH /api/radio/{id}`
Body `{ "name"?: string, "genre"?: string|null, "logoUrl"?: string|null }`. Updates only the supplied fields; `null` clears `genre`/`logoUrl`. Returns `{ "station": Station }` (`400` invalid name, `404` unknown station).

### `DELETE /api/radio/{id}`
Removes the bookmark and returns `{ "deleted": true, "id": number }` (`404` when absent).

### `POST /api/radio/{id}/played`
Increments `playCount` and sets `lastPlayedAt` to the current Unix time. Returns `{ "station": Station }`.

### `GET /api/radio/{id}/metadata`
Returns `{ "title": string|null, "artist": string|null, "streamTitle": string|null }` by reconnecting to the station with `Icy-MetaData: 1` and `User-Agent: Hitori/0.1`, reading `icy-metaint`, then the ICY metadata block and its `StreamTitle='...';` field.
- `Artist - Title` stream titles are split into `artist`/`title`; otherwise both are `null` and only `streamTitle` is set.
- Responses are cached in memory per station for 15 seconds (including empty results). `502`-style network failures/timeouts degrade to all-null metadata rather than an error.
- HLS stations (`.m3u8`) have no ICY metadata and return all-null values immediately.
- `404` when the station does not exist.

