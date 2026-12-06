use rusqlite::{functions::FunctionFlags, params, Connection, OptionalExtension};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

pub type Db = Arc<Mutex<Connection>>;

pub const SCHEMA_VERSION: i64 = 8;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS artworks (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    sha256     TEXT NOT NULL UNIQUE,
    ext        TEXT NOT NULL,
    mime       TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS tracks (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    path               TEXT NOT NULL UNIQUE,
    title              TEXT NOT NULL,
    artist             TEXT NOT NULL,
    album_artist       TEXT NOT NULL,
    album              TEXT NOT NULL,
    track_no           INTEGER,
    disc_no            INTEGER,
    year               INTEGER,
    release_date       TEXT,
    genre              TEXT,
    duration_secs      REAL NOT NULL DEFAULT 0,
    bitrate            INTEGER,
    sample_rate        INTEGER,
    format             TEXT NOT NULL,
    size_bytes         INTEGER NOT NULL,
    mtime_secs         INTEGER NOT NULL,
    artwork_id         INTEGER REFERENCES artworks(id) ON DELETE SET NULL,
    artwork_source     TEXT,
    artwork_checked_at INTEGER,
    lyrics_synced      TEXT,
    lyrics_plain       TEXT,
    lyrics_source      TEXT,
    lyrics_checked_at  INTEGER,
    mbid               TEXT,
    provider_source    TEXT,
    metadata_locked    INTEGER NOT NULL DEFAULT 0,
    recognition_status TEXT NOT NULL DEFAULT 'unmatched',
    play_count         INTEGER NOT NULL DEFAULT 0,
    last_played_at     INTEGER,
    added_at           INTEGER NOT NULL,
    search_romaji      TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_tracks_album ON tracks(album_artist, album);
CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks(artist);
CREATE TABLE IF NOT EXISTS track_tags (
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    tag      TEXT NOT NULL COLLATE NOCASE,
    PRIMARY KEY (track_id, tag)
);
CREATE INDEX IF NOT EXISTS idx_track_tags_tag ON track_tags(tag COLLATE NOCASE);
CREATE TABLE IF NOT EXISTS playlists (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    name        TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    cover_url   TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS playlist_tracks (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track_id    INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position    INTEGER NOT NULL,
    added_at    INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_playlist_tracks_pl ON playlist_tracks(playlist_id, position);
CREATE TABLE IF NOT EXISTS play_events (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    track_id      INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    user_id       TEXT,
    played_at     INTEGER NOT NULL,
    hour_of_day   INTEGER NOT NULL CHECK (hour_of_day BETWEEN 0 AND 23),
    day_of_week   INTEGER NOT NULL CHECK (day_of_week BETWEEN 0 AND 6),
    source        TEXT NOT NULL DEFAULT 'web',
    listened_secs REAL NOT NULL DEFAULT 0,
    completed     INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_play_events_time ON play_events(played_at);
CREATE INDEX IF NOT EXISTS idx_play_events_track ON play_events(track_id);
CREATE TABLE IF NOT EXISTS devices (
    id           TEXT PRIMARY KEY,
    name         TEXT NOT NULL,
    kind         TEXT NOT NULL,
    capabilities TEXT NOT NULL DEFAULT '[]',
    state        TEXT NOT NULL DEFAULT '{}',
    registered_at INTEGER NOT NULL,
    last_seen    INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS device_commands (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    device_id  TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    command    TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS download_jobs (
    id               TEXT PRIMARY KEY,
    source           TEXT NOT NULL,
    downloader       TEXT NOT NULL,
    source_url       TEXT NOT NULL,
    source_title     TEXT NOT NULL,
    source_artist    TEXT NOT NULL DEFAULT '',
    source_album     TEXT,
    thumbnail_url    TEXT,
    audio_format     TEXT NOT NULL DEFAULT 'mp3',
    status           TEXT NOT NULL,
    stage_message    TEXT NOT NULL DEFAULT '',
    track_id         INTEGER REFERENCES tracks(id) ON DELETE SET NULL,
    file_rel_path    TEXT,
    extracted_meta   TEXT,
    match_status     TEXT,
    match_score      REAL,
    match_provider   TEXT,
    error            TEXT,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_download_jobs_created ON download_jobs(created_at DESC);
CREATE TABLE IF NOT EXISTS radio_stations (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    name           TEXT NOT NULL,
    url            TEXT NOT NULL UNIQUE,
    genre          TEXT,
    logo_url       TEXT,
    created_at     INTEGER NOT NULL,
    last_played_at INTEGER,
    play_count     INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS saved_rooms (
    id                    TEXT PRIMARY KEY NOT NULL,
    name                  TEXT NOT NULL,
    background_artwork_id INTEGER REFERENCES artworks(id) ON DELETE SET NULL,
    created_at            INTEGER NOT NULL,
    updated_at            INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS automatic_playlists (
    id           TEXT PRIMARY KEY NOT NULL,
    kind         TEXT NOT NULL,
    title        TEXT NOT NULL,
    subtitle     TEXT NOT NULL DEFAULT '',
    reason       TEXT NOT NULL DEFAULT '',
    source       TEXT NOT NULL DEFAULT 'local',
    position     INTEGER NOT NULL DEFAULT 0,
    generated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS automatic_playlist_tracks (
    playlist_id  TEXT NOT NULL REFERENCES automatic_playlists(id) ON DELETE CASCADE,
    track_id     INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position     INTEGER NOT NULL,
    score        REAL NOT NULL DEFAULT 0,
    PRIMARY KEY (playlist_id, track_id)
);
CREATE INDEX IF NOT EXISTS idx_auto_pl_tracks_order ON automatic_playlist_tracks(playlist_id, position);
CREATE TABLE IF NOT EXISTS track_audio_features (
    track_id    INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    moods       TEXT NOT NULL DEFAULT '[]',
    analyzed_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS lyrics_translations (
    track_id    INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    source_hash TEXT NOT NULL,
    target_lang TEXT NOT NULL,
    text        TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (track_id, source_hash, target_lang)
);
"#;

fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        "track_search_contains",
        3,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let field = ctx.get_raw(0).as_str_or_null().map_err(rusqlite::Error::from)?;
            let lower = ctx.get_raw(1).as_str().map_err(rusqlite::Error::from)?;
            let compact = ctx.get_raw(2).as_str().map_err(rusqlite::Error::from)?;
            Ok(field.is_some_and(|field| crate::library::search_contains(field, lower, compact)))
        },
    )?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
}

pub fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)?;
    let existing_cols: std::collections::HashSet<String> = conn
        .prepare("PRAGMA table_info(tracks)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<Result<_, _>>()?;
    for (col, def) in [
        ("release_date", "TEXT"),
        ("mbid", "TEXT"),
        ("provider_source", "TEXT"),
        ("metadata_locked", "INTEGER NOT NULL DEFAULT 0"),
        ("recognition_status", "TEXT NOT NULL DEFAULT 'unmatched'"),
        ("search_romaji", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if !existing_cols.contains(col) {
            conn.execute(&format!("ALTER TABLE tracks ADD COLUMN {col} {def}"), [])?;
        }
    }
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

/// Source URLs backed by completed downloads with a live library link.
pub fn linked_download_sources(
    conn: &Connection,
    source: &str,
) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT j.source_url, t.id
         FROM download_jobs j
         JOIN tracks t ON t.id = j.track_id
         WHERE j.source = ?1 AND j.status = 'completed'
         ORDER BY t.id",
    )?;
    let rows = stmt.query_map([source], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}

pub fn open(path: &Path) -> anyhow::Result<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(path)?;
    configure(&conn)?;
    migrate(&conn)?;
    Ok(conn)
}

pub fn open_memory() -> anyhow::Result<Connection> {
    let conn = Connection::open_in_memory()?;
    configure(&conn)?;
    migrate(&conn)?;
    Ok(conn)
}

pub fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn get_setting(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
}

pub fn set_setting(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Boolean setting with a default (stored as "true"/"false").
pub fn get_bool(conn: &Connection, key: &str, default: bool) -> bool {
    match get_setting(conn, key).as_deref() {
        Some("true") => true,
        Some("false") => false,
        _ => default,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRoom {
    pub id: String,
    pub name: String,
    pub background_artwork_id: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

fn read_saved_room(row: &rusqlite::Row<'_>) -> rusqlite::Result<SavedRoom> {
    Ok(SavedRoom {
        id: row.get(0)?,
        name: row.get(1)?,
        background_artwork_id: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
    })
}

/// Create a room with a generated UUID and Unix timestamps in seconds.
pub fn create_saved_room(
    conn: &Connection,
    name: &str,
    background_artwork_id: Option<i64>,
) -> rusqlite::Result<SavedRoom> {
    let id = uuid::Uuid::new_v4().to_string();
    conn.query_row(
        "INSERT INTO saved_rooms (id, name, background_artwork_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)
         RETURNING id, name, background_artwork_id, created_at, updated_at",
        params![id, name, background_artwork_id, now_secs()],
        read_saved_room,
    )
}

pub fn list_saved_rooms(conn: &Connection) -> rusqlite::Result<Vec<SavedRoom>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, background_artwork_id, created_at, updated_at
         FROM saved_rooms ORDER BY created_at, id",
    )?;
    let rows = stmt.query_map([], read_saved_room)?;
    rows.collect()
}

pub fn get_saved_room(conn: &Connection, id: &str) -> rusqlite::Result<Option<SavedRoom>> {
    conn.query_row(
        "SELECT id, name, background_artwork_id, created_at, updated_at
         FROM saved_rooms WHERE id = ?1",
        [id],
        read_saved_room,
    )
    .optional()
}

/// Replace the name and artwork. Passing None clears the artwork.
pub fn update_saved_room(
    conn: &Connection,
    id: &str,
    name: &str,
    background_artwork_id: Option<i64>,
) -> rusqlite::Result<Option<SavedRoom>> {
    conn.query_row(
        "UPDATE saved_rooms SET name = ?2, background_artwork_id = ?3, updated_at = ?4
         WHERE id = ?1
         RETURNING id, name, background_artwork_id, created_at, updated_at",
        params![id, name, background_artwork_id, now_secs()],
        read_saved_room,
    )
    .optional()
}

pub fn delete_saved_room(conn: &Connection, id: &str) -> rusqlite::Result<bool> {
    Ok(conn.execute("DELETE FROM saved_rooms WHERE id = ?1", [id])? != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_v6_and_preserves_existing_data() -> anyhow::Result<()> {
        let conn = Connection::open_in_memory()?;
        configure(&conn)?;
        let (v6_schema, _) = SCHEMA.split_once("CREATE TABLE IF NOT EXISTS saved_rooms").unwrap();
        conn.execute_batch(v6_schema)?;
        conn.pragma_update(None, "user_version", 6)?;
        set_setting(&conn, "test_setting", "existing")?;

        migrate(&conn)?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(get_setting(&conn, "test_setting").as_deref(), Some("existing"));
        let room = create_saved_room(&conn, "Saved after migration", None)?;
        migrate(&conn)?;
        assert_eq!(get_saved_room(&conn, &room.id)?, Some(room));
        Ok(())
    }

    #[test]
    fn saved_room_crud_and_artwork_reference() -> anyhow::Result<()> {
        let conn = open_memory()?;
        conn.execute(
            "INSERT INTO artworks (sha256, ext, mime, created_at)
             VALUES ('test-hash', 'png', 'image/png', 1)",
            [],
        )?;
        let artwork_id = conn.last_insert_rowid();

        let room = create_saved_room(&conn, "Listener's room", Some(artwork_id))?;
        let other = create_saved_room(&conn, "Second room", None)?;
        assert!(uuid::Uuid::parse_str(&room.id).is_ok());
        assert_eq!(room.created_at, room.updated_at);
        assert_eq!(room.background_artwork_id, Some(artwork_id));
        assert_eq!(get_saved_room(&conn, &room.id)?.as_ref(), Some(&room));
        let mut expected = vec![room.clone(), other.clone()];
        expected.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        assert_eq!(list_saved_rooms(&conn)?, expected);

        conn.execute("UPDATE saved_rooms SET updated_at = 0 WHERE id = ?1", [&room.id])?;
        let updated = update_saved_room(&conn, &room.id, "Renamed", None)?.unwrap();
        assert_eq!(updated.id, room.id);
        assert_eq!(updated.name, "Renamed");
        assert_eq!(updated.background_artwork_id, None);
        assert_eq!(updated.created_at, room.created_at);
        assert!(updated.updated_at > 0);
        assert!(update_saved_room(&conn, &room.id, "Invalid", Some(artwork_id + 1)).is_err());
        assert_eq!(get_saved_room(&conn, &room.id)?, Some(updated));

        update_saved_room(&conn, &room.id, "Renamed", Some(artwork_id))?;
        conn.execute("DELETE FROM artworks WHERE id = ?1", [artwork_id])?;
        assert_eq!(get_saved_room(&conn, &room.id)?.unwrap().background_artwork_id, None);

        assert!(delete_saved_room(&conn, &room.id)?);
        assert!(!delete_saved_room(&conn, &room.id)?);
        assert_eq!(get_saved_room(&conn, &room.id)?, None);
        assert_eq!(update_saved_room(&conn, &room.id, "Missing", None)?, None);
        assert_eq!(list_saved_rooms(&conn)?, vec![other]);
        Ok(())
    }
}
