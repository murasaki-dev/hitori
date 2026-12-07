use crate::{
    db::now_secs,
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};

fn summary(conn: &Connection, id: i64) -> ApiResult<Value> {
    let (name, description, cover, created, updated): (String, String, Option<String>, i64, i64) = conn
        .query_row(
            "SELECT name, description, cover_url, created_at, updated_at FROM playlists WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Playlist not found"),
            o => o.into(),
        })?;
    let (count, dur): (i64, f64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(t.duration_secs),0) FROM playlist_tracks p JOIN tracks t ON t.id=p.track_id WHERE p.playlist_id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let previews: Vec<String> = conn
        .prepare(
            "SELECT DISTINCT a.sha256, a.ext, MIN(p.position) AS pos FROM playlist_tracks p
             JOIN tracks t ON t.id = p.track_id JOIN artworks a ON a.id = t.artwork_id
             WHERE p.playlist_id = ?1 GROUP BY a.id ORDER BY pos LIMIT 4",
        )?
        .query_map([id], |r| Ok(format!("/artwork/{}.{}", r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(json!({
        "previewArtworks": previews,
        "id": id, "name": name, "description": description, "coverUrl": cover,
        "trackCount": count, "durationSecs": dur, "createdAt": created, "updatedAt": updated,
    }))
}

pub fn detail(conn: &Connection, id: i64) -> ApiResult<Value> {
    let mut v = summary(conn, id)?;
    let mut stmt = conn.prepare(&format!(
        "SELECT p.id, p.position, p.added_at, {} \
         FROM playlist_tracks p JOIN tracks t ON t.id = p.track_id LEFT JOIN artworks a ON a.id = t.artwork_id \
         WHERE p.playlist_id = ?1 ORDER BY p.position, p.id",
        crate::models::TRACK_COLUMNS
    ))?;
    let entries = stmt
        .query_map([id], |r| {
            let track = crate::models::track_from_row_at(r, 3)?;
            Ok(json!({
                "entryId": r.get::<_, i64>(0)?,
                "position": r.get::<_, i64>(1)?,
                "addedAt": r.get::<_, i64>(2)?,
                "track": track,
            }))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    v["tracks"] = json!(entries);
    Ok(v)
}

fn validate_name(name: &str) -> ApiResult<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 200 {
        return Err(ApiError::bad_request("Playlist name must be 1-200 characters"));
    }
    Ok(n.to_string())
}

pub fn append_tracks(conn: &Connection, playlist_id: i64, track_ids: &[i64]) -> ApiResult<()> {
    let mut pos: i64 = conn.query_row(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM playlist_tracks WHERE playlist_id=?1",
        [playlist_id],
        |r| r.get(0),
    )?;
    for tid in track_ids {
        if !crate::models::track_exists(conn, *tid)? {
            return Err(ApiError::bad_request(format!("Track {tid} does not exist")));
        }
        conn.execute(
            "INSERT INTO playlist_tracks(playlist_id, track_id, position, added_at) VALUES (?1,?2,?3,?4)",
            params![playlist_id, tid, pos, now_secs()],
        )?;
        pos += 1;
    }
    conn.execute("UPDATE playlists SET updated_at=?1 WHERE id=?2", params![now_secs(), playlist_id])?;
    Ok(())
}

pub async fn list(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM playlists ORDER BY name COLLATE NOCASE")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let list = ids.into_iter().map(|id| summary(&conn, id)).collect::<ApiResult<Vec<_>>>()?;
    Ok(Json(json!({ "playlists": list })))
}

#[derive(Deserialize)]
pub struct CreateBody {
    name: String,
    description: Option<String>,
    #[serde(rename = "coverUrl")]
    cover_url: Option<String>,
    #[serde(rename = "trackIds", default)]
    track_ids: Vec<i64>,
}

pub async fn create(
    State(app): State<AppState>,
    Json(b): Json<CreateBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = validate_name(&b.name)?;
    let mut conn = app.db.lock().unwrap();
    let tx = conn.transaction()?;
    let now = now_secs();
    tx.execute(
        "INSERT INTO playlists(name, description, cover_url, created_at, updated_at) VALUES (?1,?2,?3,?4,?4)",
        params![name, b.description.unwrap_or_default(), b.cover_url.filter(|c| !c.is_empty()), now],
    )?;
    let id = tx.last_insert_rowid();
    append_tracks(&tx, id, &b.track_ids)?;
    tx.commit()?;
    Ok((StatusCode::CREATED, Json(detail(&conn, id)?)))
}

pub async fn get(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    Ok(Json(detail(&conn, id)?))
}

#[derive(Deserialize)]
pub struct PatchBody {
    name: Option<String>,
    description: Option<String>,
    #[serde(rename = "coverUrl")]
    cover_url: Option<Option<String>>,
}

pub async fn patch(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<PatchBody>,
) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    summary(&conn, id)?;
    if let Some(n) = &b.name {
        conn.execute("UPDATE playlists SET name=?1 WHERE id=?2", params![validate_name(n)?, id])?;
    }
    if let Some(d) = &b.description {
        conn.execute("UPDATE playlists SET description=?1 WHERE id=?2", params![d, id])?;
    }
    if let Some(c) = &b.cover_url {
        let c = c.clone().filter(|s| !s.is_empty());
        conn.execute("UPDATE playlists SET cover_url=?1 WHERE id=?2", params![c, id])?;
    }
    conn.execute("UPDATE playlists SET updated_at=?1 WHERE id=?2", params![now_secs(), id])?;
    Ok(Json(detail(&conn, id)?))
}

pub async fn delete(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let n = conn.execute("DELETE FROM playlists WHERE id=?1", [id])?;
    if n == 0 {
        return Err(ApiError::not_found("Playlist not found"));
    }
    Ok(Json(json!({ "deleted": true, "id": id })))
}

#[derive(Deserialize)]
pub struct AddBody {
    #[serde(rename = "trackIds", default)]
    track_ids: Vec<i64>,
    #[serde(rename = "trackId")]
    track_id: Option<i64>,
}

pub async fn add_tracks(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<AddBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let mut ids = b.track_ids;
    ids.extend(b.track_id);
    if ids.is_empty() {
        return Err(ApiError::bad_request("Provide trackId or trackIds"));
    }
    let mut conn = app.db.lock().unwrap();
    summary(&conn, id)?;
    let tx = conn.transaction()?;
    append_tracks(&tx, id, &ids)?;
    tx.commit()?;
    Ok((StatusCode::CREATED, Json(detail(&conn, id)?)))
}

pub async fn remove_entry(
    State(app): State<AppState>,
    Path((id, entry)): Path<(i64, i64)>,
) -> ApiResult<Json<Value>> {
    let mut conn = app.db.lock().unwrap();
    let tx = conn.transaction()?;
    let n = tx.execute("DELETE FROM playlist_tracks WHERE id=?1 AND playlist_id=?2", params![entry, id])?;
    if n == 0 {
        return Err(ApiError::not_found("Playlist entry not found"));
    }
    renumber(&tx, id)?;
    tx.execute("UPDATE playlists SET updated_at=?1 WHERE id=?2", params![now_secs(), id])?;
    tx.commit()?;
    Ok(Json(detail(&conn, id)?))
}

fn renumber(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM playlist_tracks WHERE playlist_id=?1 ORDER BY position, id")?
        .query_map([id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for (pos, eid) in ids.iter().enumerate() {
        conn.execute("UPDATE playlist_tracks SET position=?1 WHERE id=?2", params![pos as i64, eid])?;
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct ReorderBody {
    #[serde(rename = "entryIds")]
    entry_ids: Vec<i64>,
}

pub fn reorder_entries(conn: &Connection, id: i64, entry_ids: &[i64]) -> ApiResult<()> {
    let mut current: Vec<i64> = conn
        .prepare("SELECT id FROM playlist_tracks WHERE playlist_id=?1")?
        .query_map([id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut wanted = entry_ids.to_vec();
    current.sort_unstable();
    wanted.sort_unstable();
    if current != wanted {
        return Err(ApiError::bad_request("entryIds must contain every playlist entry exactly once"));
    }
    for (pos, eid) in entry_ids.iter().enumerate() {
        conn.execute("UPDATE playlist_tracks SET position=?1 WHERE id=?2", params![pos as i64, eid])?;
    }
    conn.execute("UPDATE playlists SET updated_at=?1 WHERE id=?2", params![now_secs(), id])?;
    Ok(())
}

pub async fn reorder(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<ReorderBody>,
) -> ApiResult<Json<Value>> {
    let mut conn = app.db.lock().unwrap();
    summary(&conn, id)?;
    let tx = conn.transaction()?;
    reorder_entries(&tx, id, &b.entry_ids)?;
    tx.commit()?;
    Ok(Json(detail(&conn, id)?))
}

struct TrackPlaylistRow {
    id: i64,
    name: String,
    track_count: i64,
    entry_ids: Vec<i64>,
}

pub async fn track_playlists(
    State(app): State<AppState>,
    Path(track_id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    if !crate::models::track_exists(&conn, track_id)? {
        return Err(ApiError::not_found("Track not found"));
    }
    let mut stmt = conn.prepare(
        "SELECT p.id, p.name, pt.id,
                (SELECT COUNT(*) FROM playlist_tracks pt2 WHERE pt2.playlist_id = p.id) AS track_count
         FROM playlists p
         JOIN playlist_tracks pt ON pt.playlist_id = p.id
         WHERE pt.track_id = ?1
         ORDER BY p.name COLLATE NOCASE, p.id, pt.position, pt.id",
    )?;
    let rows = stmt.query_map([track_id], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })?;
    let mut grouped: Vec<TrackPlaylistRow> = Vec::new();
    for row in rows {
        let (pid, name, entry_id, track_count) = row?;
        if let Some(last) = grouped.last_mut().filter(|g| g.id == pid) {
            last.entry_ids.push(entry_id);
        } else {
            grouped.push(TrackPlaylistRow {
                id: pid,
                name,
                track_count,
                entry_ids: vec![entry_id],
            });
        }
    }
    let playlists: Vec<Value> = grouped
        .into_iter()
        .map(|g| {
            json!({
                "id": g.id,
                "name": g.name,
                "trackCount": g.track_count,
                "entryIds": g.entry_ids,
            })
        })
        .collect();
    Ok(Json(json!({ "trackId": track_id, "playlists": playlists })))
}

const SAVED_FOR_LATER_NAME: &str = "Saved for Later";
const SAVED_FOR_LATER_DESC: &str = "Tracks saved for manual review later.";

/// Toggle (or add) a track in the special "Saved for Later" review playlist, creating it on first use.
pub async fn save_for_later(
    State(app): State<AppState>,
    Path(track_id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    if !crate::models::track_exists(&conn, track_id)? {
        return Err(ApiError::not_found("Track not found"));
    }
    let existing_id: Option<i64> = conn
        .query_row(
            "SELECT id FROM playlists WHERE LOWER(name) = LOWER(?1) ORDER BY id LIMIT 1",
            [SAVED_FOR_LATER_NAME],
            |r| r.get(0),
        )
        .ok();
    let playlist_id = match existing_id {
        Some(id) => id,
        None => {
            let now = now_secs();
            conn.execute(
                "INSERT INTO playlists(name, description, cover_url, created_at, updated_at) VALUES (?1, ?2, NULL, ?3, ?4)",
                params![SAVED_FOR_LATER_NAME, SAVED_FOR_LATER_DESC, now, now],
            )?;
            conn.last_insert_rowid()
        }
    };

    let existing_entries: Vec<i64> = conn
        .prepare("SELECT id FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2")?
        .query_map(params![playlist_id, track_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;

    let saved = if existing_entries.is_empty() {
        append_tracks(&conn, playlist_id, &[track_id])?;
        true
    } else {
        conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
            params![playlist_id, track_id],
        )?;
        conn.execute(
            "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
            params![now_secs(), playlist_id],
        )?;
        false
    };

    Ok(Json(json!({
        "trackId": track_id,
        "playlistId": playlist_id,
        "playlistName": SAVED_FOR_LATER_NAME,
        "saved": saved,
    })))
}

