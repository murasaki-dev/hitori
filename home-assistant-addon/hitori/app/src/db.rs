use rusqlite::{params, Connection, OptionalExtension};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

pub type Db = Arc<Mutex<Connection>>;

pub const SCHEMA_VERSION: i64 = 6;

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
"#;

fn configure(conn: &Connection) -> rusqlite::Result<()> {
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
