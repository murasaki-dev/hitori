# Hitori — Home Assistant Custom Local App (Add-on)

The [`hitori/`](hitori/) directory inside this folder is a self-contained Home Assistant local app / add-on supporting both `amd64` and `aarch64` (`arm64`) hosts.

> **Why is `hitori/` only ~1.75 MB?**
> It is a Docker build context rather than a prebuilt container archive. It bundles Hitori's Rust source (`app/src/`, `Cargo.toml`, `Cargo.lock`), prebuilt SvelteKit UI (`app/web/build/`), Chromecast helper (`app/docker/cast.py`), and `Dockerfile`. When you click **Install** in Home Assistant, Supervisor builds the Docker image on the device—compiling `hitori` natively for your CPU (`amd64` or `aarch64`) and installing `obscura`, `deno`, `yt-dlp`, `spotdl`, `ffmpeg`, `pykakasi`, and `pychromecast`.

## Upload & Install on Home Assistant

1. **Access your Home Assistant `/addons` directory** using one of:
   - **Samba Share:** Open `\\<home-assistant-ip>\addons` in Windows Explorer.
   - **SSH / SCP (`Advanced SSH & Web Terminal`):** Upload to `/addons/hitori/`.
   - **Studio Code Server:** Copy the folder into `/addons/hitori`.
   *(On newer Home Assistant OS versions using `apps`/`local_apps`, `/addons` remains the host share path for local apps — copy the entire `hitori` folder so `config.yaml` is at `/addons/hitori/config.yaml`.)*
2. Copy **`C:\Users\Ryuji\Documents\Hitori\home-assistant-addon\hitori`** (including its `app/` subfolder) to `/addons/hitori/`.
3. In Home Assistant UI, open **Settings → Apps → App Store** (or **Settings → Add-ons → Add-on Store** on older versions).
4. Click the **⋮** menu (top-right) → **Check for updates** (or reload the browser page), then scroll to **Local apps** (**Local add-ons**).
   - *Troubleshooting:* If Hitori still does not appear, check **Settings → System → Logs → Supervisor** for manifest validation errors.
5. Select **Hitori**, click **Install** (the first Docker build compiles Rust crates and takes a few minutes), configure options if needed, and click **Start** → **Open Web UI**.

## Updating After Code Changes

Before re-uploading `hitori/` after editing Hitori's backend (`src/`), frontend (`web/`), or `docker/cast.py`:

1. Rebuild the frontend if `web/` changed:
   ```powershell
   cd C:\Users\Ryuji\Documents\Hitori\web
   npm run build
   ```
2. Refresh `hitori/app/` cleanly:
   ```powershell
   powershell -ExecutionPolicy Bypass -File C:\Users\Ryuji\Documents\Hitori\home-assistant-addon\sync-addon.ps1
   ```
3. Bump `version` in `hitori/config.yaml` and add the release to `hitori/CHANGELOG.md`.
4. Re-upload `home-assistant-addon\hitori` to `/addons/hitori/`. In the Home Assistant App Store, choose **Check for updates**, then open Hitori and choose **Update**.
