use crate::error::{ApiError, ApiResult};
use rusqlite::{params, Connection, Row};
use serde_json::{json, Value};

macro_rules! track_columns {
    () => {
        "t.id, t.title, t.artist, t.album_artist, t.album, t.track_no, t.disc_no, \
         t.year, t.genre, t.duration_secs, t.bitrate, t.sample_rate, t.format, t.size_bytes, \
         a.sha256, a.ext, t.lyrics_source, (t.lyrics_synced IS NOT NULL OR t.lyrics_plain IS NOT NULL), \
         t.play_count, t.last_played_at, t.added_at, t.path, \
         t.release_date, t.mbid, t.provider_source, t.metadata_locked, t.recognition_status, t.artwork_source, \
         (SELECT json_group_array(tag) FROM (SELECT tag FROM track_tags WHERE track_id = t.id ORDER BY tag COLLATE NOCASE))"
    };
}

pub const TRACK_COLUMNS: &str = track_columns!();

pub const TRACK_SELECT: &str = concat!(
    "SELECT ",
    track_columns!(),
    " FROM tracks t LEFT JOIN artworks a ON a.id = t.artwork_id"
);

pub fn artwork_url(sha: Option<String>, ext: Option<String>) -> Option<String> {
    match (sha, ext) {
        (Some(s), Some(e)) => Some(format!("/artwork/{s}.{e}")),
        _ => None,
    }
}

pub fn folder_of(path: &str) -> String {
    path.rsplit_once('/').map(|(f, _)| f.to_string()).unwrap_or_default()
}

pub fn track_from_row_at(r: &Row, off: usize) -> rusqlite::Result<Value> {
    let id: i64 = r.get(off)?;
    let format: String = r.get(off + 12)?;
    let art = artwork_url(r.get(off + 14)?, r.get(off + 15)?);
    let rel: String = r.get(off + 21)?;
    let locked: i64 = r.get(off + 25)?;
    let tags: Vec<String> = r
        .get::<_, Option<String>>(off + 28)?
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default();
    Ok(json!({
        "id": id,
        "title": r.get::<_, String>(off + 1)?,
        "artist": r.get::<_, String>(off + 2)?,
        "albumArtist": r.get::<_, String>(off + 3)?,
        "album": r.get::<_, String>(off + 4)?,
        "trackNo": r.get::<_, Option<i64>>(off + 5)?,
        "discNo": r.get::<_, Option<i64>>(off + 6)?,
        "year": r.get::<_, Option<i64>>(off + 7)?,
        "genre": r.get::<_, Option<String>>(off + 8)?,
        "durationSecs": r.get::<_, f64>(off + 9)?,
        "bitrate": r.get::<_, Option<i64>>(off + 10)?,
        "sampleRate": r.get::<_, Option<i64>>(off + 11)?,
        "format": format,
        "sizeBytes": r.get::<_, i64>(off + 13)?,
        "artworkUrl": art,
        "artworkSource": r.get::<_, Option<String>>(off + 27)?,
        "lyricsSource": r.get::<_, Option<String>>(off + 16)?,
        "hasLyrics": r.get::<_, bool>(off + 17)?,
        "playCount": r.get::<_, i64>(off + 18)?,
        "lastPlayedAt": r.get::<_, Option<i64>>(off + 19)?,
        "addedAt": r.get::<_, i64>(off + 20)?,
        "relPath": rel,
        "folder": folder_of(&rel),
        "streamUrl": format!("/api/tracks/{id}/stream"),
        "browserNative": crate::stream::browser_native(&format),
        "releaseDate": r.get::<_, Option<String>>(off + 22)?,
        "mbid": r.get::<_, Option<String>>(off + 23)?,
        "providerSource": r.get::<_, Option<String>>(off + 24)?,
        "metadataLocked": locked != 0,
        "recognitionStatus": r.get::<_, String>(off + 26)?,
        "tags": tags,
    }))
}

pub fn track_from_row(r: &Row) -> rusqlite::Result<Value> {
    track_from_row_at(r, 0)
}

pub fn get_track(conn: &Connection, id: i64) -> ApiResult<Value> {
    conn.query_row(&format!("{TRACK_SELECT} WHERE t.id = ?1"), params![id], track_from_row)
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Track not found"),
            other => other.into(),
        })
}

pub fn track_exists(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM tracks WHERE id = ?1)", params![id], |r| r.get(0))
}
