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
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const MAX_IMPORT_ENTRIES: usize = 200;
const MAX_PLAYLIST_BYTES: usize = 512 * 1024;
const PLAYLIST_TIMEOUT: Duration = Duration::from_secs(10);
const ICY_TIMEOUT: Duration = Duration::from_secs(8);
const ICY_MAX_READ: usize = 4 * 1024 * 1024;
const METADATA_TTL: Duration = Duration::from_secs(15);
const METADATA_CACHE_MAX: usize = 128;

const STATION_COLUMNS: &str = "id, name, url, genre, logo_url, created_at, last_played_at, play_count";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Station {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub genre: Option<String>,
    pub logo_url: Option<String>,
    pub created_at: i64,
    pub last_played_at: Option<i64>,
    pub play_count: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StationMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub stream_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamEntry {
    pub name: Option<String>,
    pub url: String,
}

#[derive(Serialize)]
pub struct StationList {
    pub stations: Vec<Station>,
}

#[derive(Serialize)]
pub struct ImportResponse {
    pub stations: Vec<Station>,
    pub imported: usize,
    pub skipped: usize,
}

#[derive(Deserialize)]
pub struct CreateBody {
    url: String,
    name: Option<String>,
    genre: Option<String>,
    #[serde(rename = "logoUrl")]
    logo_url: Option<String>,
}

#[derive(Deserialize)]
pub struct ImportBody {
    url: String,
}

#[derive(Deserialize)]
pub struct PatchBody {
    name: Option<String>,
    genre: Option<Option<String>>,
    #[serde(rename = "logoUrl")]
    logo_url: Option<Option<String>>,
}

fn map_station(r: &rusqlite::Row<'_>) -> rusqlite::Result<Station> {
    Ok(Station {
        id: r.get(0)?,
        name: r.get(1)?,
        url: r.get(2)?,
        genre: r.get(3)?,
        logo_url: r.get(4)?,
        created_at: r.get(5)?,
        last_played_at: r.get(6)?,
        play_count: r.get(7)?,
    })
}

fn get_station(conn: &Connection, id: i64) -> ApiResult<Station> {
    conn.query_row(
        &format!("SELECT {STATION_COLUMNS} FROM radio_stations WHERE id=?1"),
        [id],
        map_station,
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Station not found"),
        other => other.into(),
    })
}

fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn validate_url(raw: &str) -> ApiResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("Station URL is required"));
    }
    let url = reqwest::Url::parse(trimmed).map_err(|_| ApiError::bad_request("Invalid station URL"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(ApiError::bad_request("Station URL must be a valid http(s) URL"));
    }
    Ok(url.to_string())
}

fn validate_station_name(raw: &str) -> ApiResult<String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(ApiError::bad_request("Station name must be 1-200 characters"));
    }
    Ok(name.to_string())
}

fn clean_optional(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(&s, 500))
}

fn clean_entry_name(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| truncate_chars(&s, 200))
}

fn name_from_url(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str().map(|h| {
                let h = h.trim_start_matches("www.");
                if h.is_empty() { url.to_string() } else { truncate_chars(h, 200) }
            })
        })
        .unwrap_or_else(|| truncate_chars(url, 200))
}

/// Resolve a (possibly relative) stream reference against the playlist URL.
/// Returns `None` unless the result is a valid http(s) URL.
pub fn resolve_stream_url(base: &str, reference: &str) -> Option<String> {
    let reference = reference.trim();
    if reference.is_empty() {
        return None;
    }
    let parsed = match reqwest::Url::parse(reference) {
        Ok(url) => url,
        Err(_) => reqwest::Url::parse(base).ok()?.join(reference).ok()?,
    };
    if matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some() {
        Some(parsed.to_string())
    } else {
        None
    }
}

/// Parse an extended M3U/M3U8 playlist. URLs are returned unresolved.
pub fn parse_m3u(content: &str) -> Vec<StreamEntry> {
    let mut entries = Vec::new();
    let mut pending_name: Option<String> = None;
    for raw in content.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            pending_name = rest
                .split_once(',')
                .map(|(_, name)| name.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_string);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        entries.push(StreamEntry {
            name: pending_name.take(),
            url: line.to_string(),
        });
    }
    entries
}

/// Parse a PLS playlist (`FileN` / `TitleN` pairs, ordered by index).
pub fn parse_pls(content: &str) -> Vec<StreamEntry> {
    let mut files: BTreeMap<u32, String> = BTreeMap::new();
    let mut titles: HashMap<u32, String> = HashMap::new();
    for raw in content.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if let Some(index) = key.strip_prefix("file").and_then(|n| n.parse::<u32>().ok()) {
            files.insert(index, value.to_string());
        } else if let Some(index) = key.strip_prefix("title").and_then(|n| n.parse::<u32>().ok()) {
            titles.insert(index, value.to_string());
        }
    }
    files
        .into_iter()
        .map(|(index, url)| StreamEntry {
            name: titles.remove(&index).filter(|t| !t.trim().is_empty()),
            url,
        })
        .collect()
}

fn looks_like_m3u(content: &str) -> bool {
    content.lines().any(|raw| {
        let line = raw.trim().trim_start_matches('\u{feff}');
        line.eq_ignore_ascii_case("#EXTM3U")
            || line
                .get(.."#EXTINF:".len())
                .map(|p| p.eq_ignore_ascii_case("#EXTINF:"))
                .unwrap_or(false)
    })
}

fn looks_like_pls(content: &str) -> bool {
    content
        .lines()
        .any(|raw| raw.trim().trim_start_matches('\u{feff}').eq_ignore_ascii_case("[playlist]"))
}

fn parse_playlist(content: &str) -> Vec<StreamEntry> {
    if looks_like_pls(content) {
        return parse_pls(content);
    }
    if looks_like_m3u(content) {
        return parse_m3u(content);
    }
    let body = content.trim().trim_start_matches('\u{feff}');
    if !body.is_empty() && !body.contains('\n') && !body.contains('\r') {
        return vec![StreamEntry {
            name: None,
            url: body.to_string(),
        }];
    }
    let entries = parse_m3u(content);
    if entries.is_empty() {
        parse_pls(content)
    } else {
        entries
    }
}

/// Extract the `StreamTitle='...'` value from an ICY metadata block.
pub fn parse_icy_stream_title(raw: &str) -> Option<String> {
    let marker = "StreamTitle=";
    let start = raw.find(marker)? + marker.len();
    let rest = raw[start..].trim_start();
    let value = if let Some(rest) = rest.strip_prefix('\'') {
        &rest[..rest.find('\'')?]
    } else if let Some(rest) = rest.strip_prefix('"') {
        &rest[..rest.find('"')?]
    } else {
        let end = rest.find(';').unwrap_or(rest.len());
        rest[..end].trim()
    };
    let value = value.trim().trim_matches('\0').trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Split a `Artist - Title` stream title. Returns `(None, None)` when it is
/// not in that shape.
fn split_artist_title(stream_title: &str) -> (Option<String>, Option<String>) {
    if let Some((artist, title)) = stream_title.split_once(" - ") {
        let artist = artist.trim();
        let title = title.trim();
        if !artist.is_empty() && !title.is_empty() {
            return (Some(artist.to_string()), Some(title.to_string()));
        }
    }
    (None, None)
}

fn is_hls_url(url: &str) -> bool {
    reqwest::Url::parse(url)
        .map(|u| u.path().to_ascii_lowercase().contains(".m3u8"))
        .unwrap_or_else(|_| url.to_ascii_lowercase().contains(".m3u8"))
}

fn audio_content_type(content_type: &str) -> bool {
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    (ct.starts_with("audio/") || ct.starts_with("video/"))
        && !ct.contains("mpegurl")
        && !ct.contains("scpls")
        && !ct.contains("playlist")
}

enum FetchedPlaylist {
    /// The URL itself is the stream (audio body or a direct reference).
    Direct,
    Text(String),
}

async fn fetch_playlist(client: &reqwest::Client, url: &str) -> Result<FetchedPlaylist, ApiError> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, format!("Failed to fetch playlist: {e}")))?;
    let mut resp = resp
        .error_for_status()
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, format!("Playlist request failed: {e}")))?;
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if audio_content_type(content_type) {
        return Ok(FetchedPlaylist::Direct);
    }
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, format!("Failed to read playlist: {e}")))?
    {
        if buf.len() + chunk.len() > MAX_PLAYLIST_BYTES {
            let mut probe = String::from_utf8_lossy(&buf).into_owned();
            probe.push_str(&String::from_utf8_lossy(&chunk[..chunk.len().min(8192)]));
            let probe = probe.to_ascii_lowercase();
            let markers = probe.contains("#extm3u") || probe.contains("#extinf") || probe.contains("[playlist]");
            if !markers {
                return Ok(FetchedPlaylist::Direct);
            }
            return Err(ApiError::new(
                StatusCode::BAD_GATEWAY,
                "Playlist is too large (max 512 KB)",
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(FetchedPlaylist::Text(String::from_utf8_lossy(&buf).into_owned()))
}

async fn read_icy_stream_title(client: &reqwest::Client, url: &str) -> Option<String> {
    let resp = client
        .get(url)
        .header("Icy-MetaData", "1")
        .header(reqwest::header::USER_AGENT, "Hitori/0.1")
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let metaint: usize = resp
        .headers()
        .get("icy-metaint")?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    if metaint == 0 || metaint > ICY_MAX_READ {
        return None;
    }
    let mut resp = resp;
    let mut buf: Vec<u8> = Vec::with_capacity(metaint.min(64 * 1024) + 256);
    let mut metadata_len: Option<usize> = None;
    loop {
        if buf.len() > metaint {
            if metadata_len.is_none() {
                metadata_len = Some(buf[metaint] as usize * 16);
            }
            if let Some(len) = metadata_len {
                if len == 0 {
                    return None;
                }
                if buf.len() >= metaint + 1 + len {
                    let block = String::from_utf8_lossy(&buf[metaint + 1..metaint + 1 + len]);
                    return parse_icy_stream_title(&block);
                }
            }
        }
        if buf.len() > ICY_MAX_READ {
            return None;
        }
        let chunk = resp.chunk().await.ok()??;
        if chunk.is_empty() {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
}

fn metadata_cache() -> &'static Mutex<HashMap<i64, (Instant, StationMetadata)>> {
    static CACHE: OnceLock<Mutex<HashMap<i64, (Instant, StationMetadata)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_metadata(id: i64) -> Option<StationMetadata> {
    let cache = metadata_cache().lock().ok()?;
    cache
        .get(&id)
        .filter(|(at, _)| at.elapsed() < METADATA_TTL)
        .map(|(_, meta)| meta.clone())
}

fn store_metadata(id: i64, meta: &StationMetadata) {
    if let Ok(mut cache) = metadata_cache().lock() {
        if cache.len() >= METADATA_CACHE_MAX {
            cache.retain(|_, (at, _)| at.elapsed() < METADATA_TTL);
            if cache.len() >= METADATA_CACHE_MAX {
                cache.clear();
            }
        }
        cache.insert(id, (Instant::now(), meta.clone()));
    }
}

pub async fn list(State(app): State<AppState>) -> ApiResult<Json<StationList>> {
    let conn = app.db.lock().unwrap();
    let mut stmt = conn.prepare(&format!(
        "SELECT {STATION_COLUMNS} FROM radio_stations ORDER BY name COLLATE NOCASE, id"
    ))?;
    let stations = stmt
        .query_map([], map_station)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(StationList { stations }))
}

pub async fn create(
    State(app): State<AppState>,
    Json(body): Json<CreateBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let url = validate_url(&body.url)?;
    let name = match body.name {
        Some(name) => validate_station_name(&name)?,
        None => name_from_url(&url),
    };
    let genre = clean_optional(body.genre);
    let logo_url = clean_optional(body.logo_url);

    let conn = app.db.lock().unwrap();
    let duplicate: Option<i64> = conn
        .query_row("SELECT id FROM radio_stations WHERE url=?1", [&url], |r| r.get(0))
        .optional()?;
    if duplicate.is_some() {
        return Err(ApiError::conflict("Station already exists"));
    }
    conn.execute(
        "INSERT INTO radio_stations(name, url, genre, logo_url, created_at) VALUES (?1,?2,?3,?4,?5)",
        params![name, url, genre, logo_url, now_secs()],
    )?;
    let station = get_station(&conn, conn.last_insert_rowid())?;
    Ok((StatusCode::CREATED, Json(json!({ "station": station }))))
}

pub async fn import(
    State(app): State<AppState>,
    Json(body): Json<ImportBody>,
) -> ApiResult<Json<ImportResponse>> {
    let url = validate_url(&body.url)?;
    let fetched = tokio::time::timeout(PLAYLIST_TIMEOUT, fetch_playlist(&app.http, &url))
        .await
        .map_err(|_| ApiError::new(StatusCode::BAD_GATEWAY, "Timed out fetching playlist"))??;

    let entries = match fetched {
        FetchedPlaylist::Direct => vec![StreamEntry {
            name: None,
            url: url.clone(),
        }],
        FetchedPlaylist::Text(content) => parse_playlist(&content),
    };
    let candidates: Vec<(Option<String>, Option<String>)> = entries
        .into_iter()
        .map(|entry| (entry.name, resolve_stream_url(&url, &entry.url)))
        .collect();
    if candidates.is_empty() || candidates.iter().all(|(_, resolved)| resolved.is_none()) {
        return Err(ApiError::bad_request("No stream URLs found in playlist"));
    }

    let now = now_secs();
    let mut conn = app.db.lock().unwrap();
    let tx = conn.transaction()?;
    let mut seen: HashSet<String> = tx
        .prepare("SELECT url FROM radio_stations")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut stations = Vec::new();
    let mut skipped = 0usize;
    for (name, resolved) in candidates {
        let Some(stream_url) = resolved else {
            skipped += 1;
            continue;
        };
        if stations.len() >= MAX_IMPORT_ENTRIES || seen.contains(&stream_url) {
            skipped += 1;
            continue;
        }
        let name = clean_entry_name(name).unwrap_or_else(|| name_from_url(&stream_url));
        tx.execute(
            "INSERT INTO radio_stations(name, url, created_at) VALUES (?1,?2,?3)",
            params![&name, &stream_url, now],
        )?;
        seen.insert(stream_url.clone());
        stations.push(Station {
            id: tx.last_insert_rowid(),
            name,
            url: stream_url,
            genre: None,
            logo_url: None,
            created_at: now,
            last_played_at: None,
            play_count: 0,
        });
    }
    tx.commit()?;

    let imported = stations.len();
    Ok(Json(ImportResponse {
        stations,
        imported,
        skipped,
    }))
}

pub async fn patch(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<PatchBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let conn = app.db.lock().unwrap();
    get_station(&conn, id)?;
    if let Some(name) = body.name {
        let name = validate_station_name(&name)?;
        conn.execute("UPDATE radio_stations SET name=?1 WHERE id=?2", params![name, id])?;
    }
    if let Some(genre) = body.genre {
        conn.execute(
            "UPDATE radio_stations SET genre=?1 WHERE id=?2",
            params![clean_optional(genre), id],
        )?;
    }
    if let Some(logo_url) = body.logo_url {
        conn.execute(
            "UPDATE radio_stations SET logo_url=?1 WHERE id=?2",
            params![clean_optional(logo_url), id],
        )?;
    }
    let station = get_station(&conn, id)?;
    Ok(Json(json!({ "station": station })))
}

pub async fn delete(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<serde_json::Value>> {
    let conn = app.db.lock().unwrap();
    let removed = conn.execute("DELETE FROM radio_stations WHERE id=?1", [id])?;
    if removed == 0 {
        return Err(ApiError::not_found("Station not found"));
    }
    Ok(Json(json!({ "deleted": true, "id": id })))
}

pub async fn played(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<serde_json::Value>> {
    let conn = app.db.lock().unwrap();
    let updated = conn.execute(
        "UPDATE radio_stations SET play_count = play_count + 1, last_played_at = ?1 WHERE id = ?2",
        params![now_secs(), id],
    )?;
    if updated == 0 {
        return Err(ApiError::not_found("Station not found"));
    }
    let station = get_station(&conn, id)?;
    Ok(Json(json!({ "station": station })))
}

pub async fn metadata(
    State(app): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<StationMetadata>> {
    let url: String = {
        let conn = app.db.lock().unwrap();
        conn.query_row("SELECT url FROM radio_stations WHERE id=?1", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| ApiError::not_found("Station not found"))?
    };

    // HLS playlists carry metadata in-band, not via the ICY protocol.
    if is_hls_url(&url) {
        return Ok(Json(StationMetadata::default()));
    }
    if let Some(cached) = cached_metadata(id) {
        return Ok(Json(cached));
    }

    let stream_title = tokio::time::timeout(ICY_TIMEOUT, read_icy_stream_title(&app.http, &url))
        .await
        .ok()
        .flatten();
    let meta = match stream_title {
        Some(stream_title) => {
            let (artist, title) = split_artist_title(&stream_title);
            StationMetadata {
                title,
                artist,
                stream_title: Some(stream_title),
            }
        }
        None => StationMetadata::default(),
    };
    store_metadata(id, &meta);
    Ok(Json(meta))
}

#[cfg(test)]
mod tests {
    use super::{
        parse_icy_stream_title, parse_m3u, parse_pls, resolve_stream_url, split_artist_title,
    };

    fn names(entries: &[super::StreamEntry]) -> Vec<Option<&str>> {
        entries.iter().map(|e| e.name.as_deref()).collect()
    }

    #[test]
    fn parses_m3u_entries() {
        let content = "\u{feff}#EXTM3U\r
#EXTINF:-1,Radio One\r
http://a.example/stream\r
#EXTVLCOPT:network-caching=1000\r
#EXTINF:0, Radio Two \r
https://b.example/live\r
";
        let entries = parse_m3u(content);
        assert_eq!(entries.len(), 2);
        assert_eq!(names(&entries), vec![Some("Radio One"), Some("Radio Two")]);
        assert_eq!(entries[0].url, "http://a.example/stream");
        assert_eq!(entries[1].url, "https://b.example/live");
    }

    #[test]
    fn parses_pls_entries_by_index() {
        let content = "[playlist]\nNumberOfEntries=2\nFile2=stream/two.mp3\nTitle2=Two\nFile1=http://a.example/one\nTitle1=One\nVersion=2";
        let entries = parse_pls(content);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name.as_deref(), Some("One"));
        assert_eq!(entries[0].url, "http://a.example/one");
        assert_eq!(entries[1].name.as_deref(), Some("Two"));
        assert_eq!(entries[1].url, "stream/two.mp3");
    }

    #[test]
    fn resolves_relative_stream_urls() {
        assert_eq!(
            resolve_stream_url("http://host/dir/list.m3u", "stream.mp3").as_deref(),
            Some("http://host/dir/stream.mp3")
        );
        assert_eq!(
            resolve_stream_url("http://host/dir/list.m3u", "/abs.mp3").as_deref(),
            Some("http://host/abs.mp3")
        );
        assert_eq!(
            resolve_stream_url("http://host/dir/list.m3u", "https://other.example/x").as_deref(),
            Some("https://other.example/x")
        );
        assert!(resolve_stream_url("http://host/dir/list.m3u", "ftp://other/x").is_none());
        assert!(resolve_stream_url("http://host/dir/list.m3u", "   ").is_none());
    }

    #[test]
    fn splits_artist_and_title() {
        assert_eq!(
            split_artist_title("Daft Punk - One More Time"),
            (Some("Daft Punk".to_string()), Some("One More Time".to_string()))
        );
        assert_eq!(
            split_artist_title("Artist - Title - Remix"),
            (Some("Artist".to_string()), Some("Title - Remix".to_string()))
        );
        assert_eq!(split_artist_title("Just A Title"), (None, None));
        assert_eq!(split_artist_title(" - "), (None, None));
    }

    #[test]
    fn extracts_icy_stream_title() {
        assert_eq!(
            parse_icy_stream_title("StreamTitle='Daft Punk - One More Time';"),
            Some("Daft Punk - One More Time".to_string())
        );
        assert_eq!(parse_icy_stream_title("StreamTitle='Station Name';\0\0"), Some("Station Name".to_string()));
        assert_eq!(parse_icy_stream_title("StreamTitle='';"), None);
        assert_eq!(parse_icy_stream_title("Other=1;"), None);
    }
}
