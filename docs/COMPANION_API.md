# Hitori Companion Device Protocol

External desktop, mobile, or headless player companions register with Hitori, stream tracks over HTTP, poll for commands via heartbeat, and report playback scrobbles.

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
