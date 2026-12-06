# Hitori Home Assistant Add-on

Self-hosted music player with local and SMB library support, Internet Radio, Chromecast output, synced lyrics with Romaji transliteration, and Discover downloads.

## First launch after installing or upgrading

Open Hitori and create the administrator account. The one-time setup code is printed in the add-on log at startup. If log_level is set to error, switch to warn or info and restart the add-on to see the code. Existing library data stays in /data.

For remote use, point an HTTPS tunnel at the existing Hitori HTTP listener. Use the tunnel URL for Hitori and native clients. Complete administrator setup before sharing that URL.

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

## MediaBridge Playback

To enable MediaBridge, set `mediabridge_url` to the receiver's HTTP or HTTPS origin, for example `http://192.168.1.60:8765`. Optionally set `mediabridge_name` to change the display name from **MediaBridge**. Set `public_url` to a Hitori address that the receiver can reach, then select MediaBridge in **Playback devices**. Leave `mediabridge_url` empty to disable the integration.

## AudioMuse-AI Recommendations & Wrapped Stats

AudioMuse-AI is bundled and runs locally inside the Hitori container by default (`audiomuse_enabled: true`), along with a local PostgreSQL database stored under `/data/audiomuse-pg`. No external containers or manual token setup are required:

- Hitori automatically connects to the embedded AudioMuse-AI instance over `127.0.0.1` and triggers background sonic analysis whenever your library changes.
- Automatic playlists (**Made for you**, **Because you listen to…**, mood mixes, genre mixes, era mixes, and **Rediscover**) and **Recommended for you** songs are generated in the background and appear automatically on the **Overview** and **Playlists** pages.
- Genre, era, streak, and AudioMuse mood/vibe insights power the **Stats & Wrapped** page.
- Set `audiomuse_enabled: false` on low-RAM hardware if you want to disable the embedded analyzer, or set `audiomuse_url` to point to an external AudioMuse-AI instance instead.

## Discover Tools & Cookies

Obscura, Deno, `yt-dlp`, `spotdl`, `ffmpeg`, and `pykakasi` are preinstalled inside the image.

- Database (`hitori.db`), downloaded artwork, station logos/uploads, and YouTube/Spotify cookies are stored persistently in `/data`.
- The older Chrome/Edge cookie sync extension does not authenticate against this release. To update downloader cookies, sign in to Hitori and upload `cookies.txt` / Spotify cookies under **Settings → General**.
