use crate::{
    appearance::image_ext,
    config::Config,
    db::now_secs,
    state::AppState,
    storage::{LibraryMode, Walk},
};
use anyhow::Result;
use lofty::{
    file::{AudioFile, TaggedFileExt},
    picture::PictureType,
    tag::{Accessor, ItemKey},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{atomic::Ordering, Arc},
    time::{Duration, UNIX_EPOCH},
};

pub const AUDIO_EXTS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "m4a", "mp4", "aac", "wav", "aiff", "aif", "wv", "wma",
    "webm", "alac",
];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// Resolve `rel` inside `root`, rejecting traversal and symlink escapes.
pub fn safe_resolve(root: &Path, rel: &str) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let candidate = root.join(rel).canonicalize().ok()?;
    candidate.starts_with(&root).then_some(candidate)
}

/// Filename stem without leading track numbers ("01 - Song_Name" -> "Song Name").
pub fn clean_stem(stem: &str) -> String {
    let spaced = stem.replace('_', " ");
    let trimmed = spaced.trim();
    let digits = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
    let out = if digits > 0 && digits <= 3 {
        let rest = trimmed[digits..].trim_start_matches(|c: char| c == '-' || c == '.' || c == ' ');
        if rest.is_empty() { trimmed } else { rest }
    } else {
        trimmed
    };
    out.trim().to_string()
}

pub fn is_synced(text: &str) -> bool {
    text.lines().any(|l| {
        let b = l.trim().as_bytes();
        b.len() > 5 && b[0] == b'[' && b[1].is_ascii_digit() && b[2].is_ascii_digit() && b[3] == b':'
    })
}

/// Strip `[mm:ss.xx]` style tags to get plain lyrics from LRC text.
pub fn strip_timestamps(text: &str) -> String {
    text.lines()
        .map(|l| {
            let mut s = l.trim();
            while s.starts_with('[') {
                match s.find(']') {
                    Some(i) => s = s[i + 1..].trim_start(),
                    None => break,
                }
            }
            s.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Returns (synced, plain).
pub fn classify_lyrics(text: &str) -> (Option<String>, Option<String>) {
    let text = text.trim();
    if text.is_empty() {
        return (None, None);
    }
    if is_synced(text) {
        (Some(text.to_string()), Some(strip_timestamps(text)).filter(|p| !p.is_empty()))
    } else {
        (None, Some(text.to_string()))
    }
}

pub struct Parsed {
    pub rel_path: String,
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    pub year: Option<i64>,
    pub release_date: Option<String>,
    pub genre: Option<String>,
    pub duration: f64,
    pub bitrate: Option<i64>,
    pub sample_rate: Option<i64>,
    pub format: String,
    pub size: i64,
    pub mtime: i64,
    pub lyrics: Option<(Option<String>, Option<String>, &'static str)>,
    pub artwork: Option<(Vec<u8>, &'static str)>,
    /// True when `artwork` came from the file's embedded picture (vs. a folder cover).
    pub artwork_embedded: bool,
}

fn nonempty(s: Option<impl AsRef<str>>) -> Option<String> {
    s.map(|s| s.as_ref().trim().to_string()).filter(|s| !s.is_empty())
}

pub fn find_folder_cover(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(usize, PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        let (Some(stem), Some(ext)) = (
            p.file_stem().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase()),
            p.extension().and_then(|s| s.to_str()).map(|s| s.to_ascii_lowercase()),
        ) else {
            continue;
        };
        if !["jpg", "jpeg", "png", "webp"].contains(&ext.as_str()) {
            continue;
        }
        if let Some(rank) = ["cover", "folder", "front", "album"].iter().position(|n| *n == stem) {
            if best.as_ref().map(|(r, _)| rank < *r).unwrap_or(true) {
                best = Some((rank, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

fn read_folder_cover(dir: &Path) -> Option<(Vec<u8>, &'static str)> {
    let path = find_folder_cover(dir)?;
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > 20 * 1024 * 1024 {
        return None;
    }
    image_ext(&bytes).filter(|e| *e != "ico").map(|e| (bytes, e))
}

fn sidecar_lyrics(path: &Path) -> Option<(Option<String>, Option<String>)> {
    for ext in ["lrc", "txt"] {
        let p = path.with_extension(ext);
        if let Ok(text) = std::fs::read_to_string(&p) {
            let (synced, plain) = classify_lyrics(&text);
            if synced.is_some() || plain.is_some() {
                return Some((synced, plain));
            }
        }
    }
    None
}

/// Parse tags/properties from a local audio file. `rel_path` (forward slashes) provides the
/// filename fallbacks; `parent_name` is the containing folder's name (album fallback).
/// Sidecar lyrics and folder covers are resolved by the caller.
pub fn parse_audio(local: &Path, rel_path: &str, size: i64, mtime: i64, parent_name: Option<&str>) -> Parsed {
    let rel = Path::new(rel_path);
    let format = rel
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let stem = rel.file_stem().and_then(|s| s.to_str()).unwrap_or("Unknown Track");

    let mut p = Parsed {
        rel_path: rel_path.to_string(),
        title: clean_stem(stem),
        artist: "Unknown Artist".into(),
        album_artist: String::new(),
        album: String::new(),
        track_no: None,
        disc_no: None,
        year: None,
        release_date: None,
        genre: None,
        duration: 0.0,
        bitrate: None,
        sample_rate: None,
        format,
        size,
        mtime,
        lyrics: None,
        artwork: None,
        artwork_embedded: false,
    };

    let mut tag_title = None;
    let mut tag_artist = None;
    let mut tag_album = None;
    if let Ok(tf) = lofty::read_from_path(local) {
        let props = tf.properties();
        p.duration = props.duration().as_secs_f64();
        p.bitrate = props.audio_bitrate().map(|b| b as i64);
        p.sample_rate = props.sample_rate().map(|b| b as i64);
        if let Some(tag) = tf.primary_tag().or_else(|| tf.first_tag()) {
            tag_title = nonempty(tag.title());
            tag_artist = nonempty(tag.artist());
            tag_album = nonempty(tag.album());
            p.album_artist = nonempty(tag.get_string(&ItemKey::AlbumArtist)).unwrap_or_default();
            p.track_no = tag.track().map(|v| v as i64);
            p.disc_no = tag.disk().map(|v| v as i64);
            p.year = tag.year().map(|v| v as i64);
            p.release_date = nonempty(tag.get_string(&ItemKey::ReleaseDate))
                .or_else(|| nonempty(tag.get_string(&ItemKey::RecordingDate)))
                .or_else(|| p.year.map(|y| y.to_string()));
            if p.year.is_none() {
                p.year = p
                    .release_date
                    .as_deref()
                    .and_then(crate::file_ops::parse_year_from_date);
            }
            p.genre = nonempty(tag.genre());
            if let Some(text) = tag.get_string(&ItemKey::Lyrics) {
                let (s, pl) = classify_lyrics(text);
                if s.is_some() || pl.is_some() {
                    p.lyrics = Some((s, pl, "embedded"));
                }
            }
            let pics = tag.pictures();
            let pic = pics
                .iter()
                .find(|x| x.pic_type() == PictureType::CoverFront)
                .or_else(|| pics.first());
            if let Some(pic) = pic {
                if let Some(ext) = image_ext(pic.data()).filter(|e| *e != "ico") {
                    p.artwork = Some((pic.data().to_vec(), ext));
                    p.artwork_embedded = true;
                }
            }
        }
    }
    if let Some(t) = tag_title {
        p.title = t;
    }
    if let Some(a) = tag_artist {
        p.artist = a;
    }
    p.album = tag_album.unwrap_or_else(|| {
        parent_name
            .map(str::to_string)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Unknown Album".into())
    });
    if p.album_artist.is_empty() {
        p.album_artist = p.artist.clone();
    }
    p
}

/// Local-filesystem convenience wrapper (used for staged downloads): parses tags and also
/// resolves sidecar lyrics and a folder cover next to the file.
pub fn parse_file(root: &Path, path: &Path) -> Result<Parsed> {
    let meta = std::fs::metadata(path)?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let rel_path = path
        .strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    let parent = path.parent().unwrap_or(root);
    let parent_name = if parent == root {
        None
    } else {
        parent.file_name().and_then(|n| n.to_str())
    };
    let mut p = parse_audio(path, &rel_path, meta.len() as i64, mtime, parent_name);
    if p.lyrics.is_none() {
        if let Some((s, pl)) = sidecar_lyrics(path) {
            p.lyrics = Some((s, pl, "sidecar"));
        }
    }
    if p.artwork.is_none() {
        p.artwork = read_folder_cover(parent);
    }
    Ok(p)
}
/// Store deduplicated artwork bytes, returning the artworks row id.
pub fn store_artwork(conn: &Connection, cfg: &Config, bytes: &[u8]) -> Result<i64> {
    let ext = image_ext(bytes)
        .filter(|e| *e != "ico")
        .ok_or_else(|| anyhow::anyhow!("not a supported image"))?;
    let sha = format!("{:x}", Sha256::digest(bytes));
    if let Some(id) = conn
        .query_row("SELECT id FROM artworks WHERE sha256 = ?1", params![sha], |r| r.get(0))
        .optional()?
    {
        return Ok(id);
    }
    let dir = cfg.artwork_dir();
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("{sha}.{ext}"));
    if !file.exists() {
        std::fs::write(&file, bytes)?;
    }
    let mime = match ext {
        "jpg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        _ => "image/gif",
    };
    conn.execute(
        "INSERT INTO artworks(sha256, ext, mime, size_bytes, created_at) VALUES (?1,?2,?3,?4,?5)",
        params![sha, ext, mime, bytes.len() as i64, now_secs()],
    )?;
    Ok(conn.last_insert_rowid())
}

struct Existing {
    id: i64,
    size: i64,
    mtime: i64,
    artwork_id: Option<i64>,
    artwork_source: Option<String>,
    lyrics_source: Option<String>,
    metadata_locked: bool,
    added_at: i64,
}

fn apply_extras(
    conn: &Connection,
    cfg: &Config,
    id: i64,
    p: &Parsed,
    prev_lyrics_source: Option<&str>,
    prev_artwork_source: Option<&str>,
    art_source: &str,
) -> Result<()> {
    if let Some((synced, plain, source)) = &p.lyrics {
        if prev_lyrics_source != Some("manual") {
            conn.execute(
                "UPDATE tracks SET lyrics_synced=?1, lyrics_plain=?2, lyrics_source=?3 WHERE id=?4",
                params![synced, plain, source, id],
            )?;
        }
    }
    if let Some((bytes, _)) = &p.artwork {
        if prev_artwork_source != Some("custom") {
            if let Ok(art_id) = store_artwork(conn, cfg, bytes) {
                conn.execute(
                    "UPDATE tracks SET artwork_id=?1, artwork_source=?2 WHERE id=?3",
                    params![art_id, art_source, id],
                )?;
            }
        }
    }
    Ok(())
}

#[derive(Debug, Default, Clone)]
pub struct ScanReport {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub unchanged: usize,
    pub errors: usize,
    pub total: usize,
    pub library_available: bool,
}

impl ScanReport {
    pub fn to_json(&self) -> Value {
        json!({
            "added": self.added, "updated": self.updated, "removed": self.removed,
            "unchanged": self.unchanged, "errors": self.errors, "total": self.total,
            "libraryAvailable": self.library_available,
        })
    }
}

/// Scan the library through `app.storage` (local directory or SMB share) and sync the database.
/// Unchanged files (same size + mtime) are skipped without reading any file bytes; only new or
/// changed files are fetched (SMB: downloaded to a temp file) for tag parsing. When the library
/// is unreachable nothing is deleted.
pub async fn scan_library(app: &AppState) -> Result<ScanReport> {
    let mut report = ScanReport::default();
    let scan_started_at = now_secs();
    let walk = app.storage.walk_audio_files(app).await;
    if !walk.available {
        if let Some(e) = &walk.error {
            tracing::warn!("scan: library unavailable: {e}");
        }
        // Missing / unmounted / unreachable library: keep existing rows untouched.
        return Ok(report);
    }
    report.library_available = true;

    let mut existing: HashMap<String, Existing> = HashMap::new();
    {
        let conn = app.db.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT path, id, size_bytes, mtime_secs, artwork_id, artwork_source, lyrics_source, metadata_locked, added_at FROM tracks",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                Existing {
                    id: r.get(1)?,
                    size: r.get(2)?,
                    mtime: r.get(3)?,
                    artwork_id: r.get(4)?,
                    artwork_source: r.get(5)?,
                    lyrics_source: r.get(6)?,
                    metadata_locked: r.get::<_, i64>(7)? != 0,
                    added_at: r.get(8)?,
                },
            ))
        })?;
        for row in rows {
            let (k, v) = row?;
            existing.insert(k, v);
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut cover_cache: HashMap<String, Option<Arc<(Vec<u8>, &'static str)>>> = HashMap::new();

    for entry in &walk.files {
        let rel = entry.rel.clone();
        seen.insert(rel.clone());
        report.total += 1;
        let dir = rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_string();

        if let Some(ex) = existing.get(&rel) {
            if ex.size == entry.size && ex.mtime == entry.mtime {
                report.unchanged += 1;
                if ex.artwork_id.is_none() && !ex.metadata_locked {
                    if let Some(art) = folder_cover(app, &walk, &mut cover_cache, &dir).await {
                        let conn = app.db.lock().unwrap();
                        if let Ok(aid) = store_artwork(&conn, &app.cfg, &art.0) {
                            let _ = conn.execute(
                                "UPDATE tracks SET artwork_id=?1, artwork_source='folder' WHERE id=?2",
                                params![aid, ex.id],
                            );
                        }
                    }
                }
                continue;
            }
        }

        // New or changed: fetch to a local path and parse tags off the async runtime.
        let ext = rel.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
        let guard = match app.storage.download_to_temp(app, &rel, &ext).await {
            Ok(g) => g,
            Err(e) => {
                tracing::warn!("scan: failed to read {rel}: {e}");
                report.errors += 1;
                continue;
            }
        };
        let local = guard.path().to_path_buf();
        let (rel2, size, mtime) = (rel.clone(), entry.size, entry.mtime);
        let parent_name = rel.rsplit_once('/').map(|(d, _)| d.rsplit('/').next().unwrap_or(d).to_string());
        let parsed = tokio::task::spawn_blocking(move || {
            parse_audio(&local, &rel2, size, mtime, parent_name.as_deref())
        })
        .await;
        drop(guard); // removes the temp copy (SMB); a no-op for local files
        let mut parsed = match parsed {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("scan: failed to parse {rel}: {e}");
                report.errors += 1;
                continue;
            }
        };

        // Sidecar lyrics (.lrc preferred, then .txt) found by the walk.
        if parsed.lyrics.is_none() {
            let stem_rel = rel.rsplit_once('.').map(|(b, _)| b).unwrap_or(&rel).to_string();
            for ext in ["lrc", "txt"] {
                let side = format!("{stem_rel}.{ext}");
                if !walk.sidecars.contains(&side) {
                    continue;
                }
                if let Ok(bytes) = app.storage.read_bytes(app, &side).await {
                    let (s, pl) = classify_lyrics(&String::from_utf8_lossy(&bytes));
                    if s.is_some() || pl.is_some() {
                        parsed.lyrics = Some((s, pl, "sidecar"));
                        break;
                    }
                }
            }
        }
        // Embedded artwork wins over folder art.
        let art_source = if parsed.artwork_embedded { "embedded" } else { "folder" };
        if parsed.artwork.is_none() {
            if let Some(art) = folder_cover(app, &walk, &mut cover_cache, &dir).await {
                parsed.artwork = Some((art.0.clone(), art.1));
            }
        }

        let conn = app.db.lock().unwrap();
        let res: Result<()> = (|| {
            if let Some(ex) = existing.get(&rel) {
                if ex.metadata_locked {
                    conn.execute(
                        "UPDATE tracks SET duration_secs=?1, bitrate=?2, sample_rate=?3, format=?4,
                         size_bytes=?5, mtime_secs=?6 WHERE id=?7",
                        params![
                            parsed.duration, parsed.bitrate, parsed.sample_rate, parsed.format,
                            parsed.size, parsed.mtime, ex.id
                        ],
                    )?;
                } else {
                    conn.execute(
                        "UPDATE tracks SET title=?1, artist=?2, album_artist=?3, album=?4, track_no=?5, disc_no=?6,
                         year=?7, release_date=?8, genre=?9, duration_secs=?10, bitrate=?11, sample_rate=?12, format=?13,
                         size_bytes=?14, mtime_secs=?15 WHERE id=?16",
                        params![
                            parsed.title, parsed.artist, parsed.album_artist, parsed.album, parsed.track_no,
                            parsed.disc_no, parsed.year, parsed.release_date, parsed.genre, parsed.duration,
                            parsed.bitrate, parsed.sample_rate, parsed.format, parsed.size, parsed.mtime, ex.id
                        ],
                    )?;
                    apply_extras(
                        &conn,
                        &app.cfg,
                        ex.id,
                        &parsed,
                        ex.lyrics_source.as_deref(),
                        ex.artwork_source.as_deref(),
                        art_source,
                    )?;
                }
                report.updated += 1;
            } else {
                conn.execute(
                    "INSERT INTO tracks(path, title, artist, album_artist, album, track_no, disc_no, year,
                     release_date, genre, duration_secs, bitrate, sample_rate, format, size_bytes, mtime_secs, added_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
                    params![
                        parsed.rel_path, parsed.title, parsed.artist, parsed.album_artist, parsed.album,
                        parsed.track_no, parsed.disc_no, parsed.year, parsed.release_date, parsed.genre,
                        parsed.duration, parsed.bitrate, parsed.sample_rate, parsed.format, parsed.size,
                        parsed.mtime, now_secs()
                    ],
                )?;
                let id = conn.last_insert_rowid();
                apply_extras(&conn, &app.cfg, id, &parsed, None, None, art_source)?;
                let norm_rel = parsed.rel_path.replace('\\', "/");
                let _ = conn.execute(
                    "UPDATE download_jobs
                     SET track_id = ?1
                     WHERE track_id IS NULL
                       AND (file_rel_path = ?2 OR REPLACE(file_rel_path, '\\', '/') = ?3)",
                    params![id, parsed.rel_path, norm_rel],
                );
                report.added += 1;
            }
            Ok(())
        })();
        if let Err(e) = res {
            tracing::warn!("scan: db error for {rel}: {e}");
            report.errors += 1;
        }
    }

    // Only prune rows when every directory was listed successfully.
    if walk.complete {
        let missing: Vec<(&String, &Existing)> = existing
            .iter()
            .filter(|(path, _)| !seen.contains(*path))
            .collect();
        let verify_via_storage = missing.len() <= 100;
        let mut to_delete: Vec<i64> = Vec::new();
        for (path, ex) in missing {
            if ex.added_at >= scan_started_at - 5 {
                continue;
            }
            if verify_via_storage {
                match app.storage.exists(app, path).await {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(e) => {
                        tracing::warn!("scan: skipping removal of {path} after existence check error: {e}");
                        continue;
                    }
                }
            }
            to_delete.push(ex.id);
        }
        if !to_delete.is_empty() {
            let conn = app.db.lock().unwrap();
            for id in to_delete {
                conn.execute("DELETE FROM tracks WHERE id = ?1", params![id])?;
                report.removed += 1;
            }
        }
    } else {
        tracing::warn!("scan: incomplete listing; skipping removal of missing tracks");
    }
    if report.added > 0 || report.updated > 0 || report.removed > 0 {
        crate::audiomuse::notify_library_changed(app);
    }
    Ok(report)
}

async fn folder_cover(
    app: &AppState,
    walk: &Walk,
    cache: &mut HashMap<String, Option<Arc<(Vec<u8>, &'static str)>>>,
    dir: &str,
) -> Option<Arc<(Vec<u8>, &'static str)>> {
    if let Some(c) = cache.get(dir) {
        return c.clone();
    }
    let res = match walk.covers.get(dir) {
        Some(rel) => match app.storage.read_bytes(app, rel).await {
            Ok(b) if b.len() <= 20 * 1024 * 1024 => {
                image_ext(&b).filter(|e| *e != "ico").map(|e| Arc::new((b, e)))
            }
            _ => None,
        },
        None => None,
    };
    cache.insert(dir.to_string(), res.clone());
    res
}

struct ScanRunningGuard<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for ScanRunningGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Run a scan, recording status in app state. Scans never overlap.
pub async fn run_scan(state: &AppState) -> Result<ScanReport> {
    let _guard = state.scan.guard.lock().await;
    state.scan.running.store(true, Ordering::SeqCst);
    let _running_guard = ScanRunningGuard(&state.scan.running);
    let result = scan_library(state).await;
    drop(_running_guard);
    if let Ok(r) = &result {
        let mut v = r.to_json();
        v["finishedAt"] = json!(now_secs());
        *state.scan.last.lock().unwrap() = Some(v);
        tracing::info!(
            "scan complete: +{} ~{} -{} ({} files, {} errors)",
            r.added, r.updated, r.removed, r.total, r.errors
        );
    }
    tokio::spawn(crate::romaji::backfill_search_romaji(state.clone()));
    result
}

fn is_probe_event(ev: &notify::Event) -> bool {
    !ev.paths.is_empty()
        && ev.paths.iter().all(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(".hitori-write-probe"))
                .unwrap_or(false)
        })
}

/// Keeps the library in sync: filesystem events (debounced) in local mode, periodic incremental
/// polling in SMB mode. Re-arms immediately when the library source changes.
pub fn spawn_watcher(state: AppState) {
    use notify::{RecursiveMode, Watcher};
    tokio::spawn(async move {
        loop {
            let src = state.storage.source();
            match src.mode {
                LibraryMode::Smb => {
                    let secs = src.smb.poll_interval_secs;
                    if secs == 0 {
                        // Manual scans only; wait until the configuration changes.
                        state.storage.changed.notified().await;
                        continue;
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(secs)) => {
                            if let Err(e) = run_scan(&state).await {
                                tracing::warn!("smb poll scan failed: {e}");
                            }
                        }
                        _ = state.storage.changed.notified() => {}
                    }
                }
                LibraryMode::Local => {
                    let root = state.cfg.library_dir.clone();
                    if !root.is_dir() {
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                            _ = state.storage.changed.notified() => {}
                        }
                        continue;
                    }
                    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<notify::Result<notify::Event>>();
                    let mut watcher = match notify::recommended_watcher(move |res| {
                        let _ = tx.send(res);
                    }) {
                        Ok(w) => w,
                        Err(e) => {
                            tracing::warn!("watcher unavailable: {e}");
                            tokio::time::sleep(Duration::from_secs(60)).await;
                            continue;
                        }
                    };
                    if let Err(e) = watcher.watch(&root, RecursiveMode::Recursive) {
                        tracing::warn!("cannot watch {}: {e}", root.display());
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        continue;
                    }
                    tracing::info!("watching {}", root.display());
                    'watch: loop {
                        tokio::select! {
                            ev = rx.recv() => match ev {
                                Some(Ok(first)) => {
                                    if is_probe_event(&first) {
                                        continue 'watch;
                                    }
                                    // Debounce: wait for a quiet period of 3s.
                                    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await {}
                                    if let Err(e) = run_scan(&state).await {
                                        tracing::warn!("watch rescan failed: {e}");
                                    }
                                }
                                Some(Err(e)) => {
                                    tracing::warn!("watch error: {e}");
                                    break 'watch;
                                }
                                None => break 'watch,
                            },
                            _ = state.storage.changed.notified() => break 'watch,
                            _ = tokio::time::sleep(Duration::from_secs(10)) => {
                                if !root.is_dir() {
                                    break 'watch; // unmounted; re-arm later
                                }
                            }
                        }
                    }
                    drop(watcher);
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
    });
}
