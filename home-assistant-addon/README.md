# Hitori — Home Assistant Custom Local App (Add-on)

The [`hitori/`](hitori/) directory inside this folder is a self-contained Home Assistant local app / add-on supporting both `amd64` and `aarch64` (`arm64`) hosts.

> **Why is `hitori/` only ~2.2 MB?**
> It is a Docker build context rather than a prebuilt container archive. It bundles Hitori's Rust source (`app/src/`, `Cargo.toml`, `Cargo.lock`), prebuilt SvelteKit UI (`app/web/build/`), Chromecast helper (`app/docker/cast.py`), and `Dockerfile`. When you click **Install** in Home Assistant, Supervisor builds the Docker image on the device—compiling `hitori` natively for your CPU (`amd64` or `aarch64`) and bundling AudioMuse-AI, embedded PostgreSQL 15, `obscura`, `deno`, `yt-dlp`, `spotdl`, `ffmpeg`, `pykakasi`, and `pychromecast`.

## Upload & Install on Home Assistant

1. **Access your Home Assistant `/addons` directory** using one of:
   - **Samba Share:** Open `\\<home-assistant-ip>\addons` in Windows Explorer.
   - **SSH / SCP (`Advanced SSH & Web Terminal`):** Upload to `/addons/hitori/`.
   - **Studio Code Server:** Copy the folder into `/addons/hitori`.

2. Refresh `hitori/app/` cleanly:
   ```powershell
   powershell -ExecutionPolicy Bypass -File C:\Users\Ryuji\Documents\Hitori\home-assistant-addon\sync-addon.ps1
   ```
3. Bump `version` in `hitori/config.yaml` and add the release to `hitori/CHANGELOG.md`.
4. Re-upload `home-assistant-addon\hitori` to `/addons/hitori/`. In the Home Assistant App Store, choose **Check for updates**, then open Hitori and choose **Update**.

### Docker image size

The `hitori/` directory is a build context (~1.75 MB) containing Rust source (`app/src/`, `Cargo.toml`, `Cargo.lock`) and the prebuilt SvelteKit UI (`app/web/build/`). When you click **Install**, Supervisor builds the Docker image on your device—compiling `hitori` natively for your CPU architecture (`amd64` or `aarch64/arm64`) and installing `obscura`, `deno`, `yt-dlp`, `spotdl`, `ffmpeg`, `pykakasi`, and `pychromecast`. The first build takes a few minutes; subsequent builds are instant since Docker uses layer caching.

## MediaBridge setup

Open Hitori's **Settings > Playback** and add a named MediaBridge client using its full origin, for example `http://192.168.1.50:8765`. The native receiver uses HTTP on default port 8765; enter the actual custom port if configured. Bare IPs are not accepted. UI client entries persist in Hitori's SQLite database and can be edited or removed in settings.

Optionally configure `HITORI_MEDIABRIDGE_URL` and `HITORI_MEDIABRIDGE_NAME` (or the corresponding Home Assistant options). This adds a read-only environment entry alongside saved UI clients; change that entry through environment/Home Assistant configuration.

Connectivity must work in both directions: Hitori must reach the MediaBridge receiver, including its `GET /status` endpoint, and MediaBridge must reach Hitori's public HTTP(S) origin to fetch signed music streams. Set `HITORI_PUBLIC_URL` or Hitori's appearance public base URL to an address reachable from the receiver. Check published ports, routing, and firewalls. Inside Docker, `localhost` means the container itself; it does not point to another container or the host.
