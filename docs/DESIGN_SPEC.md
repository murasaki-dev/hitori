# Hitori — Visual Design Specification

> **Role:** Art Director & Visual Assets  
> **Target Stack:** SvelteKit + Rust self-hosted music player  
> **Aesthetic Lineage:** Compact dark-purple Material 3 tonal UI from sibling app **Shana** (`app.css`) powered by **Namine**'s dynamic Material 3 tonal color engine (`theme.ts`).

---

## 1. Visual Identity & SVG Assets

Hitori (*ひとり* — focused, solitary listening) pairs calm, nocturnal plum surfaces with a luminous lavender accent (`#b6a0ff` default) and crisp geometric iconography.

| Asset | Path | ViewBox | Usage |
| :--- | :--- | :--- | :--- |
| **Brand Mark** | `web/static/logo.svg` | `0 0 64 64` | Sidebar brandmark (`36×36px`), About/Welcome hero, Login/Splash |
| **Favicon** | `web/static/favicon.svg` | `0 0 32 32` | Browser tab icon (`<link rel="icon" type="image/svg+xml" href="/favicon.svg">`) |
| **Default Cover** | `web/static/default-cover.svg` | `0 0 512 512` | Square 1:1 album/track fallback whenever artwork is absent or loading |

### Brand Emblem Rationale
- Rounded squircle container (`rx="16"` on 64×64) matching Shana's `.brandmark` silhouette (`border-radius: 13px` at `37×40px`).
- Inside, a deep plum (`#1d152b`) geometric motif merges an abstract **"H"**, a **solitary musical note**, and a **radiating acoustic arc**—readable down to `16px` in `favicon.svg` and crisp at hero scale.
- `default-cover.svg` uses concentric vinyl grooves and a soft lavender radial glow over `#191423`–`#100d17` so missing covers never flash jarring gray boxes.

---

## 2. Material 3 Dynamic Color & Glass System

Frontend implements `web/src/lib/theme.ts` modeled on Namine's `@material/material-color-utilities` pipeline, deriving the complete M3 tonal palette from a single hex seed so **both dark and light modes** stay legible and cohesive.

### 2.1 Defaults & Mode Resolution
- **Default Seed Color:** `#b6a0ff` (Shana lavender; fallback if invalid hex).
- **Theme Modes:** `'dark' | 'light' | 'system'` (default `'dark'`).
- Sets `document.documentElement.dataset.theme = dark ? 'dark' : 'light'` and `color-scheme: dark | light`.
- Attaches a single `window.matchMedia('(prefers-color-scheme: dark)')` listener when mode is `'system'`.

### 2.2 Material 3 Tonal Role Map (`--md-sys-color-*`)

| CSS Custom Property | Palette | Light Tone | Dark Tone | Translucent? |
| :--- | :--- | :---: | :---: | :---: |
| `--md-sys-color-primary` | `primary` | 40 | 80 | No |
| `--md-sys-color-on-primary` | `primary` | 100 | 20 | No |
| `--md-sys-color-primary-container` | `primary` | 90 | 30 | No |
| `--md-sys-color-on-primary-container` | `primary` | 10 | 90 | No |
| `--md-sys-color-secondary` | `secondary` | 40 | 80 | No |
| `--md-sys-color-on-secondary` | `secondary` | 100 | 20 | No |
| `--md-sys-color-secondary-container` | `secondary` | 90 | 30 | No |
| `--md-sys-color-on-secondary-container` | `secondary` | 10 | 90 | No |
| `--md-sys-color-tertiary` | `tertiary` | 40 | 80 | No |
| `--md-sys-color-on-tertiary` | `tertiary` | 100 | 20 | No |
| `--md-sys-color-error` | `error` | 40 | 80 | No |
| `--md-sys-color-on-error` | `error` | 100 | 20 | No |
| `--md-sys-color-error-container` | `error` | 90 | 30 | No |
| `--md-sys-color-on-error-container` | `error` | 10 | 90 | No |
| `--md-sys-color-background` | `neutral` | 98 | 6 | **Yes** |
| `--md-sys-color-on-background` | `neutral` | 10 | 90 | No |
| `--md-sys-color-surface` | `neutral` | 98 | 6 | **Yes** |
| `--md-sys-color-on-surface` | `neutral` | 10 | 90 | No |
| `--md-sys-color-surface-variant` | `neutralVariant` | 90 | 30 | **Yes** |
| `--md-sys-color-on-surface-variant` | `neutralVariant` | 30 | 80 | No |
| `--md-sys-color-outline` | `neutralVariant` | 50 | 60 | No |
| `--md-sys-color-outline-variant` | `neutralVariant` | 80 | 30 | No |
| `--md-sys-color-surface-container-lowest` | `neutral` | 100 | 4 | **Yes** |
| `--md-sys-color-surface-container-low` | `neutral` | 96 | 10 | **Yes** |
| `--md-sys-color-surface-container` | `neutral` | 94 | 12 | **Yes** |
| `--md-sys-color-surface-container-high` | `neutral` | 92 | 17 | **Yes** |
| `--md-sys-color-surface-container-highest` | `neutral` | 90 | 22 | **Yes** |
| `--md-sys-color-inverse-surface` | `neutral` | 20 | 90 | No |
| `--md-sys-color-inverse-on-surface` | `neutral` | 95 | 20 | No |
| `--md-sys-color-inverse-primary` | `primary` | 80 | 40 | No |

### 2.3 Shorthand Semantic & Glass Tokens
Bridge M3 roles to concise component tokens so CSS stays clean and Shana-compatible:

```css
:root {
  /* Core semantic aliases */
  --accent: var(--md-sys-color-primary, #b6a0ff);
  --on-accent: var(--md-sys-color-on-primary, #21182e);
  --text: var(--md-sys-color-on-surface, #e9e3f0);
  --muted: var(--md-sys-color-on-surface-variant, #a49cab);
  --surface: var(--md-sys-color-surface-container, rgb(25 22 32 / 0.94));
  --surface-low: var(--md-sys-color-surface-container-low, rgb(20 17 27 / 0.94));
  --surface-high: var(--md-sys-color-surface-container-high, rgb(33 28 43 / 0.96));
  --line: color-mix(in srgb, var(--md-sys-color-outline-variant, #ffffff) 26%, transparent);

  /* Status accents */
  --ok: #9fcead;
  --warn: #e6c78a;
  --danger: var(--md-sys-color-error, #f3a5b3);

  /* Customization & Glass tokens (driven by theme.ts) */
  --hitori-window-bg: #100e15;      /* Solid opaque fallback behind wallpaper */
  --hitori-opacity: 0.94;           /* UI surface opacity: 0.40 – 1.00 (40%–100%) */
  --hitori-glass-blur: 16px;        /* Glass blur: 0px – 40px */
  --hitori-bg-dim: 0.35;            /* Wallpaper dim scrim: 0.00 – 0.85 (0%–85%) */
  --hitori-playerbar-opacity: 0.88; /* Now Playing bar backdrop opacity: 0.40 – 1.00 */
}
```

### 2.4 Backdrop & Glass Layering Order
1. `html` / `body`: Solid `background: var(--hitori-window-bg)` so translucent surfaces never bleed to browser chrome.
2. `.wallpaper-layer` (`position: fixed; inset: 0; z-index: -2`): User wallpaper image (`background-size: cover; background-position: center`).
3. `.wallpaper-dim` (`position: fixed; inset: 0; z-index: -1; pointer-events: none`): `background: rgb(0 0 0 / var(--hitori-bg-dim))` in dark mode (or `rgb(255 255 255 / calc(var(--hitori-bg-dim) * 0.6))` in light mode).
4. **Glass Surfaces** (`aside`, `.panel`, `.playerbar`, `.modal`, `.contextmenu`): When `data-glass="on"` (`opacity < 100%`), apply `backdrop-filter: blur(var(--hitori-glass-blur))`.

---

## 3. Typography, Density & Core Primitives

- **Font Stack:** `Inter, ui-sans-serif, system-ui, -apple-system, 'Segoe UI', sans-serif`
- **Base Size:** `14px` (`font-synthesis: none`), compact desktop rhythm tailored for 1080p screens with browser chrome.
- **Scale:**
  - Page `h1`: `26px–28px`, `font-weight: 550`, `letter-spacing: -0.8px`, `line-height: 1.2`
  - Hero `h2`: `22px–24px`, `font-weight: 550`, `letter-spacing: -0.5px`
  - Section `h2`: `16px–18px`, `font-weight: 550`, `letter-spacing: -0.3px`
  - Card / Panel `h3`: `14px–15px`, `font-weight: 600`
  - Eyebrow: `9px`, `letter-spacing: 1.8px`, uppercase, `color: var(--accent)`
  - Body / Table primary: `12px–13px`; secondary / metadata: `11px`, `color: var(--muted)`; micro badges: `9px–10px`
  - **Tabular numerals** (`font-variant-numeric: tabular-nums`) mandatory on all clocks, durations, track numbers, queue indices, and stat counters.
- **Radii:** Pill buttons/nav items `24px–28px`; Cards/Panels `14px–16px`; Inputs/Sub-controls `10px`; Album covers `10px–12px`; Small thumbnails `5px–6px`; Badges `6px–7px`.
- **Buttons:**
  - `.filled`: `background: var(--accent); color: var(--on-accent); border-radius: 24px; padding: 9px 16px; font-size: 12px; font-weight: 600`
  - `.tonal`: `background: color-mix(in srgb, var(--accent) 16%, transparent); color: var(--accent)`
  - `.outlined`: `border: 1px solid var(--line); background: transparent; color: var(--text)`
  - `.iconbtn`: `34×34px` circular (`border-radius: 50%`), hover `background: color-mix(in srgb, var(--text) 8%, transparent)`

---

## 4. Application Shell Layout

```
┌─────────────────────────────────────────────────────────────────────────┐
│ Sidebar (220px / 72px) │ Top Persistent Now Playing Bar (52px)          │
│ [Logo] Hitori      [<] │ [Art] Track · Artist | ⇄ ⏮ ▶ ⏭ ↻ | ━━●━━ 1:42 │
│ ────────────────────── ├────────────────────────────────────────────────┤
│ ● Overview             │ (Optional Expandable Now Playing Sheet)        │
│   Library         1.4k │ ┌────────────────────────────────────────────┐ │
│   Playlists         18 │ │ Scrollable Main Content (.content)         │ │
│   Stats                │ │ max-width: 1550px; padding: 16px 22px      │ │
│   Providers            │ │                                            │ │
│ ▾ Settings             │ │                                            │ │
│   ├ General & Library  │ │                                            │ │
│   ├ Playback & Devices │ │                                            │ │
│   ├ Appearance & ID    │ │                                            │ │
│   └ Data               │ │                                            │ │
│ ────────────────────── │ │                                            │ │
│ QUICK PLAYLISTS    18  │ │                                            │ │
│ [Filter playlists...]  │ │                                            │ │
│ [■] Late Night Synth   │ │                                            │ │
│ [■] Study Lo-Fi        │ │                                            │ │
│ ────────────────────── │ │                                            │ │
│ ● Connected · v0.1     │ └────────────────────────────────────────────┘ │
└─────────────────────────────────────────────────────────────────────────┘
```

### 4.1 Collapsible, Resizable & Side-Configurable Sidebar
- **Default Width:** `220px` (`--sidebar-width`), resizable via a `7px` invisible edge handle (`.sidebarresize`, `cursor: col-resize`) clamped to `180px–340px`, persisted in localStorage/settings.
- **Collapsed State (`.shell.sidebarcollapsed`):** `72px` wide icon rail. Hides text labels, counts, search box, and section headings; centers `36px` logo, nav icons (`border-radius: 16px`), and square playlist cover thumbnails with native/custom hover tooltips.
- **Side Placement:** Configurable `Left` (default) or `Right` (`.shell.sidebarright` sets `aside { order: 2; border-right: 0; border-left: 1px solid var(--line) }` and moves `.sidebarresize` to `left: 0`).
- **Nav Pill Styling:** Rounded pill (`border-radius: 28px`, `padding: 9px 13px`, `gap: 11px`). Active state: `background: color-mix(in srgb, var(--accent) 16%, transparent); color: var(--accent)`.
- **Expandable Settings Submenu:** Clicking `Settings` expands an indented vertical rail (`margin-left: 20px; padding-left: 10px; border-left: 1px solid var(--line)`) containing:
  1. `General & Library`
  2. `Playback & Devices`
  3. `Appearance & Identity`
  4. `Data`
  - When Settings is expanded on shorter screens (`max-height < 820px`), Quick Playlists collapses/hides (`.settingsexpanded`) so all 4 Settings items stay reachable without cramped scrolling.
- **Quick Playlists Section:** Compact heading (`QUICK PLAYLISTS` + count), inline filter input (`.side-search`), scrollable list of playlists with `28×28px` square cover thumb (`default-cover.svg` fallback), truncated name, and track count.
- **Server Footer:** Subtle top border, `6px` status dot (`--ok` when connected, `--warn` scanning, `--danger` offline), library status text (`Online · 1,420 tracks`).

---

## 5. Persistent Now Playing Bar & Expandable Sheet

### 5.1 Placement Decision: Top Persistent Slim Bar (`52px`)
**Choice:** Docked at the **top** of `<main>`, directly replacing a separate workspace header—matching Shana's `.playerbar` architecture.

**Rationale:**
1. **Family Consistency:** Preserves instant muscle-memory parity with Shana's compact shell.
2. **Maximum Vertical Space:** Eliminates a redundant 52px breadcrumb header bar—critical on 1080p desktop monitors.
3. **Clean Expansion Geometry:** Expanding downward (`grid-template-rows: 0fr -> 1fr`) feels natural from the top edge and never collides with OS taskbars or mobile browser bottom bars/home indicators.
4. **Unified Mobile Chrome:** Houses the mobile hamburger drawer button cleanly at row 1, col 1.

### 5.2 Slim Bar Anatomy (`52px` height, desktop)
- **Artwork Backdrop (`.playerbarbackdrop`):** Full-bleed blurred cover art behind the bar (`opacity: var(--hitori-playerbar-opacity)`) with a dark tonal scrim (`linear-gradient(90deg, rgb(18 15 26 / 0.88), rgb(18 15 26 / 0.72) 50%, rgb(18 15 26 / 0.88))` in dark mode; soft frosted scrim in light mode) ensuring >= 4.5:1 text contrast regardless of cover brightness.
- **Left Cluster:**
  - Mobile sidebar toggle button (visible `<= 800px`).
  - Square cover thumbnail (`34×34px`, `border-radius: 6px`, `object-fit: cover`, fallback `/default-cover.svg`). Clicking toggles the expanded sheet.
  - Track/Artist identity button (`flex: 0 1 220px; min-width: 90px`):
    - Line 1 (`12px`, `font-weight: 550`): Track title with **marquee scroll** (`.titleoverflow > span`) only when text width exceeds container; pauses 15% at each end (`14s–20s linear infinite alternate`).
    - Line 2 (`10px`, `color: var(--muted)`): Artist · Album (truncated).
- **Transport Cluster:**
  - `Shuffle` (`iconbtn`, active state tinted `--accent` with tiny dot indicator)
  - `Previous` (`iconbtn`)
  - `Play / Pause` (`36×36px` circular `.filled` or high-contrast tonal-accent button)
  - `Next` (`iconbtn`)
  - `Repeat` (`iconbtn`, cycles `Off -> All -> One`, active tinted `--accent`)
- **Seek Cluster (`flex: 1; min-width: 140px`):**
  - Elapsed time (`11px`, tabular-nums, `min-width: 36px`)
  - Seek range input (`.playerbarseek`, custom accent track fill, keyboard-accessible arrow scrubbing)
  - Total / Remaining duration (`11px`, tabular-nums, clickable to toggle remaining `-1:14`)
- **Utility Cluster (Right):**
  - `Volume` mute button + compact `68px` volume slider (`hidden <= 800px`, moved inside expanded sheet on mobile)
  - `Device / Cast Picker` button (`iconbtn` + subtle active indicator when casting; opens popover listing `This Browser`, detected Cast/DLNA/remote outputs)
  - `Queue` count pill (optional `3` badge, clicking opens expanded sheet directly to Up Next tab)
  - `Expand / Collapse` chevron (`iconbtn`, rotates `180deg` when expanded)
- **Idle State (Nothing Playing):** Shows Hitori mark or last-played track faded with a single tonal `Resume` / `Shuffle Library` action button instead of dead transport controls.

### 5.3 Expandable Now Playing Sheet
- Smoothly reveals below the 52px bar via CSS Grid transition (`grid-template-rows: 0fr -> 1fr`, `300ms ease`, `max-height: min(520px, calc(100dvh - 52px))`).
- **Desktop Layout (`>= 1024px`):** 2-column split (`minmax(260px, 320px) minmax(0, 1fr)`, `gap: 24px`, `padding: 20px 24px 24px`):
  - **Left Column (Artwork & Metadata):**
    - Large square album art (`220px–260px`, `border-radius: 14px`, soft shadow `0 16px 40px rgb(0 0 0 / 0.45)`, click to view full-screen lightbox).
    - Track Title (`20px`, `font-weight: 600`, marquee if overflowing).
    - Artist name (clickable link -> Library filtered by artist) and Album + Year (clickable -> Album detail).
    - Audio format pill badge (e.g., `FLAC · 24-bit / 96 kHz · 2.4 Mbps`).
    - Action row: Favorite/Heart toggle, `Add to Playlist`, Device/Cast selector dropdown, and mobile-only volume slider.
  - **Right Column (Synced Lyrics & Interactive Up-Next Queue):**
    - Segmented header tabs: `Lyrics` | `Up Next (N)` (on ultrawide `>= 1440px`, optional side-by-side view or spacious single active tab with quick toggle).
    - **Synced LRC Lyrics View:**
      - Vertically scrollable list (`max-height: 360px`, soft top/bottom `mask-image` gradient fade).
      - **Active Line:** `font-size: 17px`, `font-weight: 600`, `color: var(--accent)`, subtle left accent bar or glow, auto-scrolled smoothly to vertical center (`scrollIntoView({ behavior: 'smooth', block: 'center' })` unless user manually scrolled within last 4s, in which case show a small `Sync to current` pill).
      - **Past / Upcoming Lines:** `font-size: 14px`, `color: var(--muted)`, opacity `0.55` (past) / `0.78` (upcoming).
      - **Interactive Seek:** Every timed LRC line is a `<button>` that seeks playback to that line's timestamp on click.
      - **Fallbacks:** Plain unsynced lyrics render in clean `14px` readable prose (`line-height: 1.8`); missing lyrics show a centered quiet empty state (`No lyrics embedded or matched`).
    - **Interactive Up-Next Queue View:**
      - Header controls: `Auto-advance` toggle, `Save as Playlist`, `Clear` button.
      - Drag-and-drop reorderable list (`.playbackqueueitems`) with `6-dot` grip handle (`.queuegrip`), `36×36px` square cover thumb, title + artist, duration, and quick `Play` / `Remove` icon buttons.
      - Current playing item highlighted with `--accent` left indicator and subtle `color-mix(in srgb, var(--accent) 12%, transparent)` row fill.

---

## 6. Page Layouts & Interaction States

All pages render inside `.content` (`max-width: 1550px; margin: 0 auto; padding: 16px 22px`) with subtle `screen-enter` fade/slide (`opacity 0 -> 1`, `translateY(6px -> 0)`, `240ms ease`).

### 6.1 Overview (`/`)
1. **Hero Banner (`.hero.feature`, `min-height: 165px`, `border-radius: 18px`):**
   - Uses custom Overview Banner (if uploaded in Appearance) or blurred backdrop of the most recently played / featured album with a directional scrim (`linear-gradient(95deg, rgb(18 14 26 / 0.92) 30%, rgb(18 14 26 / 0.45))`).
   - Eyebrow (`NOW LISTENING` or `WELCOME BACK`), Title (`Hitori` or featured album/track), concise metadata subtitle, and primary CTAs: `.filled` `Resume` / `Shuffle All` + `.outlined` `Browse Library`.
2. **4 KPI Stat Cards (`.stats`, 4-col desktop / 2-col mobile):**
   - `Tracks`, `Albums`, `Artists`, `Listening Time` (compact `68px` height matching Shana, icon + uppercase `9px` label + `23px` bold tabular number).
3. **Recently Played Section:**
   - Section header with `View Stats` text button.
   - 4–6 column square album/track card grid (`aspect-ratio: 1 / 1`, `border-radius: 12px`). Hover reveals circular `.playfloat` (`bottom: 10px; right: 10px`) and `.queuefloat` (`bottom: 10px; right: 50px`).
4. **Recently Added Albums Section:**
   - Responsive square cover grid (`minmax(155px, 1fr)`, `gap: 14px`) with album title (2-line clamp) and artist + year caption.

### 6.2 Library (`/library`)
- **Top Segmented Tabs (`.chips`):** `Tracks` | `Albums` | `Artists` | `Folders` (with item counts).
- **Rich Toolbar (`.toolbar`):**
  - Search input (`flex: 1`, instant client/server filter with clear `×` button).
  - Sort `<select>` (`Title`, `Artist`, `Album`, `Date Added`, `Most Played`, `Duration`, `Year`) + Ascending/Descending toggle button.
  - Filter `<select>` / chips (Genre, Audio Format e.g. `FLAC` / `MP3` / `Opus`).
  - View mode toggle (`.viewtoggle`: **Grid** vs **Compact List**).
  - Card size slider (`.zoomcontrol`, visible in Grid mode, adjusts `--library-card-width` from `130px` to `220px`).
- **Tab Views:**
  - **Tracks (Compact List default):** Virtualized table (`.queuetable`, `44px` row height) with columns: `# / Play Icon`, `Title & Artist` (with `32×32px` thumb), `Album`, `Format` (pill badge e.g. `FLAC`), `Plays`, `Duration` (tabular), `Actions (...)`. Double-click row to play; active track highlighted in `--accent`.
  - **Albums (Grid default):** Square 1:1 cover cards; clicking opens **Album Detail** (split hero with `160px` square cover, artist/year/track-count/total-duration/format badges, `Play Album`, `Shuffle`, `Add to Queue`, `Add to Playlist`, followed by compact numbered tracklist grouped by disc if multi-disc).
  - **Artists (Grid default):** Rounded-square or circular artist artwork cards (`fallback: stylized monogram on tonal gradient`); clicking opens **Artist Detail** (Top Tracks + Discography albums grid).
  - **Folders:** Interactive breadcrumb bar (`Music / Electronic / ...`), folder rows (`Folder` icon + track count + hover `Play Folder` button), and audio file rows.
- **Right-Click / `...` Context Menu (`.contextmenu`, `width: 240px`, `border-radius: 13px`):**
  - `Play Now`, `Play Next`, `Add to Queue`
  - Separator
  - `Add to Playlist ▸` (nested submenu or quick modal)
  - `Go to Album`, `Go to Artist`
  - Separator
  - `Track Info / Metadata` (opens modal showing file path, codec, sample rate, bitrate, tags)

### 6.3 Playlists (`/playlists`)
- **Playlists Index:** Header with `+ New Playlist` (`.filled`) button; responsive grid of square playlist cards.
  - **Cover Art:** Custom uploaded cover if set; otherwise a clean **2×2 mosaic** of the first 4 unique track covers; fallback `/default-cover.svg` for empty playlists.
  - Card footer: Playlist title, track count, total duration.
- **Playlist Detail (`/playlists/[id]`):**
  - Split hero with editable cover (hover camera/upload badge), inline editable title & description, `Play`, `Shuffle`, `Add Tracks`, `Export M3U`, and `Delete` (danger confirmation).
  - **Reorderable Tracklist:** Drag-and-drop grip handles (`.queuegrip`) with accent drop-line indicator (`box-shadow: inset 0 2px var(--accent)`), keyboard move up/down support, and one-click remove button.
  - **Add Tracks Modal:** Live search across library with checkboxes and `Add N Tracks` primary CTA.

### 6.4 Stats (`/stats`)
- **Timeframe Selector:** Segmented chips (`7 Days`, `30 Days`, `This Year`, `All Time`).
- **4 Summary KPI Cards:** `Total Plays`, `Listening Time`, `Unique Tracks`, `Unique Artists`.
- **Top Leaderboards (3-column or 2+1 responsive `.panel` grid):**
  - `Top Tracks`, `Top Artists`, `Top Albums`.
  - Each row shows rank (`#1`), `36×36px` cover/avatar, title + subtitle, play count, and a slim proportional horizontal progress bar (`height: 4px`, `background: var(--accent)`).
- **Listening Patterns (2-column `.bottomgrid` of `.panel` cards):**
  - **24-Hour Activity Chart:** 24 vertical rounded bars (`00`–`23`) in pure SVG or CSS flex columns with `--accent` fill (stronger opacity for peak hours), subtle horizontal gridlines, X-axis ticks (`00`, `06`, `12`, `18`, `23`), and hover tooltip showing exact plays & minutes.
  - **Day-of-Week Chart:** 7 vertical bars (`Mon`–`Sun`) with peak-day highlight and hover tooltip.
- **Recent Plays Log (`.panel`):** Compact table showing cover thumb, track/artist, album, and relative/exact timestamp (`12m ago · 16:04`).

### 6.5 Providers (`/providers`)
- Clean, future-ready section for external metadata, lyrics, and upcoming search/download providers.
- **Page Masthead:** Title `Providers`, concise subtitle explaining that local playback works 100% offline while optional providers enrich lyrics, artwork, and future search/acquisition workflows.
- **Provider Cards Grid (`.settingsgrid`):**
  - Grouped by category (`Lyrics & Metadata`, `Search & Acquisition`).
  - Each card displays provider icon, name, status badge (`Active`, `Configured`, `Coming Soon`), short capability description, enable/disable toggle switch (`.settingsswitch`), and `Configure` button (expands inline settings or opens modal).
  - For not-yet-implemented search/download providers, show a clear, tasteful `.notice` banner (`Upcoming provider integrations will appear here as plugins/backends are enabled`) with disabled controls rather than broken forms.

### 6.6 Settings (`/settings/*`)
Uses Shana's **Masthead + Sticky Horizontal Section Tabs + Full-Width Grouped Cards** pattern, synchronized with the sidebar Settings submenu:
- **Sticky Tabs:** `General & Library` | `Playback & Devices` | `Appearance & Identity` | `Data`.
- **Save State Pill:** Right-aligned in masthead (`Saved` green dot, `Unsaved changes` amber dot, `Error` red dot).
- **Card Anatomy:** `.panel` with `.settingscardtitle` (32×32px tinted accent icon box + `h2` + short description) and `.settingrow` 2-column rows (`minmax(0, 1fr) minmax(140px, 230px)`).

#### Key Spec: `Appearance & Identity`
1. **Color & Mode Card:**
   - `Theme Mode`: Segmented chips (`Dark` / `Light` / `System`).
   - `Accent Seed Color`: `<input type="color">` + hex text input + 5 quick preset swatches (`#b6a0ff` Hitori Lavender, `#7c6cf5` Namine Indigo, `#f2a6c6` Sakura, `#8fd4a8` Sage, `#f0c47a` Amber).
2. **Transparency & Glass Card (Live Preview on input):**
   - `UI Surface Opacity`: Range slider `40%–100%` (default `94%`) + `<output>` readout.
   - `Glass Backdrop Blur`: Range slider `0px–40px` (default `16px`) + `<output>` readout (disabled hint when opacity is `100%`).
   - `Background Dim`: Range slider `0%–85%` (default `35%`) + `<output>` readout.
   - `Now Playing Bar Opacity`: Range slider `40%–100%` (default `88%`) + `<output>` readout.
3. **Layout Card:**
   - `Sidebar Position`: Segmented toggle (`Left` / `Right`).
   - `Default Sidebar State`: `Expanded` / `Collapsed`.
4. **Identity & Custom Artwork Card:**
   - `App Name`: Text input (default `Hitori`, updates sidebar title & `<title>`).
   - **Uploaders** (each with `72×42px` or `42×42px` preview thumbnail, `Upload` `.buttonlike`, and `Reset` `.outlined` button):
     - `Background Wallpaper`
     - `Overview Banner`
     - `Custom Logo` (defaults to `/logo.svg`)
     - `Custom Favicon` (defaults to `/favicon.svg`)
5. **Theme Portability Card:**
   - `Export Theme JSON` (downloads current seed, mode, glass sliders, sidebar side, and identity config).
   - `Import Theme JSON` (validates schema, applies immediately via `applyScheme`, shows toast).
   - `Reset Appearance to Defaults` (with confirmation).

---

## 7. Responsive Behavior, Accessibility & Motion

### 7.1 Breakpoints
| Breakpoint | Behavior |
| :--- | :--- |
| **`>= 1500px` (Wide Desktop)** | Content centered (`max-width: 1550px`), 5–6 album columns, spacious 2-column Expanded Now Playing sheet. |
| **`1101px–1499px` (1080p Compact)** | Default compact spacing (`padding: 16px 22px`, `52px` Now Playing bar, `220px` sidebar, 4-col Overview stats/cards). |
| **`801px–1100px` (Tablet)** | Narrower sidebar (`200px` or collapsed `72px`), 1-column settings grid, slightly tighter toolbar and Now Playing title width (`160px`). |
| **`<= 800px` (Mobile Drawer)** | Sidebar becomes fixed slide-over drawer (`width: min(280px, calc(100vw - 48px))`, respects left/right config) with `.navigationbackdrop` scrim (`z-index: 30`). Stats collapse to 2×2 grid; bottom grids stack to 1 column; volume slider moves into Expanded Sheet. |
| **`<= 600px` (Phone Compact)** | Now Playing bar shifts to Shana's **3-row grid**: Row 1 (`44px` menu toggle + Title/Artist + Cast + Expand), Row 2 (Transport controls, `44×44px` touch targets), Row 3 (Elapsed + full-width Seek slider + Duration). Touch devices (`pointer: coarse`) keep card quick-play buttons visible (`opacity: 1`). |

### 7.2 Accessibility & Keyboard Support
- **Focus Rings:** Every interactive control uses `:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }`.
- **Global Shortcuts** (disabled when typing in `<input>`/`<textarea>`): `Space` (Play/Pause), `ArrowLeft`/`ArrowRight` (Seek ±5s), `M` (Mute), `L` (Toggle Expanded Lyrics/Queue), `/` (Focus search).
- **ARIA:** `role="tablist"` / `role="tab"` / `aria-selected` for Library & Settings tabs; `role="menu"` / `role="menuitem"` with Escape/arrow support for context menus; `aria-live="polite"` for toast notifications and track-change announcements.

### 7.3 Reduced Motion (`@media (prefers-reduced-motion: reduce)`)
- Disable `screen-enter` page animations, sidebar width/collapse transitions, Now Playing sheet `grid-template-rows` animation, chevron rotations, and card hover opacity transitions.
- Disable `.titleoverflow > span` marquee animation (fall back to clean `text-overflow: ellipsis` or horizontal scroll).
- Synced lyrics use instant scroll (`behavior: 'auto'`) instead of smooth scrolling.
