# Hitori — Song Recognition, Metadata Editor & File Organizer UI/UX Spec

> **Role:** Art Director & Visual Assets  
> **Companion To:** `docs/DESIGN_SPEC.md` (Shana compact dark-purple Material 3 aesthetic, default accent `#b6a0ff`)  
> **Scope:** Frontend UI/UX specification for `RecognizeModal`, `EditTrackModal`, `OrganizeModal`, Library/Album entry points, `Settings → General & Library` controls, and `/providers` cards.

---

## 1. Shared Design Rules & Status Primitives

All new modals, badges, and forms inherit tokens from `docs/DESIGN_SPEC.md` (`--accent`, `--on-accent`, `--surface`, `--surface-low`, `--surface-high`, `--line`, `--text`, `--muted`, `--ok`, `--warn`, `--danger`, `--hitori-glass-blur`).

### 1.1 Read-Only Library Guard (`/music :ro`)
Whenever the backend reports the music library volume as read-only (`writable: false`):
- **Never hide** tag-writing or file-moving controls; keep them visible and `disabled` so users understand the capability exists.
- Show a compact amber status badge (`Read-only (:ro)`, `color: var(--warn); border: 1px solid color-mix(in srgb, var(--warn) 35%, transparent); background: color-mix(in srgb, var(--warn) 10%, transparent)`) with a concise tooltip/hint: *"Library is mounted read-only. Database metadata still saves normally."*

### 1.2 Reusable Badges & Indicators
| Semantic State | Visual Style | Example Copy |
| :--- | :--- | :--- |
| **Matched / Writable / Active** | `--ok` tint (`10%` bg, `35%` border, `--ok` text) | `Matched · MusicBrainz`, `Writable`, `Active`, `Synced LRC` |
| **Locked** | `--accent` tint (`14%` bg, `35%` border, `--accent` text + lock icon) | `Locked` |
| **Warning / Read-Only / Collision** | `--warn` tint (`10%` bg, `35%` border, `--warn` text) | `Read-only (:ro)`, `+3.4s`, `File exists` |
| **Mismatch / Error** | `--danger` tint (`12%` bg, `35%` border, `--danger` text) | `+18.2s`, `Lookup failed` |
| **Unmatched / Planned** | Neutral subtle (`--line` border, `--muted` text) | `Unmatched`, `Planned` |

- All durations, duration diffs (`±0.4s`), confidence scores (`96%`), and track/disc numbers **must** use `font-variant-numeric: tabular-nums`.

---

## 2. Recognize / Match Track Modal (`RecognizeModal`)

### 2.1 Container & Geometry
- **Backdrop:** `.modalback` (`background: rgb(7 5 11 / 0.72); backdrop-filter: blur(8px)`).
- **Modal Shell:** `width: min(760px, calc(100vw - 32px)); max-height: 88dvh; display: flex; flex-direction: column; padding: 0; overflow: hidden;` (uses `--surface-high`, `border-radius: 20px`, `border: 1px solid var(--line)`).
- **Three-zone flex layout:** Fixed Header → Fixed Search/Filter Bar → Scrollable Candidate List (`flex: 1; min-height: 0; overflow-y: auto`) → Sticky Footer Apply Controls.

### 2.2 Header (`padding: 18px 22px 14px; border-bottom: 1px solid var(--line)`)
- **Top Row:** Eyebrow `RECOGNIZE TRACK` + Close `×` `.iconbtn` (top-right).
- **Track Context Row:**
  - `36×36px` current cover thumb (`/default-cover.svg` fallback, `border-radius: 6px`).
  - Current title (`15px`, `font-weight: 600`) + muted subline (`11px`, `color: var(--muted)`): relative filename (`01 - unknown.flac`) · duration (`03:42`, tabular-nums) · format pill (`FLAC`).
  - Right-aligned **Status Badge:** `Unmatched`, `Matched · <Provider>`, or `Locked` (if locked, show a subtle inline note: *"Applying a match will update this locked track."*).

### 2.3 Provider Filter & Search Bar (`padding: 12px 22px; border-bottom: 1px solid var(--line)`)
- **Row 1 (Provider Chips):** Segmented `.chips` group: `All` (default active) | `MusicBrainz` | `iTunes` | `Deezer`.
- **Row 2 (Search Toolbar):**
  - Search `<input>` (`flex: 1`, pre-filled with `<artist> <title>` or cleaned filename stem, clear `×` button, `Enter` triggers search).
  - `Search` button (`.tonal`).
  - `Auto-match` button (`.outlined` with sparkle/wand icon — queries all enabled providers using track tags + duration scoring and auto-selects the top candidate if confidence >= threshold).

### 2.4 Scrollable Candidate Result Cards (`padding: 14px 22px; display: flex; flex-direction: column; gap: 10px`)
Each candidate renders as a selectable `<button>` / radio-card (`display: grid; grid-template-columns: 64px minmax(0, 1fr) auto; gap: 14px; align-items: center; padding: 10px 12px; border-radius: 12px; border: 1px solid var(--line); background: var(--surface); text-align: left`):
- **Cover Preview (`64×64px`):** Square artwork (`border-radius: 8px; object-fit: cover`, fallback `/default-cover.svg`).
- **Metadata Column (`min-width: 0`):**
  - Line 1: Track Title (`13px`, `font-weight: 600`, single-line truncate).
  - Line 2: Artist (`12px`, `color: var(--text)`) · Album (`12px`, `color: var(--muted)`).
  - Line 3 (meta pills row, `gap: 6px`, `margin-top: 6px`):
    - Release Date (`2024-05-17` or `2024`, `10px`, muted).
    - Track/Disc position if present (`Track 3`).
    - **Duration + Diff Pill:** e.g. `3:42` + pill `±0.4s` (`--ok` when `|diff| <= 2.0s`, `--warn` when `2.0s < |diff| <= 6.0s`, `--danger` when `> 6.0s`; omit diff pill if candidate has no duration).
- **Right Column (Provider & Confidence, right-aligned):**
  - Provider badge (`MusicBrainz`, `iTunes`, `Deezer`, `9px–10px` pill).
  - **Confidence Pill + Mini Bar:** Numeric percentage (`96%`, tabular-nums) above a `48px × 4px` rounded track filled in `--ok` (`>= 85%`), `--warn` (`65%–84%`), or `--muted` (`< 65%`).
- **Selection State:** Selected card gets `border-color: var(--accent); background: color-mix(in srgb, var(--accent) 12%, transparent)` and a subtle check circle in the top-right or left edge.
- **Feedback States:**
  - *Loading:* 3 skeleton cards with subtle pulse (static opacity under `prefers-reduced-motion`).
  - *Partial provider error:* Dismissible slim `.notice` banner at top of list (e.g., *"MusicBrainz timed out — showing iTunes and Deezer results"*).
  - *Empty:* Quiet centered message (`No matches found`) + suggestion to trim extra brackets/tags from the query.

### 2.5 Sticky Footer Apply Controls (`padding: 14px 22px 18px; border-top: 1px solid var(--line); background: var(--surface-low)`)
- **Apply Checkboxes Row** (`display: flex; flex-wrap: wrap; gap: 10px 18px; margin-bottom: 12px`):
  - `[x] Metadata`
  - `[x] Cover art`
  - `[x] Fetch lyrics (LRCLIB)`
  - `[ ] Write tags to file` (default reflects Settings preference; `disabled` with tooltip + `(:ro)` tag if library is read-only)
  - `[ ] Rename & move file` (`disabled` if library is read-only)
- **Live Target Path Preview (conditional):** Visible when `Rename & move file` is checked and a candidate is selected:
  - Compact single-line monospace bar (`padding: 7px 10px; border-radius: 8px; background: var(--surface); border: 1px solid var(--line); font-size: 11px`):
    `unsorted/neon.flac` → **`Midnight Pulse/Glass Horizon/01 - Neon Rain.flac`** (target in `--accent`).
  - If destination collides with an existing file, border switches to `--warn` with inline warning text: *"Destination exists — rename will be skipped or require manual path."*
- **Action Row (`display: flex; justify-content: flex-end; gap: 10px`):**
  - `Cancel` (`.outlined`)
  - `Apply match` (`.filled`, disabled if no candidate is selected or no apply checkbox is checked; displays inline spinner `Applying…` during request).

---

## 3. Edit Track Metadata, Artwork & File Modal (`EditTrackModal`)

### 3.1 Container & Tab Header
- **Modal Shell:** `width: min(720px, calc(100vw - 32px)); max-height: 88dvh; display: flex; flex-direction: column; overflow: hidden;`
- **Header:** Track title (`16px`, `font-weight: 600`), muted relative path subtitle (`11px`, monospace/truncated), `Locked` badge if locked, and Close `×` button.
- **Segmented Tabs Bar (`.chips`, `margin: 12px 22px 0`):**
  1. `Metadata`
  2. `Lyrics` (optional dot indicator when lyrics exist)
  3. `File & Folder` (optional amber dot if read-only)

### 3.2 Tab 1: Metadata
- **Desktop Layout (`>= 650px`):** 2-column grid (`grid-template-columns: 176px minmax(0, 1fr); gap: 22px; padding: 16px 22px`). Stacks to 1 column below `650px`.
- **Left Column — Artwork Editor:**
  - **Square Preview & Dropzone (`176×176px`, `border-radius: 12px`, `border: 1px solid var(--line)`):** Displays current or staged cover art (`/default-cover.svg` fallback). Dragging an image file over the box highlights `border: 2px dashed var(--accent)` with a frosted overlay `"Drop image"`.
  - **Action Controls (`margin-top: 10px; display: flex; flex-direction: column; gap: 6px`):**
    - `Upload cover` (`.tonal`, file picker `image/png,image/jpeg,image/webp`)
    - `From URL` (`.outlined` — toggles a compact inline URL `<input>` + `Load` button directly underneath)
    - `Clear` (`.textbtn` muted/danger, disabled when no custom cover is set)
  - **Album Scope Toggle (`margin-top: 12px; padding-top: 10px; border-top: 1px solid var(--line)`):**
    - Switch/checkbox: `Apply artwork to whole album` + small helper caption (`Updates N tracks in "<Album>"`, disabled if album is blank).
- **Right Column — Tag Fields (`display: grid; grid-template-columns: 1fr 1fr; gap: 10px 12px`):**
  - `Title` — spans 2 columns (`grid-column: 1 / -1`)
  - `Artist` | `Album Artist`
  - `Album` — spans 2 columns
  - `Release Date` (`placeholder="YYYY-MM-DD or YYYY"`, validates `^\d{4}(-\d{2}-\d{2})?$`) | `Year` (`type="number"`, `min="1900"`, `max="2100"`, auto-fills from Release Date prefix if Year is empty)
  - `Track #` (`type="number"`, `min="1"`) | `Disc #` (`type="number"`, `min="1"`)
  - `Genre` — spans 2 columns (with `<datalist>` populated from existing library genres)
- **Persistence Strip (full-width below grid, `margin-top: 14px; padding-top: 12px; border-top: 1px solid var(--line)`):**
  - Row 1: `Lock metadata from auto-overwrite` (`.settingsswitch`, muted caption: *"Prevents batch auto-recognize from overwriting your edits."*).
  - Row 2: `Write tags to audio file` checkbox + right-aligned library status pill (`Writable` or `Read-only (:ro)`). When read-only, checkbox is `disabled` and unchecked.

### 3.3 Tab 2: Lyrics
- **Toolbar (`display: flex; align-items: center; gap: 8px; margin-bottom: 10px`):**
  - **Live Synced Indicator Badge:** Dynamically inspects textarea content for `[mm:ss.xx]` timestamps:
    - Shows `Synced LRC · N lines` (`--ok` badge) when timestamps are detected.
    - Shows `Plain lyrics` (`--accent` badge) when non-empty without timestamps.
    - Shows `No lyrics` (muted badge) when empty.
  - Spacer
  - `Fetch from LRCLIB` (`.tonal`, shows spinner while fetching; populates textarea without closing modal so user can review before saving).
  - `Clear` (`.outlined`, disabled when empty).
- **Editor:** Full-width `<textarea>` (`min-height: 260px; font-family: ui-monospace, SFMono-Regular, Consolas, monospace; font-size: 12px; line-height: 1.65; resize: vertical`), placeholder `[00:12.40] Paste synced LRC or plain lyrics...`.
- **Helper Note (`11px`, muted):** *"Synced timestamps like `[01:23.45]` enable live line highlighting and click-to-seek in the expanded Now Playing sheet."*

### 3.4 Tab 3: File & Folder
- **Read-Only Guard:** If `/music` is `:ro`, display a prominent amber `.notice` at the top (*"Music folder is mounted read-only. Remount writable to rename or move files."*), and disable inputs + `Move / Rename file` button.
- **Current Path Box:** Label `Current relative path` + read-only monospace field (`background: var(--surface-low); padding: 9px 12px; border-radius: 10px; font-size: 12px`).
- **Template Quick-Fill Row:** `Apply naming template` (`.tonal` button) fills `Target folder` and `Filename` from the user's Settings template + current edited metadata.
- **Editable Destination Fields:**
  - `Target folder` (`<input>` with `<datalist>` of existing relative album folders so users can cleanly group loose tracks into an album directory, e.g., `Midnight Pulse/Glass Horizon`; empty = library root).
  - `Filename` (composite input group: editable stem `<input>` + fixed non-editable extension suffix pill e.g. `.flac` so extensions cannot be accidentally stripped).
- **Live Move Preview (`fromRelPath → toRelPath`):**
  - Clean two-line diff card (`border: 1px solid var(--line); border-radius: 10px; padding: 10px 12px; background: var(--surface)`):
    - `From:` muted strikethrough/dimmed current relative path
    - `To:` `--accent` highlighted destination relative path (or muted `No path change` if identical)
- **Collision Warning Banner:** If the backend dry-run/check reports an existing file at `toRelPath`, show an amber `.notice` (*"A file already exists at this destination. Choose a different folder or filename."*) and disable `Move / Rename file`.
- **Action Button:** Dedicated `Move / Rename file` (`.filled`) inside the File & Folder tab (or as the tab's primary footer CTA) so filesystem moves are always explicit and never triggered accidentally when saving a tag edit on Tab 1.

### 3.5 Modal Footer
- On **Metadata** & **Lyrics** tabs: `Cancel` (`.outlined`) + `Save changes` (`.filled`, shows unsaved dot if dirty).
- On **File & Folder** tab: `Close` (`.outlined`) + `Move / Rename file` (`.filled`, disabled if unchanged, read-only, or colliding).

---

## 4. Library, Album & Settings Entry Points

### 4.1 Library Table Row Trigger & Context Menu
- **Resting `…` Action Trigger (Visual Polish Fix):**
  - Every track row in `.queuetable` includes a trailing `36px` actions cell containing a `…` `.iconbtn` (`aria-label="Track actions"`).
  - **Opacity behavior:** Resting `opacity: 0.55` on desktop (clearly discoverable, never visually noisy), transitioning to `opacity: 1` on `tr:hover`, `tr:focus-within`, or `@media (pointer: coarse)`.
- **Track Context Menu (`.contextmenu`, right-click or `…` click):**
  - `Play Now` / `Play Next` / `Add to Queue`
  - Separator
  - **`Recognize / Match…`** (sparkle/search icon → opens `RecognizeModal`)
  - **`Edit metadata & file…`** (pencil icon → opens `EditTrackModal`)
  - Separator
  - `Add to Playlist ▸` / `Go to Album` / `Go to Artist` / `Track Info`
- **Subtle Metadata State Cues:** Optional tiny `12px` lock icon (`color: var(--accent)`) beside the track title or in the tooltip when a track is metadata-locked.

### 4.2 Library & Album Toolbar Actions
- **Library Toolbar (`Tracks` & `Albums` tabs):**
  - Add **`Auto-recognize unmatched`** (`.tonal` button, showing count e.g. `Auto-recognize (12)` when unmatched tracks > 0; muted/disabled when 0).
  - **Inline Progress Strip:** While batch recognition runs, display a compact banner directly beneath the toolbar (`padding: 8px 14px; border-radius: 10px; background: var(--surface); border: 1px solid color-mix(in srgb, var(--accent) 30%, var(--line)); display: flex; align-items: center; gap: 12px`):
    - Animated/accent progress bar (`height: 4px; flex: 1; max-width: 200px`)
    - Status readout (`Recognizing 4 / 12 · 3 matched · 1 unmatched`, tabular-nums)
    - `Cancel` (`.outlined` compact button)
- **Album Detail & Multi-Select `Organize files…` (`OrganizeModal`):**
  - **Entry points:**
    1. Album Detail hero action bar: `Organize files…` (`.outlined`).
    2. Library Track table optional multi-select checkboxes → floating bottom action bar (`N selected` | `Recognize` | `Organize files…` | `Add to Playlist` | `Clear`).
  - **`OrganizeModal` Layout (`width: min(760px, calc(100vw - 32px))`):**
    - Header: `Organize Files` + naming template pill + `/music` writable/read-only badge.
    - Preview table (`max-height: 48dvh; overflow-y: auto`): Checkbox | `Current Path` → `Target Path` (monospace `11px`, changed segments highlighted in `--accent`) | Status pill (`Ready` `--ok`, `Unchanged` muted, `Collision` `--warn`).
    - Summary line (`8 files to move · 2 unchanged · 1 collision skipped`) + `Prune empty folders` checkbox.
    - Footer: `Cancel` + `Apply N Moves` (`.filled`, disabled if 0 valid moves or `:ro`).

### 4.3 Settings → `General & Library`
Add a dedicated grouped `.panel` card titled **`Recognition & File Organization`** with a right-aligned header pill showing library writability (**`/music · Writable`** in `--ok` or **`/music · Read-only (:ro)`** in `--warn`):

| Setting Row | Control | Details & Helper Copy |
| :--- | :--- | :--- |
| **Auto-recognize new tracks** | `.settingsswitch` | Automatically query enabled providers and LRCLIB for newly scanned tracks. Locked tracks are never overwritten. |
| **Write edited tags to audio files** | `.settingsswitch` | Embed saved metadata and cover art into audio files on disk. Disabled with `:ro` hint when `/music` is read-only. |
| **File organize naming template** | `<input>` + token chips + live preview | Default: `{albumArtist}/{album}/{trackNo:02} - {title}`. Clickable mini-chips (`{albumArtist}`, `{artist}`, `{album}`, `{year}`, `{discNo}`, `{trackNo:02}`, `{title}`) insert at cursor. Below input, live monospace preview: `→ Midnight Pulse/Glass Horizon/01 - Neon Rain.flac`. |
| **Prune empty folders after move** | `.settingsswitch` | Remove empty parent directories inside `/music` after moving or renaming tracks. Disabled when `/music` is read-only. |

### 4.4 Providers Page (`/providers`)
Organize into two clear sections matching `docs/DESIGN_SPEC.md` Section 6.5:
1. **`Metadata & Lyrics Providers` (2-column `.settingsgrid`):**
   - **MusicBrainz** — `Active` badge (`--ok`), enable/disable switch, description: *"Open music encyclopedia for track matching, release dates, and Cover Art Archive."*
   - **iTunes** — `Active` badge (`--ok`), enable/disable switch, description: *"Fast catalog lookup and high-resolution square album artwork."*
   - **Deezer** — `Active` badge (`--ok`), enable/disable switch, description: *"Rich track, album, and artist metadata with duration matching."*
   - **LRCLIB** — `Active` badge (`--ok`), enable/disable switch, description: *"Synced LRC and plain-text lyrics matched by track, artist, album, and duration."*
2. **`Search & Acquisition` (Future-Ready Section):**
   - **Obscura (Headless Browser)** card:
     - Status badge: `Planned` (subtle lavender/muted pill).
     - Toggle switch: `disabled` (off).
     - Description: *"Future headless-browser provider for API-less metadata lookup, YouTube search, and external track downloads."*
     - Compact `.notice` footer inside or below the card explaining that local library playback, recognition, and editing work independently today and Obscura will activate once configured.

---

## 5. Responsive, Keyboard & Reduced-Motion Notes

- **Mobile (`<= 650px`):** Both `RecognizeModal` and `EditTrackModal` expand to near-full-screen sheets (`width: calc(100vw - 16px); max-height: 92dvh; border-radius: 16px`), candidate cards stack provider/confidence badges beneath metadata, and `EditTrackModal` stacks the Artwork column above the 1-column form fields.
- **Keyboard:** `Escape` closes modals (prompting if `EditTrackModal` has unsaved edits); `ArrowUp`/`ArrowDown` + `Enter` navigate candidate cards in `RecognizeModal`; all tabs use `role="tablist"` / `role="tab"` / `aria-selected`.
- **Reduced Motion:** Disable modal `screen-enter` animation, skeleton shimmer pulse, and progress bar transitions under `@media (prefers-reduced-motion: reduce)`.
