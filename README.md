# Hitori

Self-hosted music player built with Rust (Axum + SQLite) and SvelteKit, designed for local and SMB/NAS music libraries with embedded [AudioMuse-AI](https://github.com/NeptuneHub/AudioMuse-AI) sonic analysis.

## Highlights

- **Embedded AudioMuse-AI & Background Recommendations**: Runs AudioMuse-AI + PostgreSQL 15 locally inside the same container. Automatically analyzes your library in the background and populates Netflix-style **Made for you** automatic playlists and **Recommended for you** songs on the Overview page.
- **Stats & Wrapped**: Spotify Wrapped-style listening showcase with Top Genres, Eras/Decades, AudioMuse Sound Vibes, listening streaks, Sound Persona, and an interactive Wrapped Story card deck.
- **Live Track Matching**: Match and enrich track metadata, artwork, and synced lyrics directly from the Now Playing bar without interrupting playback.
- **Flexible Libraries & Playback**: Local folders or SMB2/SMB3 shares, synced lyrics with Romaji transliteration, Chromecast, MediaBridge, synchronized listening rooms, Internet Radio, and Discover downloads (`yt-dlp`, `spotdl`, `obscura`).

---

## Install with Docker (Linux)

### 1. Clone the repository

```bash
git clone http://192.168.0.199:3000/homelab/hitori.git
cd hitori
```

### 2. Build the Docker image

The `home-assistant-addon/hitori` directory contains the self-contained Docker build context (Rust source, prebuilt SvelteKit UI, Chromecast helper, and embedded AudioMuse-AI runtime).

```bash
# On x86_64 / amd64:
docker build -t hitori:latest ./home-assistant-addon/hitori

# On ARM64 / aarch64 (e.g. Raspberry Pi 4/5, Orange Pi):
docker build \
  --build-arg BUILD_FROM=ghcr.io/home-assistant/aarch64-base-debian:bookworm \
  -t hitori:latest \
  ./home-assistant-addon/hitori
```

> **Note:** The first build downloads the AudioMuse-AI models and compiles Hitori natively for your CPU, which can take 20–40 minutes depending on hardware. Subsequent rebuilds reuse Docker's layer cache and are much faster.

### 3. Run the container

**Option A — `docker run` (bridge networking):**

```bash
docker run -d \
  --name hitori \
  --restart unless-stopped \
  -p 8100:8100 \
  -v hitori-data:/data \
  -v /path/to/your/music:/media/music \
  hitori:latest
```

**Option B — `docker run` with host networking (recommended on Linux for automatic Chromecast mDNS discovery):**

```bash
docker run -d \
  --name hitori \
  --restart unless-stopped \
  --network host \
  -v hitori-data:/data \
  -v /path/to/your/music:/media/music \
  hitori:latest
```

**Option C — `docker-compose.yml`:**

```yaml
services:
  hitori:
    build:
      context: ./home-assistant-addon/hitori
      # Uncomment for ARM64 hosts:
      # args:
      #   BUILD_FROM: ghcr.io/home-assistant/aarch64-base-debian:bookworm
    image: hitori:latest
    container_name: hitori
    restart: unless-stopped
    network_mode: host # Or remove this line and uncomment ports below
    # ports:
    #   - "8100:8100"
    volumes:
      - hitori-data:/data
      - /path/to/your/music:/media/music

volumes:
  hitori-data:
```

Start with:

```bash
docker compose up -d --build
```

### 4. First-time setup

1. View the one-time administrator setup code from the container logs:
   ```bash
   docker logs hitori
   ```
2. Open `http://<your-server-ip>:8100` in your browser and create your administrator account using the setup code.
3. All persistent state (`hitori.db`, artwork, uploads, cookies, and embedded AudioMuse-AI PostgreSQL data under `/data/audiomuse-pg`) is stored in `/data`.

### Optional container configuration (`/data/options.json`)

When running outside Home Assistant, you can optionally place an `options.json` file in your `/data` volume to customize runtime options:

```json
{
  "port": 8100,
  "library_path": "/media/music",
  "audiomuse_enabled": true,
  "public_url": "http://192.168.1.50:8100",
  "cast_hosts": "",
  "log_level": "info"
}
```

Set `"audiomuse_enabled": false` on low-RAM machines if you want to run Hitori without embedded AudioMuse-AI.

---

## Install with Docker (Windows — Docker Desktop)

Requires **Docker Desktop for Windows** (WSL 2 backend recommended).

### 1. Clone and build in PowerShell

```powershell
git clone http://192.168.0.199:3000/homelab/hitori.git
cd hitori
docker build -t hitori:latest .\home-assistant-addon\hitori
```

### 2. Run the container

Replace `C:\Users\You\Music` with the path to your music folder:

```powershell
docker run -d `
  --name hitori `
  --restart unless-stopped `
  -p 8100:8100 `
  -v hitori-data:/data `
  -v "C:\Users\You\Music:/media/music" `
  hitori:latest
```

Or using `docker-compose.yml`:

```yaml
services:
  hitori:
    build:
      context: ./home-assistant-addon/hitori
    image: hitori:latest
    container_name: hitori
    restart: unless-stopped
    ports:
      - "8100:8100"
    volumes:
      - hitori-data:/data
      - C:/Users/You/Music:/media/music

volumes:
  hitori-data:
```

```powershell
docker compose up -d --build
```

### 3. Open Hitori & complete setup

1. Get the one-time setup code:
   ```powershell
   docker logs hitori
   ```
2. Open `http://localhost:8100` in your browser and create your admin account.
3. *(Optional for Chromecast on Windows)* Since Docker Desktop uses bridge networking rather than Linux host networking, set `"public_url": "http://<your-windows-lan-ip>:8100"` and `"cast_hosts": "<chromecast-ip>"` in `/data/options.json` (or configure your public URL in **Settings → Appearance**).

---

## Install as a Home Assistant Add-on

Hitori ships as a self-contained Home Assistant local add-on (`amd64` and `aarch64`) in [`home-assistant-addon/hitori/`](home-assistant-addon/hitori/).

### 1. Copy the add-on folder to Home Assistant

Copy `home-assistant-addon/hitori` into your Home Assistant `/addons/hitori` directory using any of:
- **Samba Share add-on**: Open `\\<home-assistant-ip>\addons` in File Explorer and copy the `hitori` folder there.
- **SSH / SCP**:
  ```bash
  scp -r ./home-assistant-addon/hitori root@<home-assistant-ip>:/addons/hitori
  ```
- **Studio Code Server add-on**: Copy `home-assistant-addon/hitori` into `/addons/hitori`.

### 2. Install & configure in Home Assistant

1. Open Home Assistant → **Settings → Add-ons → Add-on Store**.
2. Click the three-dot menu (`⋮`) in the top right → **Check for updates** (or run `ha addons reload` in Terminal & SSH).
3. Find **Hitori** under **Local add-ons**, open it, and click **Install**.
4. Review the **Configuration** tab:

| Option | Default | Description |
| --- | --- | --- |
| `port` | `8100` | Port Hitori listens on (`0.0.0.0:<port>`). |
| `library_path` | `/media/music` | Local music folder inside the container (both `/media` and `/share` are mounted read/write). You can also switch to an SMB share inside Hitori's **Settings → General**. |
| `audiomuse_enabled` | `true` | Runs embedded AudioMuse-AI + local PostgreSQL inside the container for background sonic analysis, automatic playlists, and Wrapped vibes. |
| `audiomuse_url` | `""` | Leave blank to use the built-in AudioMuse-AI instance, or set to connect to an external server instead. |
| `public_url` | `""` | Optional LAN/external URL (e.g. `http://192.168.1.50:8100`) used for Chromecast and MediaBridge streams. |
| `cast_hosts` | `""` | Optional comma-separated Chromecast IPs if mDNS does not cross VLANs. |
| `mediabridge_url` | `""` | Optional MediaBridge receiver URL. |
| `log_level` | `info` | Server log verbosity (`error`, `warn`, `info`, `debug`). |

5. Click **Start**, then open the **Log** tab to grab your one-time administrator setup code.
6. Click **Open Web UI** (or navigate to `http://<home-assistant-ip>:8100`) and finish setup.

### Updating the Home Assistant Add-on

1. Copy the updated `home-assistant-addon/hitori` folder to `/addons/hitori`.
2. In Home Assistant, go to **Settings → Add-ons → Add-on Store → ⋮ → Check for updates** (or run `ha addons reload && ha addons update local_hitori`).
3. Click **Update** on Hitori and restart.

---

## Development & Rebuilding the Add-on Bundle

If you modify the Rust backend (`src/`) or SvelteKit frontend (`web/`):

```powershell
# 1. Rebuild the SvelteKit static bundle
cd web
npm install
npm run build
cd ..

# 2. Sync Rust source + web/build into home-assistant-addon/hitori/app/
powershell -ExecutionPolicy Bypass -File .\home-assistant-addon\sync-addon.ps1
```

Then bump `version` in [`home-assistant-addon/hitori/config.yaml`](home-assistant-addon/hitori/config.yaml) and add release notes in [`home-assistant-addon/hitori/CHANGELOG.md`](home-assistant-addon/hitori/CHANGELOG.md).
