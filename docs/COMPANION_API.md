# Hitori Companion Device Protocol

External desktop, mobile, or headless player companions register with Hitori, stream tracks over HTTP, poll for commands via heartbeat, and report playback scrobbles.

## HTTP and authentication

Use the Hitori base URL for every request, media URL, and polling operation. For remote access, point an outbound HTTPS tunnel at the existing Hitori HTTP listener (port 8100 by default). The Android client uses the tunnel HTTPS URL and needs no dedicated listener, inbound port forwarding, or WebSocket connection.

- On first launch, an operator gets the one-time code from the Hitori startup log or sets HITORI_SETUP_CODE on the server. GET /api/auth/status reports whether setup is required and whether the request is authenticated.
- POST /api/auth/setup accepts JSON with setupCode, username, and password. After setup, POST /api/auth/login accepts username and password. Send X-Hitori-Auth-Mode: bearer in either request from a native client. Save the returned token in secure app storage.
- Send Authorization: Bearer <token> with private requests, including library media, artwork, and device heartbeat. A 401 means the client must sign in again. Sessions expire after seven days and are cleared on a server restart. POST /api/auth/logout revokes the current token.
- Library playback uses GET /api/tracks/{id}/stream. Send a Range header for byte-range requests on seekable streams. Keep the Authorization header on media requests.

## Listening sessions

- An authenticated host creates a room with POST /api/listening/rooms and publishes queue and playback state with PUT /api/listening/rooms/{roomId}/state. The body contains queue (track IDs), trackId (or null), queueIndex, positionSecs, and playing. DELETE /api/listening/rooms/{roomId} ends it.
- Share inviteCode through the fragment of a /listen URL. POST /api/listening/join takes inviteCode in JSON and returns roomId, guestToken, expiresAt, and the initial state.
- Poll GET /api/listening/guest/{roomId}/state using the guest Bearer token. The response wraps state, including queue, trackId, queueIndex, positionSecs, playing, updatedAt, revision, and serverTime. State timestamps use Unix milliseconds. While playing, estimate the position by adding (serverTime - updatedAt) / 1000 to positionSecs.
- Guests stream queued tracks through GET /api/listening/guest/{roomId}/tracks/{trackId}/stream. Android should send the guest token in Authorization. Guests cannot write playback state or browse the host library.
- Hosts can rotate or revoke invites at /api/listening/rooms/{roomId}/invite with POST or DELETE. Rooms are held in memory and end on server restart. Treat invitation links and guest tokens as credentials.

## 1. Registration
`POST /api/devices/register`

Request:
```json
{
  "id": "optional-stable-device-id",
  "name": "Living Room Player",
  "kind": "companion",
  "capabilities": ["play", "pause", "seek", "volume", "queue"]
}
```
- `id`: optional `1..64` chars matching `[A-Za-z0-9_-]`; generated UUID v4 if omitted.
- `name`: required `1..100` characters.

Response (`201 Created`):
```json
{
  "id": "living-room-1",
  "name": "Living Room Player",
  "kind": "companion",
  "capabilities": ["play", "pause", "seek", "volume", "queue"],
  "state": {},
  "registeredAt": 1700000000,
  "lastSeen": 1700000000,
  "online": true,
  "heartbeatIntervalSecs": 5
}
```

## 2. Heartbeat & Command Polling
Companions poll `POST /api/devices/{id}/heartbeat` every ~5 seconds (devices stay marked `online: true` for `30` seconds after `lastSeen`).

Request (body optional):
```json
{
  "state": {
    "playing": true,
    "paused": false,
    "trackId": 42,
    "position": 63.5,
    "duration": 215.0,
    "volume": 80
  }
}
```

Response (`200 OK`) drains pending commands in FIFO order:
```json
{
  "ok": true,
  "serverTime": 1700000005,
  "commands": [
    { "id": 12, "type": "load", "trackId": 42, "issuedAt": 1700000003 },
    { "id": 13, "type": "volume", "value": 65, "issuedAt": 1700000004 }
  ]
}
```

## 3. Remote Control Dispatch
UI clients list devices via `GET /api/devices` and enqueue commands via `POST /api/devices/{id}/command` (queue capacity capped at 100 pending commands):
```json
{
  "type": "play",
  "trackId": 42,
  "trackIds": [42, 43],
  "position": 0,
  "value": 50
}
```
Supported `type` values: `play`, `pause`, `next`, `previous`, `seek`, `volume`, `stop`, `load`, `queue`.
Response: `202 Accepted` `{ "queued": true, "commandId": 12 }`.

## 4. Streaming & Play Reporting
- Fetch track metadata from `GET /api/tracks/{id}` and audio bytes from `GET /api/tracks/{id}/stream` (HTTP `Range` supported; add `?transcode=mp3` if MP3 is needed).
- Report completed/scrobbled plays to `POST /api/stats/play` with `"source": "companion"` and `"tzOffsetMinutes"`.
