# Hitori — Obscura Web Search & Download Pipeline UI/UX Spec

> **Role:** Art Director & Visual Assets  
> **Companion To:** `docs/DESIGN_SPEC.md`, `docs/DESIGN_SPEC_RECOGNITION.md`  
> **Aesthetic:** Shana compact dark-purple Material 3 tonal UI (`#b6a0ff` default accent, tabular numerals, glass/wallpaper tokens, 1080p compact density).  
> **Scope:** Sidebar `Discover` item, `/discover` Web Search & Live Downloads page, `/providers` Search & Acquisition upgrades, and `Settings → General & Library` Downloads & Acquisition card.

---

## 1. Sidebar Navigation Addition

- **Item:** `Discover` (`/discover`) with a **Compass** or **Globe** `18px` stroke icon.
- **Placement:** Inserted in primary navigation between `Playlists` and `Stats` (`Overview` → `Library` → `Playlists` → **`Discover`** → `Stats` → `Providers` → `Settings`) so browsing and acquiring music sit naturally together.
- **Active Download Badge:**
  - When `downloadsActive > 0`, show a live right-aligned pill badge (`.count.active-downloads`, `background: color-mix(in srgb, var(--accent) 22%, transparent); color: var(--accent); font-variant-numeric: tabular-nums`) displaying the active job count (`1`, `3`, etc.) with a subtle `5px` pulsing indicator dot.
  - When `downloadsActive === 0`, omit the badge cleanly.
  - **Collapsed Sidebar (`72px` icon rail):** Render a `6px` `--accent` dot anchored to the top-right corner of the `Discover` icon whenever `downloadsActive > 0`, and surface `"Discover (N downloading)"` in the hover tooltip.

---

## 2. `/discover` — Web Search & Downloads Page

### 2.1 Page Header & Server Tool Status Strip
- **Masthead Row (`display: flex; align-items: flex-end; justify-content: space-between; gap: 16px; flex-wrap: wrap`):**
  - Left: `<h1>Discover</h1>` + muted subtitle (`12px`): *"Search YouTube and Spotify via Obscura and pull tracks straight into your library."*
  - Right: **Server Tool Status Strip** (`display: flex; align-items: center; gap: 6px; flex-wrap: wrap`):
    - Four compact status pills: `Obscura`, `yt-dlp`, `spotDL`, `FFmpeg`.
    - Each pill (`padding: 4px 9px; border-radius: 8px; font-size: 10px; font-weight: 550`) displays a `5px` status dot + tool name:
      - **Available:** `--ok` tint (`border: 1px solid color-mix(in srgb, var(--ok) 32%, transparent); background: color-mix(in srgb, var(--ok) 10%, transparent); color: var(--ok)`), tooltip shows detected version.
      - **Missing / Disabled:** `--warn` tint (`border: 1px solid color-mix(in srgb, var(--warn) 35%, transparent); background: color-mix(in srgb, var(--warn) 10%, transparent); color: var(--warn)`), tooltip explains status.
    - Clicking any pill navigates to `/providers`.
- **Read-Only Library Guard (`/music :ro`):**
  - When the library is mounted read-only (`writable: false`), render a prominent amber `.notice` directly below the header:
    *"Library is mounted read-only (`:ro`). Web search works normally, but downloads are disabled until `/music` is writable."*

### 2.2 Search Bar, Source Chips & Target Format Control
- **Primary Search Row (`display: flex; align-items: center; gap: 10px; margin: 14px 0 10px`):**
  - Search `<input>` (`flex: 1`, leading search icon, placeholder `"Search songs, artists, albums, or paste a track title..."`, trailing clear `×` button when non-empty; `Enter` submits).
  - Primary **`Search`** button (`.filled`, shows inline spinner + `"Searching…"` while active).
- **Filter & Format Row (`display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap; margin-bottom: 16px`):**
  - Left — **Source Filter Chips (`.chips`):** `All` (default) | `YouTube` | `Spotify`.
  - Right — **Target Audio Format Pill:** Compact inline label + `<select>` (`Format:` + `mp3`, `flac`, `opus`, `m4a`, `ogg`, `wav`, uppercase display labels like `MP3`, `FLAC`), initialized from `Settings → Preferred download audio format` and overridable per session.

### 2.3 Loading, Partial-Warning & Empty States
- **Loading State:**
  - Render 4 compact skeleton cards matching result card dimensions.
  - When `All` or `Spotify` is selected, show a quiet inline helper above the skeletons: *"Querying Obscura headless browser — Spotify results can take a few seconds…"*
- **Partial Provider Warning:**
  - If one source fails or times out while the other succeeds, show a dismissible amber `.notice` at the top of the results list (e.g., *"Spotify search timed out — showing YouTube results"*).
- **Empty States:**
  - *Before first search:* Quiet centered panel with compass icon and concise prompt (*"Search YouTube or Spotify to find tracks to download into Hitori"*).
  - *Zero results:* Centered `"No matching tracks found"` with suggestion to simplify the query or switch source filter chips.

### 2.4 Search Result Cards
- **Container:** Vertical stack (`display: flex; flex-direction: column; gap: 10px`) inside the results column so long titles, album names, and actions never feel cramped.
- **Card Anatomy (`display: flex; align-items: center; gap: 14px; padding: 10px 14px; border-radius: 13px; border: 1px solid var(--line); background: var(--surface)`):**
  - **Aspect-Ratio-Safe Thumbnail Slot (never distorts either source):**
    - **YouTube results:** `112×63px` frame (`aspect-ratio: 16 / 9; border-radius: 8px; object-fit: cover; flex-shrink: 0; background: var(--surface-low)`).
    - **Spotify results:** `64×64px` square album cover (`aspect-ratio: 1 / 1; border-radius: 8px; object-fit: cover; flex-shrink: 0; background: var(--surface-low)`), fallback `/default-cover.svg`.
  - **Metadata Column (`flex: 1; min-width: 0`):**
    - Line 1: Track Title (`13px`, `font-weight: 600`, 2-line clamp) + optional compact **`E`** explicit badge (`padding: 1px 5px; border-radius: 4px; font-size: 9px; border: 1px solid var(--line); color: var(--muted)`).
    - Line 2: Artist / Channel (`12px`, `color: var(--text)`) + optional `· Album` (`12px`, `color: var(--muted)`, truncated).
    - Line 3 (meta pills row, `display: flex; align-items: center; gap: 6px; margin-top: 6px; flex-wrap: wrap`):
      - **Source Badge:**
        - `YouTube`: coral/red tint (`color: #f497a3; background: rgb(244 151 163 / 0.12); border: 1px solid rgb(244 151 163 / 0.30)`).
        - `Spotify`: emerald tint (`color: #82d9a8; background: rgb(130 217 168 / 0.12); border: 1px solid rgb(130 217 168 / 0.30)`).
      - **Duration Pill:** e.g. `3:48` (`10px`, `tabular-nums`, muted border pill).
  - **Actions Column (`display: flex; align-items: center; gap: 6px; flex-shrink: 0`):**
    - **External Link** (`.iconbtn`, opens source URL in new tab, `aria-label="Open on YouTube/Spotify"`).
    - **Secondary `yt-dlp` Fallback (Spotify cards only):** Subtle `.outlined` compact icon/text button (`yt-dlp`, `padding: 6px 9px; font-size: 10px`, tooltip: *"Download via yt-dlp fallback if spotDL hits Spotify rate limits"*).
    - **Primary `Download` CTA:** `.tonal` button (`Download` + download icon; tooltip specifies `yt-dlp` for YouTube or `spotDL` for Spotify).
      - If the item is already queued/downloading, switch to a disabled accent pill (`Queued` / `Downloading…`).
      - **Disabled Guard:** Disable Download (and fallback) when `/music` is `:ro` OR the required tool (`yt-dlp` / `spotdl`) is missing/disabled, with an explicit tooltip explaining why.

### 2.5 Live Download Queue & History Panel
- **Placement:**
  - **Wide Desktop (`>= 1360px`):** Sticky right-hand split column (`grid-template-columns: minmax(0, 1fr) 390px; gap: 18px; align-items: start`).
  - **Standard Desktop (`801px–1359px`):** Full-width `.panel` directly **above** or **below** search results (recommended: **below** results when idle, with a slim jump pill `2 active downloads ↓` in the toolbar; or tabbed `Search` / `Downloads (N)`).
  - **Mobile (`<= 800px`):** Top segmented switch (`Search` | `Downloads (N)`).
- **Panel Header:** `Downloads` heading + active count pill + `Clear finished` (`.textbtn`, hidden when no completed/failed items).
- **Job Card Anatomy (`padding: 11px 12px; border-radius: 12px; border: 1px solid var(--line); background: var(--surface-low)`):**
  - Top row: Thumbnail (`44×44px` square or `56×32px` 16:9), Title (`12px`, `font-weight: 600`, truncated) + Artist (`11px`, `--muted`), and trailing `Dismiss` (`×`) `.iconbtn` (for finished/failed jobs).
  - Middle pills row (`display: flex; align-items: center; gap: 6px; flex-wrap: wrap; margin-top: 8px`):
    - Downloader pill (`yt-dlp` or `spotDL`, neutral subtle badge).
    - Format pill (`MP3`, `FLAC`, etc., uppercase `9px`).
    - **Live Stage Pill:**
      - `Queued` (muted neutral)
      - `Downloading` / `Importing` / `Matching` (`--accent` tint with subtle pulsing dot + slim `3px` progress bar below when active)
      - `Ready` (`--ok` tint)
      - `Failed` (`--danger` tint)
    - **Auto-Match Result Badge (when `Ready`):**
      - `Matched · MusicBrainz 94%` (`--ok` tint, `tabular-nums`) or `Needs review` (`--warn` tint).
  - **Error Detail (when `Failed`):** Concise 1–2 line muted-danger message (`font-size: 11px; color: var(--danger)`) + `Retry` `.outlined` button.
  - **Completion Quick Actions (when `Ready`):** Compact action row (`margin-top: 8px; display: flex; align-items: center; gap: 6px; flex-wrap: wrap`):
    - `Play` (`.tonal`, starts playback immediately)
    - `Recognize / Match…` (`.outlined`, opens `RecognizeModal` for the imported track)
    - `Edit` (`.outlined`, opens `EditTrackModal` for the imported track)
    - `Dismiss` (`.textbtn` or `×` `.iconbtn`)

---

## 3. `/providers` Page Upgrades

Keep the existing `Local library` and `Metadata & Lyrics Providers` (`MusicBrainz`, `iTunes`, `Deezer`, `LRCLIB`) sections intact, and upgrade **`Search & Acquisition`** into a 2-column `.settingsgrid` of live configurable provider cards:

1. **Obscura (Headless Browser):**
   - Promoted from `Planned` to **`Active`** (`--ok`) when binary is detected and enabled, or **`Unavailable`** (`--warn`) if missing/disabled.
   - Displays detected binary version pill (e.g. `v0.4.2`, monospace/tabular), capability tags (`YOUTUBE-SEARCH`, `SPOTIFY-SEARCH`, `HEADLESS`), enable/disable `.settingsswitch`, and a subtle `Open Discover →` link button.
2. **yt-dlp:**
   - Status badge (`Active` in `--ok` or `Unavailable` in `--warn`), detected version pill (e.g. `2025.03.27`), capability tags (`YOUTUBE`, `AUDIO-EXTRACT`, `FALLBACK`), and enable/disable `.settingsswitch`.
3. **spotDL:**
   - Status badge (`Active` in `--ok` or `Unavailable` in `--warn`), detected version pill (e.g. `v4.2.10`), capability tags (`SPOTIFY`, `METADATA`, `ARTWORK`), optional `Custom API key` `--ok` pill when user credentials are configured, and enable/disable `.settingsswitch`.
- **Server-Side Pipeline Notice:** Below the grid, replace the old planned-only notice with a clean informational `.notice`:
  *"Obscura, yt-dlp, and spotDL run server-side inside Hitori. Completed downloads are imported into `/music` and automatically matched through Hitori's recognition, lyrics, and folder organization pipeline."*

---

## 4. `Settings → General & Library` — New `Downloads & Acquisition` Card

Add a grouped `.panel` card directly below `Recognition & File Organization` (reusing `.settingscardtitle` with a download icon box and `/music · Writable` / `Read-only (:ro)` status awareness):

| Setting Row | Control | Details & Helper Copy |
| :--- | :--- | :--- |
| **Preferred download audio format** | `<select>` | Options: `mp3`, `flac`, `opus`, `m4a`, `ogg`, `wav`. Default format pre-selected in `/discover`. |
| **Auto-match downloaded tracks** | `.settingsswitch` | Automatically run MusicBrainz/iTunes/Deezer + LRCLIB recognition on newly downloaded tracks. |
| **Organize downloaded tracks into album folders** | `.settingsswitch` | Move downloaded tracks using your File organize naming template after import. Disabled with `:ro` hint when `/music` is read-only. |
| **spotDL Spotify API Credentials** | Stacked 2-field sub-block | Optional `Client ID` (`type="text"`) and `Client Secret` (`type="password"` with reveal toggle + **`Saved`** `--ok` badge when stored server-side). Helper note: *"Optional personal Spotify app credentials to avoid shared spotDL rate limits."* |

---

## 5. Responsive (`<= 650px`) & Reduced-Motion Notes

- **Mobile (`<= 650px`):**
  - `/discover` tool status strip scrolls horizontally or wraps cleanly into 2 rows; search bar stacks `Search` button full-width or compact inline (`44px` height).
  - Source filter chips and Target format selector wrap onto separate rows.
  - Result cards stack the thumbnail + metadata above a full-width bottom action bar (`44×44px` touch targets for External Link, fallback, and `Download`).
  - Downloads panel becomes a dedicated `Downloads (N)` tab so mobile users don't scroll past 20 search results to watch progress.
- **Reduced Motion (`@media (prefers-reduced-motion: reduce)`):**
  - Disable pulsing dots on the sidebar `Discover` active badge and `Downloading`/`Importing`/`Matching` stage pills.
  - Replace skeleton shimmer and indeterminate download progress animation with static subtle accent fills.
