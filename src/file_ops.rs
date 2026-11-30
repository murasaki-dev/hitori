use crate::{
    config::Config,
    db,
    error::{ApiError, ApiResult},
    models::{folder_of, get_track},
    state::AppState,
};
use axum::{
    extract::{Path as AxumPath, State},
    Json,
};
use lofty::{
    config::WriteOptions,
    file::TaggedFileExt,
    picture::{MimeType, Picture, PictureType},
    probe::Probe,
    tag::{Accessor, ItemKey, Tag, TagExt},
};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs::OpenOptions,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use uuid::Uuid;

pub const DEFAULT_ORGANIZE_TEMPLATE: &str = "{albumArtist}/{album}/{trackNo:02} - {title}";

/// Extracts a 4-digit year prefix (e.g., from `2024-05-17` or `2024`).
pub fn parse_year_from_date(s: &str) -> Option<i64> {
    let t = s.trim();
    if t.len() < 4 || !t.as_bytes()[..4].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let y: i64 = t[..4].parse().ok()?;
    (1000..=2999).contains(&y).then_some(y)
}

/// Probes whether the music library directory is mounted writable.
pub fn is_library_writable(library_dir: &Path) -> bool {
    if !library_dir.is_dir() {
        return false;
    }
    let probe = library_dir.join(format!(".hitori-write-probe-{}", Uuid::new_v4()));
    match OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

#[derive(Debug, Clone)]
pub struct TrackTagData {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub release_date: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    pub genre: Option<String>,
    pub lyrics: Option<String>,
}

/// Writes metadata tags and optional CoverFront artwork into an audio file using `lofty`.
pub fn write_tags(path: &Path, data: &TrackTagData, artwork: Option<(&[u8], &str)>) -> ApiResult<()> {
    let mut tagged = Probe::open(path)
        .map_err(|e| ApiError::internal(format!("Failed to open audio file: {e}")))?
        .read()
        .map_err(|e| ApiError::bad_request(format!("Unsupported or unreadable audio file: {e}")))?;

    let tag_type = tagged.primary_tag_type();
    if tagged.primary_tag_mut().is_none() {
        tagged.insert_tag(Tag::new(tag_type));
    }
    let tag = if let Some(t) = tagged.primary_tag_mut() {
        t
    } else {
        tagged
            .first_tag_mut()
            .ok_or_else(|| ApiError::bad_request("Audio format does not support metadata tags"))?
    };

    tag.set_title(data.title.clone());
    tag.set_artist(data.artist.clone());
    tag.set_album(data.album.clone());

    if !data.album_artist.trim().is_empty() {
        tag.insert_text(ItemKey::AlbumArtist, data.album_artist.trim().to_string());
    } else {
        tag.remove_key(&ItemKey::AlbumArtist);
    }

    match data.genre.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(g) => tag.set_genre(g.to_string()),
        None => tag.remove_genre(),
    }
    match data.track_no.filter(|&n| n > 0) {
        Some(n) => tag.set_track(n as u32),
        None => tag.remove_track(),
    }
    match data.disc_no.filter(|&n| n > 0) {
        Some(n) => tag.set_disk(n as u32),
        None => tag.remove_disk(),
    }
    // Set/clear year first since lofty's set_year/remove_year modifies RecordingDate.
    let eff_year = data
        .year
        .filter(|&y| y > 0)
        .or_else(|| data.release_date.as_deref().and_then(parse_year_from_date));
    match eff_year {
        Some(y) => tag.set_year(y as u32),
        None => tag.remove_year(),
    }
    match data.release_date.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(rd) => {
            tag.insert_text(ItemKey::ReleaseDate, rd.to_string());
            tag.insert_text(ItemKey::RecordingDate, rd.to_string());
        }
        None => {
            tag.remove_key(&ItemKey::ReleaseDate);
        }
    }
    match data.lyrics.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(l) => {
            tag.insert_text(ItemKey::Lyrics, l.to_string());
        }
        None => {
            tag.remove_key(&ItemKey::Lyrics);
        }
    }

    if let Some((bytes, mime)) = artwork {
        let mime_type = match mime {
            "image/jpeg" | "image/jpg" => MimeType::Jpeg,
            "image/png" => MimeType::Png,
            "image/gif" => MimeType::Gif,
            other => MimeType::Unknown(other.to_string()),
        };
        tag.remove_picture_type(PictureType::CoverFront);
        tag.push_picture(Picture::new_unchecked(
            PictureType::CoverFront,
            Some(mime_type),
            None,
            bytes.to_vec(),
        ));
    }

    tag.save_to_path(path, WriteOptions::default())
        .map_err(|e| ApiError::internal(format!("Failed to save audio tags: {e}")))?;
    Ok(())
}

/// Refreshes `size_bytes` and `mtime_secs` in SQLite immediately after modifying a track file.
pub fn sync_file_stat_in_db(conn: &Connection, track_id: i64, abs_path: &Path) -> ApiResult<()> {
    let meta = std::fs::metadata(abs_path)?;
    let size = meta.len() as i64;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    conn.execute(
        "UPDATE tracks SET size_bytes = ?1, mtime_secs = ?2 WHERE id = ?3",
        params![size, mtime, track_id],
    )?;
    Ok(())
}

type DbTagRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Loads a track + cached artwork from SQLite (synchronous; never held across an await).
fn load_tag_job(
    conn: &Connection,
    cfg: &Config,
    track_id: i64,
) -> ApiResult<(String, TrackTagData, Option<(Vec<u8>, String)>)> {
    let row: DbTagRow = conn
        .query_row(
            "SELECT t.path, t.title, t.artist, t.album_artist, t.album, t.release_date, t.year,
                    t.track_no, t.disc_no, t.genre, t.lyrics_synced, t.lyrics_plain,
                    a.sha256, a.ext, a.mime
             FROM tracks t LEFT JOIN artworks a ON a.id = t.artwork_id WHERE t.id = ?1",
            params![track_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                    r.get(13)?,
                    r.get(14)?,
                ))
            },
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Track not found"),
            other => other.into(),
        })?;
    let artwork = match (row.12, row.13, row.14) {
        (Some(sha), Some(ext), Some(mime)) => {
            std::fs::read(cfg.artwork_dir().join(format!("{sha}.{ext}"))).ok().map(|b| (b, mime))
        }
        _ => None,
    };
    let data = TrackTagData {
        title: row.1,
        artist: row.2,
        album_artist: row.3,
        album: row.4,
        release_date: row.5,
        year: row.6,
        track_no: row.7,
        disc_no: row.8,
        genre: row.9,
        lyrics: row.10.or(row.11),
    };
    Ok((row.0, data, artwork))
}

/// Embeds the track's DB metadata (and cached artwork) into its audio file. Works on local files
/// in place; on SMB it downloads to a temp file, rewrites the tags and uploads the result back.
/// Updates `size_bytes` / `mtime_secs` afterwards.
pub async fn write_track_tags_from_db(app: &AppState, track_id: i64) -> ApiResult<()> {
    if !app.storage.is_writable(app).await {
        return Err(ApiError::conflict(
            "Music library is not writable; cannot write tags to files",
        ));
    }
    let (rel_path, data, artwork) = {
        let conn = app.db.lock().unwrap();
        load_tag_job(&conn, &app.cfg, track_id)?
    };
    let ext = rel_path.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();
    let guard = app
        .storage
        .download_to_temp(app, &rel_path, &ext)
        .await
        .map_err(|e| {
            if crate::storage::is_not_found(&e) {
                ApiError::not_found("Audio file not found in library")
            } else {
                crate::storage::api_err(e)
            }
        })?;
    let path = guard.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        write_tags(&path, &data, artwork.as_ref().map(|(b, m)| (b.as_slice(), m.as_str())))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;

    let (size, mtime) = if guard.is_temporary() {
        app.storage
            .put_file_from_local(app, guard.path(), &rel_path)
            .await
            .map_err(crate::storage::api_err)?
    } else {
        app.storage.stat(app, &rel_path).await.map_err(crate::storage::api_err)?
    };
    drop(guard);
    let conn = app.db.lock().unwrap();
    conn.execute(
        "UPDATE tracks SET size_bytes = ?1, mtime_secs = ?2 WHERE id = ?3",
        params![size, mtime, track_id],
    )?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct OrganizeTrackMeta {
    pub id: i64,
    pub rel_path: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub title: String,
    pub release_date: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    pub format: String,
}

fn load_organize_meta(conn: &Connection, track_id: i64) -> ApiResult<OrganizeTrackMeta> {
    conn.query_row(
        "SELECT id, path, artist, album_artist, album, title, release_date, year, track_no, disc_no, format
         FROM tracks WHERE id = ?1",
        params![track_id],
        |r| {
            Ok(OrganizeTrackMeta {
                id: r.get(0)?,
                rel_path: r.get(1)?,
                artist: r.get(2)?,
                album_artist: r.get(3)?,
                album: r.get(4)?,
                title: r.get(5)?,
                release_date: r.get(6)?,
                year: r.get(7)?,
                track_no: r.get(8)?,
                disc_no: r.get(9)?,
                format: r.get(10)?,
            })
        },
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Track not found"),
        other => other.into(),
    })
}

/// Sanitizes a single path segment (folder or filename stem) across Linux/Windows filesystems.
pub fn sanitize_component(s: &str, fallback: &str) -> String {
    let mut mapped = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_control() {
            continue;
        }
        match ch {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => mapped.push('-'),
            _ => mapped.push(ch),
        }
    }
    let collapsed = mapped.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_matches(|c: char| c == ' ' || c == '.' || c == '-').trim();
    let capped: String = trimmed.chars().take(140).collect();
    let final_s = capped.trim_matches(|c: char| c == ' ' || c == '.');
    if final_s.is_empty() || final_s == "." || final_s == ".." {
        fallback.to_string()
    } else {
        final_s.to_string()
    }
}

/// Validates a user-provided organize naming template stored in settings.
pub fn validate_template_setting(tpl: &str) -> ApiResult<String> {
    let t = tpl.trim();
    if t.is_empty() || t.chars().count() > 240 || t.chars().any(char::is_control) {
        return Err(ApiError::bad_request("organizeTemplate must be 1-240 characters"));
    }
    if t.starts_with('/') || t.starts_with('\\') || t.contains('\\') || t.split('/').any(|p| p == "..") {
        return Err(ApiError::bad_request(
            "organizeTemplate cannot start with '/' or contain '\\' or '..'",
        ));
    }
    Ok(t.to_string())
}

pub fn render_template(template: &str, track: &OrganizeTrackMeta, ext: &str) -> String {
    let tpl = if template.trim().is_empty() { DEFAULT_ORGANIZE_TEMPLATE } else { template.trim() };
    let artist = if track.artist.trim().is_empty() { "Unknown Artist" } else { track.artist.trim() };
    let album_artist = if track.album_artist.trim().is_empty() {
        artist
    } else {
        track.album_artist.trim()
    };
    let album = if track.album.trim().is_empty() { "Unknown Album" } else { track.album.trim() };
    let title = if track.title.trim().is_empty() { "Unknown Track" } else { track.title.trim() };
    let year_s = track
        .year
        .or_else(|| track.release_date.as_deref().and_then(parse_year_from_date))
        .map(|y| y.to_string())
        .unwrap_or_else(|| "Unknown Year".to_string());
    let trk = track.track_no.filter(|&n| n > 0).unwrap_or(0);
    let dsc = track.disc_no.filter(|&n| n > 0).unwrap_or(1);

    let replaced = tpl
        .replace('\\', "/")
        .replace("{albumArtist}", &sanitize_component(album_artist, "Unknown Artist"))
        .replace("{artist}", &sanitize_component(artist, "Unknown Artist"))
        .replace("{album}", &sanitize_component(album, "Unknown Album"))
        .replace("{title}", &sanitize_component(title, "Unknown Track"))
        .replace("{year}", &year_s)
        .replace("{trackNo:02}", &format!("{trk:02}"))
        .replace("{trackNo}", &trk.to_string())
        .replace("{discNo:02}", &format!("{dsc:02}"))
        .replace("{discNo}", &dsc.to_string());

    let mut segs: Vec<String> = replaced
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| sanitize_component(s, "Unknown"))
        .collect();
    if segs.is_empty() {
        segs.push(sanitize_component(title, "Unknown Track"));
    }

    let clean_ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    if !clean_ext.is_empty() {
        if let Some(last) = segs.last_mut() {
            let suffix = format!(".{clean_ext}");
            if last.to_ascii_lowercase().ends_with(&suffix) {
                let keep_len = last.len().saturating_sub(suffix.len());
                last.truncate(keep_len);
            }
            let stem = sanitize_component(last, "Unknown Track");
            *last = format!("{stem}.{clean_ext}");
        }
    }
    segs.join("/")
}

/// Validates and resolves `target_rel` inside `root`, rejecting traversal or symlink escapes.
pub fn resolve_destination(root: &Path, target_rel: &str) -> ApiResult<(String, PathBuf)> {
    let norm_in = target_rel.trim();
    if norm_in.is_empty() || norm_in.starts_with('/') || norm_in.starts_with('\\') || norm_in.contains('\\') {
        return Err(ApiError::bad_request("Destination path must be a relative path inside library"));
    }
    if norm_in.as_bytes().get(1) == Some(&b':') {
        return Err(ApiError::bad_request("Absolute Windows paths are not permitted"));
    }
    let parts: Vec<&str> = norm_in.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
        return Err(ApiError::bad_request("Destination path contains invalid traversal segments"));
    }

    let canon_root = root
        .canonicalize()
        .map_err(|_| ApiError::unavailable("Music library directory is unavailable"))?;

    let mut candidate = canon_root.clone();
    for part in &parts {
        candidate.push(part);
    }

    // Canonicalize the deepest existing ancestor to defeat symlink escapes even for new folders.
    let mut existing = candidate.clone();
    while !existing.exists() {
        let Some(p) = existing.parent() else {
            return Err(ApiError::bad_request("Destination escapes library root"));
        };
        existing = p.to_path_buf();
    }
    let canon_existing = existing
        .canonicalize()
        .map_err(|_| ApiError::bad_request("Invalid destination ancestor"))?;
    if !canon_existing.starts_with(&canon_root) {
        return Err(ApiError::bad_request("Destination escapes library root"));
    }
    if candidate.exists() {
        let canon_target = candidate
            .canonicalize()
            .map_err(|_| ApiError::bad_request("Invalid destination path"))?;
        if !canon_target.starts_with(&canon_root) {
            return Err(ApiError::bad_request("Destination escapes library root"));
        }
    }
    Ok((parts.join("/"), candidate))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeRequest {
    pub template: Option<String>,
    pub target_folder: Option<String>,
    pub file_name: Option<String>,
    pub prune_empty_dirs: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizePreview {
    pub track_id: i64,
    pub from_rel_path: String,
    pub to_rel_path: String,
    pub unchanged: bool,
    pub collision: bool,
    pub writable: bool,
    pub sidecars: Vec<String>,
}

fn validate_raw_rel_folder(raw: &str) -> ApiResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') || trimmed.contains('\\') {
        return Err(ApiError::bad_request("targetFolder cannot start with '/' or contain '\\'"));
    }
    if trimmed.as_bytes().get(1) == Some(&b':') {
        return Err(ApiError::bad_request("Absolute paths are not allowed in targetFolder"));
    }
    let trimmed_end = trimmed.trim_end_matches('/');
    let mut clean = Vec::new();
    for seg in trimmed_end.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(ApiError::bad_request("targetFolder contains invalid path segment"));
        }
        clean.push(sanitize_component(seg, "Unknown"));
    }
    Ok(clean.join("/"))
}

fn validate_raw_filename(raw: &str, ext: &str) -> ApiResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(ApiError::bad_request("fileName cannot be empty or '.' / '..'"));
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.as_bytes().get(1) == Some(&b':') {
        return Err(ApiError::bad_request("fileName must not contain directory separators"));
    }
    let clean_ext = ext.trim().trim_start_matches('.').to_ascii_lowercase();
    let stem = if !clean_ext.is_empty() {
        let suffix = format!(".{clean_ext}");
        if trimmed.to_ascii_lowercase().ends_with(&suffix) {
            &trimmed[..trimmed.len() - suffix.len()]
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    let safe_stem = sanitize_component(stem, "Unknown Track");
    if clean_ext.is_empty() {
        Ok(safe_stem)
    } else {
        Ok(format!("{safe_stem}.{clean_ext}"))
    }
}

pub fn compute_target_rel(conn: &Connection, meta: &OrganizeTrackMeta, req: &OrganizeRequest) -> ApiResult<String> {
    let ext = Path::new(&meta.rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
        .unwrap_or(&meta.format);

    if req.target_folder.is_some() || req.file_name.is_some() {
        let folder = match &req.target_folder {
            Some(tf) => validate_raw_rel_folder(tf)?,
            None => folder_of(&meta.rel_path),
        };
        let fname = match &req.file_name {
            Some(fn_str) => validate_raw_filename(fn_str, ext)?,
            None => Path::new(&meta.rel_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("track")
                .to_string(),
        };
        return Ok(if folder.is_empty() { fname } else { format!("{folder}/{fname}") });
    }

    let db_tpl = db::get_setting(conn, "organizeTemplate")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_ORGANIZE_TEMPLATE.to_string());
    let tpl = req.template.as_deref().unwrap_or(&db_tpl);
    Ok(render_template(tpl, meta, ext))
}

/// Syntax-only validation of a library destination (used for SMB, where there is no local
/// canonicalisation). Returns the normalised relative path.
pub fn validate_rel_syntax(target_rel: &str) -> ApiResult<String> {
    let norm_in = target_rel.trim();
    if norm_in.is_empty() || norm_in.starts_with('/') || norm_in.starts_with('\\') || norm_in.contains('\\') {
        return Err(ApiError::bad_request("Destination path must be a relative path inside library"));
    }
    if norm_in.as_bytes().get(1) == Some(&b':') {
        return Err(ApiError::bad_request("Absolute Windows paths are not permitted"));
    }
    let parts: Vec<&str> = norm_in.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.chars().any(char::is_control)) {
        return Err(ApiError::bad_request("Destination path contains invalid traversal segments"));
    }
    Ok(parts.join("/"))
}

/// Validate a destination against the active library storage.
pub fn validate_destination(app: &AppState, target_rel: &str) -> ApiResult<String> {
    match app.storage.mode() {
        crate::storage::LibraryMode::Local => {
            resolve_destination(&app.cfg.library_dir, target_rel).map(|(rel, _)| rel)
        }
        crate::storage::LibraryMode::Smb => validate_rel_syntax(target_rel),
    }
}

pub async fn preview_organize(app: &AppState, track_id: i64, req: &OrganizeRequest) -> ApiResult<OrganizePreview> {
    let (meta, target_rel) = {
        let conn = app.db.lock().unwrap();
        let meta = load_organize_meta(&conn, track_id)?;
        let target = compute_target_rel(&conn, &meta, req)?;
        (meta, target)
    };
    app.storage
        .stat(app, &meta.rel_path)
        .await
        .map_err(|_| ApiError::not_found("Source audio file not found in library"))?;

    let to_rel = validate_destination(app, &target_rel)?;
    let unchanged = to_rel == meta.rel_path;

    let other_has_path: bool = if unchanged {
        false
    } else {
        let conn = app.db.lock().unwrap();
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM tracks WHERE path = ?1 AND id <> ?2)",
            params![to_rel, track_id],
            |r| r.get(0),
        )?
    };
    let collision = !unchanged
        && (other_has_path || app.storage.exists(app, &to_rel).await.map_err(crate::storage::api_err)?);

    let mut sidecars: Vec<String> = Vec::new();
    if let Some((base, _)) = meta.rel_path.rsplit_once('.') {
        for ext in ["lrc", "txt"] {
            let s_rel = format!("{base}.{ext}");
            if app.storage.exists(app, &s_rel).await.unwrap_or(false) {
                sidecars.push(s_rel);
            }
        }
    }

    Ok(OrganizePreview {
        track_id,
        from_rel_path: meta.rel_path,
        to_rel_path: to_rel,
        unchanged,
        collision,
        writable: app.storage.is_writable(app).await,
        sidecars,
    })
}

pub async fn move_track_file(app: &AppState, track_id: i64, req: &OrganizeRequest) -> ApiResult<Value> {
    if !app.storage.is_writable(app).await {
        return Err(ApiError::conflict(
            "Music library is not writable; cannot move or rename files",
        ));
    }
    let preview = preview_organize(app, track_id, req).await?;
    if preview.collision {
        return Err(ApiError::conflict(format!(
            "A file already exists at '{}'",
            preview.to_rel_path
        )));
    }
    if preview.unchanged {
        let conn = app.db.lock().unwrap();
        return Ok(json!({
            "moved": false,
            "fromRelPath": preview.from_rel_path,
            "toRelPath": preview.to_rel_path,
            "sidecarsMoved": [],
            "track": get_track(&conn, track_id)?,
        }));
    }

    app.storage
        .rename(app, &preview.from_rel_path, &preview.to_rel_path)
        .await
        .map_err(crate::storage::api_err)?;

    let mut sidecars_moved = Vec::new();
    if let Some((to_base, _)) = preview.to_rel_path.rsplit_once('.') {
        for s_rel in &preview.sidecars {
            let ext = s_rel.rsplit_once('.').map(|(_, e)| e).unwrap_or("lrc");
            let d_rel = format!("{to_base}.{ext}");
            if validate_destination(app, &d_rel).is_err() {
                continue;
            }
            if !app.storage.exists(app, &d_rel).await.unwrap_or(true)
                && app.storage.rename(app, s_rel, &d_rel).await.is_ok()
            {
                sidecars_moved.push(d_rel);
            }
        }
    }

    let (size, mtime) = app
        .storage
        .stat(app, &preview.to_rel_path)
        .await
        .map_err(crate::storage::api_err)?;
    let should_prune = {
        let conn = app.db.lock().unwrap();
        conn.execute(
            "UPDATE tracks SET path = ?1, size_bytes = ?2, mtime_secs = ?3 WHERE id = ?4",
            params![preview.to_rel_path, size, mtime, track_id],
        )?;
        req.prune_empty_dirs
            .unwrap_or_else(|| db::get_bool(&conn, "pruneEmptyDirs", true))
    };
    if should_prune {
        app.storage.prune_empty_parents(app, &preview.from_rel_path).await;
    }

    let conn = app.db.lock().unwrap();
    Ok(json!({
        "moved": true,
        "fromRelPath": preview.from_rel_path,
        "toRelPath": preview.to_rel_path,
        "sidecarsMoved": sidecars_moved,
        "track": get_track(&conn, track_id)?,
    }))
}

pub async fn preview_handler(
    State(app): State<AppState>,
    AxumPath(id): AxumPath<i64>,
    body: Option<Json<OrganizeRequest>>,
) -> ApiResult<Json<OrganizePreview>> {
    let req = body.map(|b| b.0).unwrap_or_default();
    Ok(Json(preview_organize(&app, id, &req).await?))
}

pub async fn organize_handler(
    State(app): State<AppState>,
    AxumPath(id): AxumPath<i64>,
    body: Option<Json<OrganizeRequest>>,
) -> ApiResult<Json<Value>> {
    let req = body.map(|b| b.0).unwrap_or_default();
    Ok(Json(move_track_file(&app, id, &req).await?))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchOrganizeRequest {
    #[serde(default)]
    pub track_ids: Vec<i64>,
    pub template: Option<String>,
    pub target_folder: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    pub prune_empty_dirs: Option<bool>,
}

pub async fn batch_organize_handler(
    State(app): State<AppState>,
    Json(b): Json<BatchOrganizeRequest>,
) -> ApiResult<Json<Value>> {
    if b.track_ids.is_empty() {
        return Err(ApiError::bad_request("Provide at least one trackId"));
    }
    let writable = app.storage.is_writable(&app).await;
    if !b.dry_run && !writable {
        return Err(ApiError::conflict(
            "Music library is mounted read-only; cannot move or rename files",
        ));
    }

    let mut items = Vec::with_capacity(b.track_ids.len());
    let mut moved_count = 0usize;
    let mut unchanged_count = 0usize;
    let mut collision_count = 0usize;
    let mut error_count = 0usize;
    let mut planned_targets: HashSet<String> = HashSet::new();

    for track_id in &b.track_ids {
        let req = OrganizeRequest {
            template: b.template.clone(),
            target_folder: b.target_folder.clone(),
            file_name: None,
            prune_empty_dirs: b.prune_empty_dirs,
        };
        if b.dry_run {
            match preview_organize(&app, *track_id, &req).await {
                Ok(mut p) => {
                    if !p.unchanged && !planned_targets.insert(p.to_rel_path.clone()) {
                        p.collision = true;
                    }
                    if p.collision {
                        collision_count += 1;
                    } else if p.unchanged {
                        unchanged_count += 1;
                    }
                    items.push(json!({
                        "trackId": p.track_id,
                        "fromRelPath": p.from_rel_path,
                        "toRelPath": p.to_rel_path,
                        "unchanged": p.unchanged,
                        "collision": p.collision,
                        "moved": false,
                        "sidecars": p.sidecars,
                        "error": Value::Null,
                    }));
                }
                Err(e) => {
                    error_count += 1;
                    items.push(json!({
                        "trackId": track_id,
                        "moved": false,
                        "collision": false,
                        "unchanged": false,
                        "error": e.message,
                    }));
                }
            }
        } else {
            match move_track_file(&app, *track_id, &req).await {
                Ok(v) => {
                    let moved = v["moved"].as_bool().unwrap_or(false);
                    if moved {
                        moved_count += 1;
                    } else {
                        unchanged_count += 1;
                    }
                    items.push(json!({
                        "trackId": track_id,
                        "fromRelPath": v["fromRelPath"],
                        "toRelPath": v["toRelPath"],
                        "unchanged": !moved,
                        "collision": false,
                        "moved": moved,
                        "sidecarsMoved": v["sidecarsMoved"],
                        "error": Value::Null,
                    }));
                }
                Err(e) => {
                    if e.status == axum::http::StatusCode::CONFLICT {
                        collision_count += 1;
                    } else {
                        error_count += 1;
                    }
                    items.push(json!({
                        "trackId": track_id,
                        "moved": false,
                        "collision": e.status == axum::http::StatusCode::CONFLICT,
                        "unchanged": false,
                        "error": e.message,
                    }));
                }
            }
        }
    }

    Ok(Json(json!({
        "dryRun": b.dry_run,
        "writable": writable,
        "items": items,
        "movedCount": moved_count,
        "unchangedCount": unchanged_count,
        "collisionCount": collision_count,
        "errorCount": error_count,
    })))
}
