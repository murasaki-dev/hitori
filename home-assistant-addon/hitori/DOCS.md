# Hitori Home Assistant Add-on

Self-hosted music player with local and SMB library support, Internet Radio, Chromecast output, synced lyrics with Romaji transliteration, and Discover downloads.

## Configuration

| Option | Default | Description |
| --- | --- | --- |
| `port` | `8100` | Port Hitori listens on (`0.0.0.0:<port>`). Note: `webui` defaults to port `8100`. |
| `library_path` | `/media/music` | Local music directory inside the add-on container (`media:rw` and `share:rw` are both mounted). |
| `public_url` | `""` | Optional base URL (for example `http://192.168.1.50:8100`) sent to Chromecast receivers for track streams and artwork. |
| `cast_hosts` | `""` | Optional comma-separated IP list of Chromecast devices when automatic mDNS discovery cannot cross subnets/VLANs. |
| `log_level` | `info` | Server log verbosity (`error`, `warn`, `info`, `debug`). |

## Library Storage (Local Media vs. SMB)

- **Local files:** Place music under `/media/music` in Home Assistant (accessible via the Home Assistant Media folder or Samba add-on) and keep `library_path: /media/music`.
- **SMB/NAS share:** You can switch directly from Local mode to any SMB2/SMB3 network share inside Hitori's **Settings → General → Library Storage** UI without modifying the add-on options.

## Chromecast & Host Networking

This add-on sets `host_network: true` so `pychromecast` mDNS discovery can reach Chromecast / Google Cast receivers on your LAN automatically. If Hitori runs behind a reverse proxy or your Cast device cannot reach the auto-detected IP, set `public_url` (for example `http://<HA-IP>:8100`). If mDNS is blocked across VLANs, add receiver IPs in `cast_hosts`.

## Discover Tools & Cookies

Obscura, Deno, `yt-dlp`, `spotdl`, `ffmpeg`, and `pykakasi` are preinstalled inside the image.

- Database (`hitori.db`), downloaded artwork, station logos/uploads, and YouTube/Spotify cookies are stored persistently in `/data`.
- To export cookies cleanly from Chrome/Edge, use the browser extension in the main Hitori repository or upload `cookies.txt` / Spotify cookies under **Settings → General**.
