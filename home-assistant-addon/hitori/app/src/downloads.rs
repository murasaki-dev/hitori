use crate::{
    db::{self, now_secs},
    error::{ApiError, ApiResult},
    file_ops,
    metadata,
    models::get_track,
    obscura::{
        parse_duration_str, probe_tool, valid_spotify_id, valid_youtube_id,
        validate_soundcloud_playlist_url, validate_soundcloud_url,
    },
    providers,
    recognition::{self, ApplyOptions},
    scanner,
    state::AppState,
};
use axum::{
    extract::{Path as AxumPath, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub const ALLOWED_FORMATS: &[&str] = &["mp3", "flac", "opus", "m4a", "ogg", "wav"];

pub fn is_allowed_format(fmt: &str) -> bool {
    ALLOWED_FORMATS.contains(&fmt.trim().to_ascii_lowercase().as_str())
}

pub fn validate_youtube_url(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let id = match host.as_str() {
        "youtu.be" => url.path().trim_matches('/').split('/').next()?.to_string(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            if url.path() == "/watch" {
                url.query_pairs()
                    .find(|(k, _)| k == "v")
                    .map(|(_, v)| v.into_owned())?
            } else if let Some(rest) = url.path().strip_prefix("/shorts/").or_else(|| url.path().strip_prefix("/live/")).or_else(|| url.path().strip_prefix("/embed/")) {
                rest.split('/').next()?.to_string()
            } else {
                return None;
            }
        }
        _ => return None,
    };
    valid_youtube_id(&id).then(|| format!("https://www.youtube.com/watch?v={id}"))
}

pub fn validate_spotify_track_url(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    if host != "open.spotify.com" && host != "play.spotify.com" {
        return None;
    }
    let mut segs: Vec<&str> = url.path().trim_matches('/').split('/').collect();
    if segs.first().map(|s| s.starts_with("intl-")).unwrap_or(false) {
        segs.remove(0);
    }
    if segs.len() < 2 || segs[0] != "track" {
        return None;
    }
    let id = segs[1];
    valid_spotify_id(id).then(|| format!("https://open.spotify.com/track/{id}"))
}

/// Canonicalize a SoundCloud track permalink, short link, or yt-dlp track ID URL.
pub fn validate_soundcloud_track_url(raw: &str) -> Option<String> {
    validate_soundcloud_url(raw).or_else(|| {
        let url = reqwest::Url::parse(raw.trim()).ok()?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str()? != "api-v2.soundcloud.com"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
        {
            return None;
        }
        let id = url.path().strip_prefix("/tracks/")?;
        if !valid_soundcloud_track_id(id) {
            return None;
        }
        let mut canonical = format!("https://api-v2.soundcloud.com/tracks/{id}");
        if let Some((_, token)) = url.query_pairs().find(|(key, _)| key == "secret_token") {
            let suffix = token.strip_prefix("s-")?;
            if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
                return None;
            }
            canonical.push_str("?secret_token=");
            canonical.push_str(&token);
        }
        Some(canonical)
    })
}

fn valid_soundcloud_track_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

/// Maximum number of tracks expanded from a playlist.
pub const MAX_PLAYLIST_TRACKS: usize = 5000;

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistSource {
    YouTube,
    Spotify,
    SoundCloud,
}

impl PlaylistSource {
    pub fn as_str(self) -> &'static str {
        match self {
            PlaylistSource::YouTube => "youtube",
            PlaylistSource::Spotify => "spotify",
            PlaylistSource::SoundCloud => "soundcloud",
        }
    }

    pub fn downloader(self) -> &'static str {
        match self {
            PlaylistSource::YouTube | PlaylistSource::SoundCloud => "yt-dlp",
            PlaylistSource::Spotify => "spotdl",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistRef {
    pub source: PlaylistSource,
    /// Spotify playlist id, YouTube `list` id, or SoundCloud set path/short code.
    pub id: String,
    pub canonical_url: String,
}

/// Detect a public YouTube, Spotify, or SoundCloud playlist URL and return its canonical form.
///
/// Returns a user-facing message on rejection so the handler can map it to a
/// `400 Bad Request`.
pub fn parse_playlist_url(raw: &str) -> Result<PlaylistRef, String> {
    let url = reqwest::Url::parse(raw.trim()).map_err(|_| "Invalid playlist URL".to_string())?;
    if !matches!(url.scheme(), "https" | "http") {
        return Err("Invalid playlist URL".to_string());
    }
    let host = url
        .host_str()
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "Invalid playlist URL".to_string())?;
    match host.as_str() {
        "open.spotify.com" | "play.spotify.com" => parse_spotify_playlist_url(&url),
        "youtube.com" | "www.youtube.com" | "music.youtube.com" | "m.youtube.com" | "youtu.be" => {
            parse_youtube_playlist_url(&url)
        }
        "soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com" | "on.soundcloud.com" => {
            parse_soundcloud_playlist_url(&url)
        }
        _ => Err(
            "Unsupported playlist URL: only YouTube, Spotify, and SoundCloud playlists are supported"
                .to_string(),
        ),
    }
}

fn parse_soundcloud_playlist_url(url: &reqwest::Url) -> Result<PlaylistRef, String> {
    if let Some(canonical) = validate_soundcloud_playlist_url(url.as_str()) {
        let id = canonical
            .trim_start_matches("https://soundcloud.com/")
            .to_string();
        return Ok(PlaylistRef {
            source: PlaylistSource::SoundCloud,
            id,
            canonical_url: canonical,
        });
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    if host == "on.soundcloud.com" {
        let segs: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
        let seg = segs.first().copied().unwrap_or("");
        if segs.len() == 1
            && !seg.is_empty()
            && seg.len() <= 200
            && seg != "."
            && seg != ".."
            && seg.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        {
            return Ok(PlaylistRef {
                source: PlaylistSource::SoundCloud,
                id: seg.to_string(),
                canonical_url: format!("https://on.soundcloud.com/{seg}"),
            });
        }
    }
    Err("Only playlist URLs are supported: SoundCloud URLs must be a playlist (/sets/...)".to_string())
}

fn parse_spotify_playlist_url(url: &reqwest::Url) -> Result<PlaylistRef, String> {
    let mut segs: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    if segs
        .first()
        .map(|s| s.starts_with("intl-"))
        .unwrap_or(false)
    {
        segs.remove(0);
    }
    let Some(pos) = segs.iter().position(|s| *s == "playlist") else {
        return Err("Only playlist URLs are supported".to_string());
    };
    let id = segs.get(pos + 1).copied().unwrap_or("");
    if !valid_spotify_id(id) {
        return Err("Invalid Spotify playlist URL".to_string());
    }
    Ok(PlaylistRef {
        source: PlaylistSource::Spotify,
        id: id.to_string(),
        canonical_url: format!("https://open.spotify.com/playlist/{id}"),
    })
}

fn parse_youtube_playlist_url(url: &reqwest::Url) -> Result<PlaylistRef, String> {
    let list = url
        .query_pairs()
        .find(|(k, _)| k == "list")
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default();
    if list.is_empty() {
        return Err(
            "Only playlist URLs are supported: YouTube URLs must include a 'list' parameter"
                .to_string(),
        );
    }

    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let path = url.path().trim_end_matches('/');
    let allowed_path = host == "youtu.be" || path == "/watch" || path == "/playlist";
    if !allowed_path {
        return Err("Only playlist URLs are supported".to_string());
    }

    let valid_chars = list
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if list.len() > 128 || !valid_chars {
        return Err("Invalid YouTube playlist URL".to_string());
    }

    Ok(PlaylistRef {
        source: PlaylistSource::YouTube,
        id: list.clone(),
        canonical_url: format!("https://www.youtube.com/playlist?list={list}"),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistEntry {
    pub canonical_url: String,
    pub title: String,
    pub artist: String,
    pub thumbnail: Option<String>,
    pub duration_secs: Option<f64>,
    /// Spotify 30-second MP3 preview (`audioPreview.url`) when available.
    pub preview_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExpandedPlaylist {
    pub name: String,
    pub thumbnail: Option<String>,
    /// Number of entries the source reported before the `MAX_PLAYLIST_TRACKS` cap.
    pub total_count: usize,
    /// True when the source list exceeds `MAX_PLAYLIST_TRACKS`.
    pub truncated: bool,
    /// True when expanded through an authenticated Spotify browser session (CDP).
    pub authenticated: bool,
    pub entries: Vec<PlaylistEntry>,
}

fn clip_text(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        trimmed.chars().take(max_chars).collect()
    }
}

fn entry_title(raw: Option<&str>) -> String {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| clip_text(s, 300))
        .unwrap_or_else(|| "Unknown Title".to_string())
}

fn entry_artist(raw: Option<&str>) -> String {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "Unknown Artist".to_string())
}

/// Extract the JSON payload of `<script id="__NEXT_DATA__" …>…</script>`.
pub(crate) fn extract_next_data_script(html: &str) -> Option<&str> {
    let marker = "id=\"__NEXT_DATA__\"";
    let id_pos = html.find(marker)?;
    let after_marker = &html[id_pos + marker.len()..];
    let tag_end = after_marker.find('>')?;
    let body = &after_marker[tag_end + 1..];
    let script_end = body.find("</script>")?;
    Some(body[..script_end].trim())
}

fn spotify_cover_url(entity: &Value) -> Option<String> {
    entity
        .pointer("/coverArt/sources/0/url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            entity
                .pointer("/coverArt/url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
}

pub fn parse_spotify_embed_entity(v: &Value) -> Result<ExpandedPlaylist, String> {
    let entity = v
        .pointer("/props/pageProps/state/data/entity")
        .filter(|e| e.is_object())
        .ok_or_else(|| "Spotify playlist data is missing from the embed page".to_string())?;

    let name = entity
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Spotify Playlist")
        .to_string();
    let thumbnail = spotify_cover_url(entity);

    let track_list = entity
        .get("trackList")
        .and_then(Value::as_array)
        .ok_or_else(|| "Spotify playlist has no track list".to_string())?;
    let total_count = track_list.len();

    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for item in track_list {
        if item.get("isPlayable").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let Some(uri) = item.get("uri").and_then(Value::as_str) else {
            continue;
        };
        let Some(id) = uri.trim().strip_prefix("spotify:track:") else {
            continue;
        };
        let id = id.trim();
        if !valid_spotify_id(id) {
            continue;
        }
        let canonical_url = format!("https://open.spotify.com/track/{id}");
        if !seen.insert(canonical_url.clone()) {
            continue;
        }
        let duration_secs = item
            .get("duration")
            .and_then(|d| d.as_f64().or_else(|| d.as_i64().map(|n| n as f64)))
            .map(|ms| ms / 1000.0)
            .filter(|s| *s > 0.0);
        let preview_url = item
            .pointer("/audioPreview/url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|u| u.starts_with("https://"))
            .map(str::to_string);
        entries.push(PlaylistEntry {
            canonical_url,
            title: entry_title(item.get("title").and_then(Value::as_str)),
            artist: entry_artist(item.get("subtitle").and_then(Value::as_str)),
            thumbnail: thumbnail.clone(),
            duration_secs,
            preview_url,
        });
        if entries.len() >= MAX_PLAYLIST_TRACKS {
            break;
        }
    }

    if entries.is_empty() {
        return Err("Spotify playlist is empty or has no playable tracks".to_string());
    }

    Ok(ExpandedPlaylist {
        name,
        thumbnail,
        total_count,
        truncated: total_count > MAX_PLAYLIST_TRACKS,
        authenticated: false,
        entries,
    })
}

pub fn parse_spotify_oembed_thumbnail(v: &Value) -> Option<String> {
    v.get("thumbnail_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| u.starts_with("https://") && u.len() > "https://".len())
        .map(str::to_string)
}

static SPOTIFY_OEMBED_CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn spotify_oembed_cache() -> &'static Mutex<HashMap<String, String>> {
    SPOTIFY_OEMBED_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Fill per-track Spotify covers from the public oEmbed endpoint. Preview only: download jobs
/// keep using the playlist-level cover so queueing stays fast.
async fn hydrate_spotify_thumbnails(
    app: &AppState,
    entries: &mut [PlaylistEntry],
    playlist_cover: Option<&str>,
) {
    const CACHE_LIMIT: usize = 2000;
    const CONCURRENCY: usize = 12;
    const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
    const BATCH_TIMEOUT: Duration = Duration::from_secs(6);

    let mut pending: Vec<(usize, String)> = Vec::new();
    for (idx, entry) in entries.iter_mut().enumerate() {
        if !entry.canonical_url.starts_with("https://open.spotify.com/track/") {
            continue;
        }
        // Authenticated CDP playlists already carry per-track artwork; don't spam oEmbed.
        if let Some(url) = entry.thumbnail.as_deref() {
            if url.starts_with("https://") && Some(url) != playlist_cover {
                continue;
            }
        }
        let cached = spotify_oembed_cache()
            .lock()
            .ok()
            .and_then(|cache| cache.get(&entry.canonical_url).cloned());
        if let Some(url) = cached {
            entry.thumbnail = Some(url);
        } else {
            pending.push((idx, entry.canonical_url.clone()));
        }
    }
    if pending.is_empty() {
        return;
    }

    let http = app.http.clone();
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(CONCURRENCY));
    let mut set = tokio::task::JoinSet::new();
    for (idx, url) in pending {
        let http = http.clone();
        let semaphore = semaphore.clone();
        set.spawn(async move {
            let _permit = match semaphore.acquire_owned().await {
                Ok(permit) => permit,
                Err(_) => return (idx, url, None),
            };
            let request = async {
                let resp = http
                    .get("https://open.spotify.com/oembed")
                    .query(&[("url", url.as_str())])
                    .send()
                    .await
                    .ok()?;
                if !resp.status().is_success() {
                    return None;
                }
                let v: Value = resp.json().await.ok()?;
                parse_spotify_oembed_thumbnail(&v)
            };
            let thumb = tokio::time::timeout(REQUEST_TIMEOUT, request)
                .await
                .ok()
                .flatten();
            (idx, url, thumb)
        });
    }

    let deadline = tokio::time::Instant::now() + BATCH_TIMEOUT;
    let mut results = Vec::new();
    while let Ok(Some(joined)) = tokio::time::timeout_at(deadline, set.join_next()).await {
        if let Ok((idx, url, Some(thumb))) = joined {
            results.push((idx, url, thumb));
        }
    }
    set.abort_all();

    if !results.is_empty() {
        let mut cache = spotify_oembed_cache().lock().ok();
        for (idx, url, thumb) in results {
            if let Some(entry) = entries.get_mut(idx) {
                entry.thumbnail = Some(thumb.clone());
            }
            if let Some(guard) = cache.as_mut() {
                if guard.len() >= CACHE_LIMIT {
                    guard.clear();
                }
                guard.insert(url, thumb);
            }
        }
    }
}

pub fn parse_youtube_playlist_json(v: &Value) -> ExpandedPlaylist {
    let name = v
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("YouTube Playlist")
        .to_string();

    let thumbnail = v
        .get("thumbnails")
        .and_then(Value::as_array)
        .and_then(|thumbs| {
            thumbs.iter().rev().find_map(|t| {
                t.get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
        })
        .or_else(|| {
            v.get("thumbnail")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });

    let raw_count = v
        .get("entries")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let reported_count = v
        .get("playlist_count")
        .or_else(|| v.get("n_entries"))
        .and_then(|n| n.as_u64())
        .map(|n| n as usize);

    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    if let Some(arr) = v.get("entries").and_then(Value::as_array) {
        for item in arr {
            if item.is_null() {
                continue;
            }
            let Some(id) = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if !valid_youtube_id(id) {
                continue;
            }
            let canonical_url = format!("https://www.youtube.com/watch?v={id}");
            if !seen.insert(canonical_url.clone()) {
                continue;
            }

            let artist = item
                .get("uploader")
                .and_then(Value::as_str)
                .or_else(|| item.get("channel").and_then(Value::as_str));
            let thumb = item
                .get("thumbnails")
                .and_then(Value::as_array)
                .and_then(|thumbs| {
                    thumbs.iter().rev().find_map(|t| {
                        t.get("url")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    })
                });
            let duration_secs = item
                .get("duration")
                .and_then(|d| d.as_f64().or_else(|| d.as_i64().map(|n| n as f64)))
                .filter(|d| *d > 0.0);

            entries.push(PlaylistEntry {
                canonical_url,
                title: entry_title(item.get("title").and_then(Value::as_str)),
                artist: entry_artist(artist),
                thumbnail: thumb,
                duration_secs,
                preview_url: None,
            });
            if entries.len() >= MAX_PLAYLIST_TRACKS {
                break;
            }
        }
    }

    let total_count = reported_count.unwrap_or(raw_count).max(entries.len());
    ExpandedPlaylist {
        name,
        thumbnail,
        total_count,
        truncated: total_count > MAX_PLAYLIST_TRACKS,
        authenticated: false,
        entries,
    }
}

static SPOTIFY_PLAYLIST_CACHE: OnceLock<Mutex<HashMap<String, (Instant, ExpandedPlaylist)>>> = OnceLock::new();
const SPOTIFY_PLAYLIST_TTL: Duration = Duration::from_secs(300);
const SPOTIFY_PLAYLIST_CACHE_LIMIT: usize = 32;

fn spotify_playlist_cache() -> &'static Mutex<HashMap<String, (Instant, ExpandedPlaylist)>> {
    SPOTIFY_PLAYLIST_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn spotify_playlist_cache_get(id: &str) -> Option<ExpandedPlaylist> {
    let mut guard = spotify_playlist_cache().lock().ok()?;
    let fresh = guard
        .get(id)
        .filter(|(at, _)| at.elapsed() < SPOTIFY_PLAYLIST_TTL)
        .map(|(_, playlist)| playlist.clone());
    if fresh.is_none() {
        guard.remove(id);
    }
    fresh
}

fn spotify_playlist_cache_put(id: &str, playlist: &ExpandedPlaylist) {
    if let Ok(mut guard) = spotify_playlist_cache().lock() {
        if guard.len() >= SPOTIFY_PLAYLIST_CACHE_LIMIT {
            guard.clear();
        }
        guard.insert(id.to_string(), (Instant::now(), playlist.clone()));
    }
}

/// Drop cached Spotify expansions (called when the cookie store changes).
fn invalidate_spotify_playlist_cache() {
    if let Ok(mut guard) = spotify_playlist_cache().lock() {
        guard.clear();
    }
}

/// Parse the JS payload returned by the authenticated CDP browser session.
pub fn parse_spotify_cdp_playlist(v: &Value) -> Result<ExpandedPlaylist, String> {
    let authenticated = v.get("authenticated").and_then(Value::as_bool).unwrap_or(false);
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| clip_text(s, 300))
        .unwrap_or_else(|| "Spotify Playlist".to_string());
    let thumbnail = v
        .get("thumbnail")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| u.starts_with("https://"))
        .map(str::to_string);

    let rows = v
        .get("tracks")
        .and_then(Value::as_array)
        .ok_or_else(|| "Spotify playlist data has no track rows".to_string())?;

    let mut ordered: Vec<(u64, usize, PlaylistEntry)> = Vec::new();
    for (pos, item) in rows.iter().enumerate() {
        if !item.is_object() {
            continue;
        }
        let Some(id) = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        if !valid_spotify_id(id) {
            continue;
        }
        let row_index = item
            .get("rowIndex")
            .and_then(Value::as_u64)
            .unwrap_or((pos + 1) as u64);
        let duration_secs = item
            .get("durationMs")
            .and_then(|d| d.as_f64().or_else(|| d.as_i64().map(|n| n as f64)))
            .filter(|ms| *ms > 0.0)
            .map(|ms| ms / 1000.0)
            .or_else(|| {
                item.get("durationText")
                    .and_then(Value::as_str)
                    .and_then(parse_duration_str)
            });
        let thumb = item
            .get("thumbnailUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|u| u.starts_with("https://"))
            .map(str::to_string);
        ordered.push((
            row_index,
            pos,
            PlaylistEntry {
                canonical_url: format!("https://open.spotify.com/track/{id}"),
                title: entry_title(item.get("title").and_then(Value::as_str)),
                artist: entry_artist(item.get("artist").and_then(Value::as_str)),
                thumbnail: thumb,
                duration_secs,
                preview_url: None,
            },
        ));
    }
    ordered.sort_by_key(|(row_index, pos, _)| (*row_index, *pos));

    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for (_, _, entry) in ordered {
        if !seen.insert(entry.canonical_url.clone()) {
            continue;
        }
        entries.push(entry);
        if entries.len() >= MAX_PLAYLIST_TRACKS {
            break;
        }
    }
    if entries.is_empty() {
        return Err("Spotify playlist has no authenticated tracks".to_string());
    }

    let total_count = v
        .get("totalCount")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(entries.len())
        .max(entries.len());
    Ok(ExpandedPlaylist {
        name,
        thumbnail,
        total_count,
        truncated: total_count > MAX_PLAYLIST_TRACKS,
        authenticated,
        entries,
    })
}

async fn fetch_spotify_embed(app: &AppState, id: &str) -> ApiResult<ExpandedPlaylist> {
    let url = format!("https://open.spotify.com/embed/playlist/{id}");
    let resp = app
        .http
        .get(&url)
        .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .send()
        .await
        .map_err(|e| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("Failed to fetch Spotify playlist: {e}"),
            )
        })?;

    if !resp.status().is_success() {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            format!("Spotify returned HTTP {} for this playlist", resp.status()),
        ));
    }

    let html = resp.text().await.map_err(|e| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            format!("Failed to read Spotify playlist page: {e}"),
        )
    })?;
    let data = extract_next_data_script(&html).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "Spotify playlist data was not found on the embed page",
        )
    })?;
    let value: Value = serde_json::from_str(data).map_err(|e| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            format!("Could not parse Spotify playlist data: {e}"),
        )
    })?;

    parse_spotify_embed_entity(&value).map_err(|m| ApiError::new(StatusCode::BAD_GATEWAY, m))
}

async fn expand_spotify_playlist(app: &AppState, id: &str) -> ApiResult<ExpandedPlaylist> {
    if let Some(cached) = spotify_playlist_cache_get(id) {
        return Ok(cached);
    }

    let cookies_path = app.cfg.spotify_cookies_path();
    let has_cookies = std::fs::metadata(&cookies_path)
        .map(|meta| meta.is_file() && meta.len() > 0)
        .unwrap_or(false);
    let obscura_available = has_cookies
        && probe_tool(&app.cfg.obscura_bin, &["--version"]).available;

    if !obscura_available {
        let playlist = fetch_spotify_embed(app, id).await?;
        spotify_playlist_cache_put(id, &playlist);
        return Ok(playlist);
    }

    // Run authenticated CDP and the public embed concurrently; prefer authenticated results.
    let (cdp_res, embed_res) = tokio::join!(
        crate::obscura::fetch_spotify_playlist_with_cookies(app, id, &cookies_path),
        fetch_spotify_embed(app, id)
    );

    let cdp_error: Option<String>;
    match cdp_res {
        Ok(value) => match parse_spotify_cdp_playlist(&value) {
            Ok(mut cdp) if cdp.authenticated && !cdp.entries.is_empty() => {
                if let Ok(embed) = &embed_res {
                    // Never return fewer tracks than the public embed already exposed.
                    if cdp.entries.len() < embed.entries.len() {
                        tracing::warn!(
                            "Spotify authenticated CDP expansion for {id} returned only {} tracks (< {} public embed tracks); falling back to public embed",
                            cdp.entries.len(),
                            embed.entries.len()
                        );
                        return Ok(embed.clone());
                    }
                    let previews: HashMap<&str, Option<String>> = embed
                        .entries
                        .iter()
                        .map(|entry| (entry.canonical_url.as_str(), entry.preview_url.clone()))
                        .collect();
                    for entry in &mut cdp.entries {
                        if entry.preview_url.is_none() {
                            if let Some(preview) = previews.get(entry.canonical_url.as_str()) {
                                entry.preview_url = preview.clone();
                            }
                        }
                    }
                    if cdp.thumbnail.is_none() {
                        cdp.thumbnail = embed.thumbnail.clone();
                    }
                    if embed.total_count > cdp.total_count {
                        cdp.total_count = embed.total_count;
                        cdp.truncated = cdp.total_count > MAX_PLAYLIST_TRACKS;
                    }
                }
                spotify_playlist_cache_put(id, &cdp);
                return Ok(cdp);
            }
            Ok(_) => {
                cdp_error =
                    Some("Obscura did not return an authenticated playlist with tracks".to_string());
            }
            Err(e) => cdp_error = Some(e),
        },
        Err(e) => cdp_error = Some(e),
    }

    let cdp_reason = cdp_error.unwrap_or_else(|| "unavailable".to_string());
    tracing::warn!(
        "Spotify authenticated CDP expansion failed for {id}: {cdp_reason}; falling back to public embed"
    );
    match embed_res {
        Ok(embed) => Ok(embed),
        Err(embed_err) => Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            format!(
                "Spotify playlist expansion failed. Authenticated: {}; public embed: {}",
                cdp_reason, embed_err.message
            ),
        )),
    }
}

pub fn parse_soundcloud_playlist_json(v: &Value) -> Result<ExpandedPlaylist, String> {
    parse_soundcloud_playlist_entries(v, &HashMap::new())
}

fn parse_soundcloud_playlist_entries(
    v: &Value,
    tracks_by_id: &HashMap<String, Value>,
) -> Result<ExpandedPlaylist, String> {
    let arr = v
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| "That SoundCloud link is not a playlist".to_string())?;

    let name = v
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("SoundCloud Playlist")
        .to_string();

    let extract_thumb = |obj: &Value| -> Option<String> {
        obj.get("thumbnails")
            .and_then(Value::as_array)
            .and_then(|thumbs| {
                thumbs.iter().rev().find_map(|t| {
                    t.get("url")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
            })
            .or_else(|| {
                obj.get("thumbnail")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
    };

    let thumbnail = extract_thumb(v);
    let raw_count = arr.len();
    let reported_count = v
        .get("playlist_count")
        .or_else(|| v.get("n_entries"))
        .and_then(|n| n.as_u64())
        .map(|n| n as usize);

    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for item in arr {
        if item.is_null() {
            continue;
        }
        let track = item["id"].as_str().and_then(|id| tracks_by_id.get(id));
        let urls = [item["webpage_url"].as_str(), item["url"].as_str(), item["permalink_url"].as_str()];
        let Some(canonical_url) = urls
            .into_iter()
            .flatten()
            .find_map(validate_soundcloud_url)
            .or_else(|| track.and_then(|t| t["permalink_url"].as_str()).and_then(validate_soundcloud_url))
            .or_else(|| urls.into_iter().flatten().find_map(validate_soundcloud_track_url))
        else {
            continue;
        };
        if !seen.insert(canonical_url.clone()) {
            continue;
        }

        let artist = [
            item["artist"].as_str(),
            track.and_then(|t| t["publisher_metadata"]["artist"].as_str()),
            item["uploader"].as_str(),
            item["channel"].as_str(),
            track.and_then(|t| t["user"]["username"].as_str()),
        ]
        .into_iter()
        .flatten()
        .find(|s| !s.trim().is_empty());
        let duration_secs = item["duration"]
            .as_f64()
            .or_else(|| track.and_then(|t| t["duration"].as_f64()).map(|ms| ms / 1000.0))
            .filter(|d| *d > 0.0);
        let title = item["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| track.and_then(|t| t["title"].as_str()));
        let thumbnail = extract_thumb(item)
            .or_else(|| track.and_then(|t| t["artwork_url"].as_str()).map(str::to_string));

        entries.push(PlaylistEntry {
            canonical_url,
            title: entry_title(title),
            artist: entry_artist(artist),
            thumbnail,
            duration_secs,
            preview_url: None,
        });
        if entries.len() >= MAX_PLAYLIST_TRACKS {
            break;
        }
    }

    let playlist_thumb = thumbnail.or_else(|| entries.iter().find_map(|e| e.thumbnail.clone()));
    let total_count = reported_count.unwrap_or(raw_count).max(entries.len());
    Ok(ExpandedPlaylist {
        name,
        thumbnail: playlist_thumb,
        total_count,
        truncated: total_count > MAX_PLAYLIST_TRACKS,
        authenticated: false,
        entries,
    })
}

async fn run_ytdlp_flat_playlist_json(
    app: &AppState,
    url: &str,
    label: &str,
    cache_dir: Option<&std::path::Path>,
) -> ApiResult<Value> {
    let mut cmd = tokio::process::Command::new(&app.cfg.ytdlp_bin);
    if let Some(cache_dir) = cache_dir {
        cmd.arg("--cache-dir").arg(cache_dir);
    }
    cmd.args([
        "--flat-playlist",
        "--dump-single-json",
        "--no-warnings",
        "--playlist-end",
    ])
    .arg(MAX_PLAYLIST_TRACKS.to_string())
    .arg("--")
    .arg(url)
    .stdin(Stdio::null());

    let output = tokio::time::timeout(Duration::from_secs(120), cmd.output())
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("{label} expansion timed out after 2 minutes"),
            )
        })?
        .map_err(|e| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("Failed launching yt-dlp: {e}"),
            )
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let last = stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("");
        let message = if last.is_empty() {
            format!("yt-dlp exited with {}", output.status)
        } else {
            format!("yt-dlp playlist error: {last}")
        };
        return Err(ApiError::new(StatusCode::BAD_GATEWAY, message));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(stdout.trim()).map_err(|e| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            format!("Could not parse yt-dlp playlist output: {e}"),
        )
    })
}

async fn expand_youtube_playlist(app: &AppState, url: &str) -> ApiResult<ExpandedPlaylist> {
    let value = run_ytdlp_flat_playlist_json(app, url, "YouTube playlist", None).await?;
    Ok(parse_youtube_playlist_json(&value))
}

async fn expand_soundcloud_playlist(app: &AppState, url: &str) -> ApiResult<ExpandedPlaylist> {
    let cache = app.cfg.data_dir.join("soundcloud-yt-dlp-cache");
    let value = run_ytdlp_flat_playlist_json(app, url, "SoundCloud playlist", Some(&cache)).await?;
    let mut tracks_by_id = HashMap::new();
    // yt-dlp's flat SoundCloud entries carry IDs but often lack track metadata.
    // Reuse its cached public client ID to fetch metadata in batches.
    if let Ok(bytes) = tokio::fs::read(cache.join("soundcloud/client_id.json")).await {
        if let Ok(cached) = serde_json::from_slice::<Value>(&bytes) {
            if let Some(client_id) = cached["data"].as_str() {
                let _ = tokio::time::timeout(
                    Duration::from_secs(20),
                    fetch_soundcloud_playlist_tracks(app, &value, client_id, &mut tracks_by_id),
                )
                .await;
            }
        }
    }
    parse_soundcloud_playlist_entries(&value, &tracks_by_id).map_err(ApiError::bad_request)
}

async fn fetch_soundcloud_playlist_tracks(
    app: &AppState,
    playlist: &Value,
    client_id: &str,
    tracks_by_id: &mut HashMap<String, Value>,
) {
    let Some(entries) = playlist["entries"].as_array() else {
        return;
    };
    let ids: Vec<&str> = entries
        .iter()
        .take(MAX_PLAYLIST_TRACKS)
        .filter_map(|entry| entry["id"].as_str())
        .filter(|id| valid_soundcloud_track_id(id))
        .collect();
    for batch in ids.chunks(50) {
        let ids = batch.join(",");
        let Ok(response) = app.http
            .get("https://api-v2.soundcloud.com/tracks")
            .query(&[("ids", ids.as_str()), ("client_id", client_id)])
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
        else {
            break;
        };
        if let Ok(tracks) = response.json::<Vec<Value>>().await {
            for track in tracks {
                if let Some(id) = track["id"].as_u64() {
                    tracks_by_id.insert(id.to_string(), track);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PulledMetadata {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub year: Option<i64>,
    pub release_date: Option<String>,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    pub genre: Option<String>,
    pub thumbnail_url: Option<String>,
}

fn non_empty_val(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn normalize_yyyymmdd(s: &str) -> Option<String> {
    let t = s.trim();
    if t.len() == 8 && t.bytes().all(|b| b.is_ascii_digit()) {
        Some(format!("{}-{}-{}", &t[..4], &t[4..6], &t[6..8]))
    } else if !t.is_empty() {
        Some(t.to_string())
    } else {
        None
    }
}

fn split_artist_title_from_yt(raw: &str) -> Option<(String, String)> {
    let cleaned = recognition::clean_query_text(raw);
    let (left, right) = cleaned.split_once(" - ")?;
    let a = left.trim();
    let t = right.trim();
    if !a.is_empty() && !t.is_empty() && a.len() <= 80 {
        Some((a.to_string(), t.to_string()))
    } else {
        None
    }
}

pub fn parse_ytdlp_info_json(
    v: &Value,
    fallback_title: &str,
    fallback_artist: &str,
    fallback_album: Option<&str>,
    fallback_thumb: Option<&str>,
) -> PulledMetadata {
    let structured_track = non_empty_val(v, "track");
    let raw_artist = non_empty_val(v, "artist")
        .or_else(|| {
            v.get("artists")
                .and_then(|a| a.as_array())
                .and_then(|arr| arr.first())
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| non_empty_val(v, "creator"))
        .or_else(|| {
            non_empty_val(v, "uploader")
                .or_else(|| non_empty_val(v, "channel"))
                .map(|s| s.strip_suffix(" - Topic").unwrap_or(&s).trim().to_string())
        });

    let raw_yt_title = non_empty_val(v, "title").unwrap_or_else(|| fallback_title.to_string());
    let (artist, title) = if let Some(track_title) = structured_track {
        let eff_artist = raw_artist.unwrap_or_else(|| fallback_artist.to_string());
        (eff_artist, track_title)
    } else if let Some((split_artist, split_title)) = split_artist_title_from_yt(&raw_yt_title) {
        (split_artist, split_title)
    } else {
        let cleaned = recognition::clean_query_text(&raw_yt_title);
        (
            raw_artist.unwrap_or_else(|| fallback_artist.to_string()),
            if cleaned.is_empty() { raw_yt_title } else { cleaned },
        )
    };

    let album_artist = non_empty_val(v, "album_artist").unwrap_or_else(|| artist.clone());
    let album = non_empty_val(v, "album")
        .or_else(|| fallback_album.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
        .unwrap_or_else(|| "Unknown Album".to_string());

    let release_date = non_empty_val(v, "release_date")
        .and_then(|s| normalize_yyyymmdd(&s))
        .or_else(|| non_empty_val(v, "upload_date").and_then(|s| normalize_yyyymmdd(&s)));
    let year = v
        .get("release_year")
        .and_then(|y| y.as_i64())
        .filter(|&y| (1000..=2999).contains(&y))
        .or_else(|| release_date.as_deref().and_then(file_ops::parse_year_from_date));

    let genre = non_empty_val(v, "genre")
        .or_else(|| {
            v.get("genres")
                .and_then(|g| g.as_array())
                .and_then(|a| a.first())
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .or_else(|| {
            v.get("categories")
                .and_then(|g| g.as_array())
                .and_then(|a| a.first())
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });

    let thumbnail_url = non_empty_val(v, "thumbnail")
        .or_else(|| {
            v.get("thumbnails")
                .and_then(|t| t.as_array())
                .and_then(|arr| arr.iter().rev().find_map(|item| non_empty_val(item, "url")))
        })
        .or_else(|| fallback_thumb.map(str::to_string));

    PulledMetadata {
        title,
        artist: if artist.is_empty() { "Unknown Artist".to_string() } else { artist },
        album_artist: if album_artist.is_empty() { "Unknown Artist".to_string() } else { album_artist },
        album,
        year,
        release_date,
        track_no: v.get("track_number").and_then(|x| x.as_i64()),
        disc_no: v.get("disc_number").and_then(|x| x.as_i64()),
        genre,
        thumbnail_url,
    }
}

pub fn recover_interrupted_jobs(conn: &Connection) {
    let _ = conn.execute(
        "UPDATE download_jobs
         SET status = 'failed', stage_message = 'Interrupted', error = 'Interrupted by server restart', updated_at = ?1
         WHERE status IN ('queued', 'downloading', 'importing', 'matching')",
        params![now_secs()],
    );
}

const JOB_SELECT: &str = "SELECT id, source, downloader, source_url, source_title, source_artist, source_album, \
    thumbnail_url, audio_format, status, stage_message, track_id, file_rel_path, extracted_meta, \
    match_status, match_score, match_provider, error, created_at, updated_at FROM download_jobs";

/// Resolves the library track for a download job, re-linking by `file_rel_path` when
/// `track_id` was cleared (for example after a temporary missing-scan deletion and re-add).
fn resolve_job_track(
    conn: &Connection,
    track_id: Option<i64>,
    file_rel_path: Option<&str>,
) -> (Option<i64>, Option<Value>, bool) {
    if let Some(tid) = track_id {
        if let Ok(t) = get_track(conn, tid) {
            return (Some(tid), Some(t), false);
        }
    }
    if let Some(rel) = file_rel_path.map(str::trim).filter(|s| !s.is_empty()) {
        let norm = rel.replace('\\', "/");
        let found_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM tracks WHERE path = ?1 OR REPLACE(path, '\\', '/') = ?2 LIMIT 1",
                params![rel, norm],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if let Some(fid) = found_id {
            if let Ok(t) = get_track(conn, fid) {
                return (Some(fid), Some(t), true);
            }
        }
    }
    (None, None, false)
}

fn row_to_job_json(
    conn: &Connection,
    r: &rusqlite::Row,
) -> rusqlite::Result<(Value, Option<(String, i64)>)> {
    let id: String = r.get(0)?;
    let raw_track_id: Option<i64> = r.get(11)?;
    let file_rel_path: Option<String> = r.get(12)?;
    let (resolved_id, track, needs_relink) =
        resolve_job_track(conn, raw_track_id, file_rel_path.as_deref());
    let extracted_meta: Option<Value> = r
        .get::<_, Option<String>>(13)?
        .and_then(|s| serde_json::from_str(&s).ok());
    let job = json!({
        "id": id,
        "source": r.get::<_, String>(1)?,
        "downloader": r.get::<_, String>(2)?,
        "sourceUrl": r.get::<_, String>(3)?,
        "sourceTitle": r.get::<_, String>(4)?,
        "sourceArtist": r.get::<_, String>(5)?,
        "sourceAlbum": r.get::<_, Option<String>>(6)?,
        "thumbnailUrl": r.get::<_, Option<String>>(7)?,
        "audioFormat": r.get::<_, String>(8)?,
        "status": r.get::<_, String>(9)?,
        "stageMessage": r.get::<_, String>(10)?,
        "trackId": resolved_id,
        "fileRelPath": file_rel_path,
        "extractedMeta": extracted_meta,
        "matchStatus": r.get::<_, Option<String>>(14)?,
        "matchScore": r.get::<_, Option<f64>>(15)?,
        "matchProvider": r.get::<_, Option<String>>(16)?,
        "error": r.get::<_, Option<String>>(17)?,
        "createdAt": r.get::<_, i64>(18)?,
        "updatedAt": r.get::<_, i64>(19)?,
        "track": track,
    });
    let relink = if needs_relink {
        resolved_id.map(|tid| (id, tid))
    } else {
        None
    };
    Ok((job, relink))
}

fn fetch_job(conn: &Connection, id: &str) -> ApiResult<Value> {
    let (job, relink) = {
        let mut stmt = conn.prepare(&format!("{JOB_SELECT} WHERE id = ?1"))?;
        stmt.query_row(params![id], |r| row_to_job_json(conn, r))
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Download job not found"),
                other => other.into(),
            })?
    };
    if let Some((job_id, tid)) = relink {
        let _ = conn.execute(
            "UPDATE download_jobs SET track_id = ?1 WHERE id = ?2",
            params![tid, job_id],
        );
    }
    Ok(job)
}

/// Maximum accepted size for an uploaded `cookies.txt`.
const MAX_COOKIES_BYTES: usize = 1024 * 1024;

const NETSCAPE_COOKIES_ERROR: &str = "Not a Netscape cookies.txt file. Export cookies with a browser extension such as 'Get cookies.txt LOCALLY'.";

/// Normalize line endings so the stored file always uses `\n`.
fn normalize_cookie_newlines(content: &str) -> String {
    content.replace("\r\n", "\n").replace('\r', "\n")
}

/// Cheap, permissive Netscape `cookies.txt` validation.
///
/// Requires at least one real cookie line (non-empty, not a comment) with the
/// seven tab-separated Netscape fields. Domains are intentionally unrestricted.
fn validate_netscape_cookies(content: &str) -> Result<(), String> {
    if content.as_bytes().contains(&0) {
        return Err("Cookie file contains binary data (NUL bytes)".to_string());
    }
    if content.len() > MAX_COOKIES_BYTES {
        return Err("Cookie file is too large (maximum 1 MiB)".to_string());
    }
    if content.trim().is_empty() {
        return Err("Cookie file is empty".to_string());
    }
    let has_cookie_line = content.lines().any(|raw| {
        let line = raw.trim_end_matches(['\r', '\n']).trim();
        !line.is_empty() && !line.starts_with('#') && line.split('\t').count() >= 7
    });
    if !has_cookie_line {
        return Err(NETSCAPE_COOKIES_ERROR.to_string());
    }
    Ok(())
}

/// Return the persistent cookie-write pairing token, creating it on first use.
///
/// The file is written atomically with mode `0600` on Unix. This is a CSRF /
/// accidental-write guard for the browser extension, not user authentication.
fn ensure_pairing_token(path: &Path) -> std::io::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(existing) => {
            let token = existing.trim();
            if !token.is_empty() {
                return Ok(token.to_string());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    let token = Uuid::new_v4().simple().to_string();
    write_token_atomically(path, &token)?;
    Ok(token)
}

fn write_token_atomically(path: &Path, token: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp = PathBuf::from(tmp_os);

    std::fs::write(&tmp, token.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Resolve the pairing token, mapping filesystem failures to a 500.
fn pairing_token(app: &AppState) -> ApiResult<String> {
    ensure_pairing_token(&app.cfg.cookie_token_path()).map_err(|e| {
        ApiError::internal(format!("Failed to initialize cookie pairing token: {e}"))
    })
}

const COOKIE_TOKEN_HEADER: &str = "x-hitori-cookie-token";

fn check_pairing_token(headers: &HeaderMap, expected: &str) -> ApiResult<()> {
    let provided = headers
        .get(COOKIE_TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if provided == expected {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "Invalid or missing cookie pairing token",
        ))
    }
}

fn write_cookies_atomically(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp = PathBuf::from(tmp_os);

    let normalized = normalize_cookie_newlines(content);
    std::fs::write(&tmp, normalized.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn cookies_status(path: &Path, pairing_token: &str) -> Value {
    let (present, updated_at, bytes) = match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {
            let updated_at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            (true, updated_at, Some(meta.len()))
        }
        _ => (false, None, None),
    };
    json!({
        "present": present,
        "updatedAt": updated_at,
        "bytes": bytes,
        "pairingToken": pairing_token,
    })
}

#[derive(Deserialize)]
pub struct CookiesBody {
    pub content: String,
}

pub async fn get_cookies_handler(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let token = pairing_token(&app)?;
    Ok(Json(cookies_status(&app.cfg.youtube_cookies_path(), &token)))
}

pub async fn put_cookies_handler(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CookiesBody>,
) -> ApiResult<Json<Value>> {
    let token = pairing_token(&app)?;
    check_pairing_token(&headers, &token)?;
    validate_netscape_cookies(&body.content).map_err(ApiError::bad_request)?;
    let path = app.cfg.youtube_cookies_path();
    write_cookies_atomically(&path, &body.content).map_err(|e| {
        ApiError::internal(format!("Failed to save YouTube cookies: {e}"))
    })?;
    Ok(Json(cookies_status(&path, &token)))
}

pub async fn delete_cookies_handler(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let token = pairing_token(&app)?;
    check_pairing_token(&headers, &token)?;
    let path = app.cfg.youtube_cookies_path();
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(ApiError::internal(format!(
                "Failed to delete YouTube cookies: {e}"
            )))
        }
    }
    Ok(Json(cookies_status(&path, &token)))
}

// ───────────────────────────── Spotify cookie store ─────────────────────────────

/// Maximum accepted size for `spotify-cookies.json` / Netscape input.
const MAX_SPOTIFY_COOKIES_BYTES: usize = 256 * 1024;

#[derive(Deserialize)]
#[serde(untagged)]
pub enum SpotifyCookiesBody {
    Cookies { cookies: Value },
    Content { content: String },
}

fn normalize_spotify_cookie_domain(raw: &str) -> Option<String> {
    let domain = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    if domain == "spotify.com" || domain.ends_with(".spotify.com") {
        Some(domain)
    } else {
        None
    }
}

fn normalize_spotify_same_site(raw: Option<&str>) -> String {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("no_restriction") | Some("none") => "None".to_string(),
        Some("strict") => "Strict".to_string(),
        _ => "Lax".to_string(),
    }
}

/// Validate and normalize one browser cookie. Returns `None` for non-Spotify/malformed cookies.
fn normalize_spotify_cookie(cookie: &Value) -> Option<Value> {
    let obj = cookie.as_object()?;
    let name = obj.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    let domain = normalize_spotify_cookie_domain(obj.get("domain")?.as_str()?)?;
    let value = obj.get("value").and_then(Value::as_str).unwrap_or("");
    let path = obj
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("/");
    let secure = obj.get("secure").and_then(Value::as_bool).unwrap_or(false);
    let http_only = obj.get("httpOnly").and_then(Value::as_bool).unwrap_or(false);
    let expires = obj
        .get("expires")
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)));
    let host_only = obj.get("hostOnly").and_then(Value::as_bool).unwrap_or(false);
    let same_site = normalize_spotify_same_site(obj.get("sameSite").and_then(Value::as_str));
    Some(json!({
        "name": name,
        "value": value,
        "domain": domain,
        "path": path,
        "secure": secure,
        "httpOnly": http_only,
        "sameSite": same_site,
        "expires": expires,
        "hostOnly": host_only,
    }))
}

/// Validate a JSON cookie array, keeping only valid `spotify.com` / `*.spotify.com` entries.
pub fn parse_and_normalize_spotify_cookies(raw: &Value) -> Result<Vec<Value>, String> {
    let items = raw
        .as_array()
        .ok_or_else(|| "Spotify cookies must be a JSON array".to_string())?;
    let mut out = Vec::new();
    for cookie in items {
        if let Some(normalized) = normalize_spotify_cookie(cookie) {
            out.push(normalized);
        }
    }
    if out.is_empty() {
        return Err("No valid Spotify cookies were provided".to_string());
    }
    Ok(out)
}

fn parse_spotify_cookies_text(content: &str) -> Result<Vec<Value>, String> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err("Spotify cookie payload is empty".to_string());
    }
    if trimmed.starts_with('[') {
        let value: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("Invalid Spotify cookies JSON: {e}"))?;
        return parse_and_normalize_spotify_cookies(&value);
    }
    if trimmed.starts_with('{') {
        return Err("Spotify cookies JSON must be an array".to_string());
    }

    let mut out = Vec::new();
    for raw in trimmed.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 7 {
            continue;
        }
        let include_subdomains = parts[1].eq_ignore_ascii_case("TRUE");
        let expires = parts[4].parse::<i64>().ok().filter(|e| *e > 0);
        let value = json!({
            "name": parts[5].trim(),
            "value": parts[6],
            "domain": parts[0],
            "path": parts[2],
            "secure": parts[3].eq_ignore_ascii_case("TRUE"),
            "httpOnly": false,
            "expires": expires,
            "hostOnly": !include_subdomains,
        });
        if let Some(normalized) = normalize_spotify_cookie(&value) {
            out.push(normalized);
        }
    }
    if out.is_empty() {
        return Err("No valid Spotify cookies were found".to_string());
    }
    Ok(out)
}

fn spotify_cookies_status(path: &Path, pairing_token: &str) -> Value {
    let (present, updated_at, bytes) = match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {
            let updated_at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            (true, updated_at, Some(meta.len()))
        }
        _ => (false, None, None),
    };
    let (cookie_count, has_auth_cookie) = if present {
        match std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        {
            Some(Value::Array(cookies)) => {
                let has_auth = cookies.iter().any(|cookie| {
                    cookie.get("name").and_then(Value::as_str) == Some("sp_dc")
                        && cookie
                            .get("value")
                            .and_then(Value::as_str)
                            .map(|v| !v.trim().is_empty())
                            .unwrap_or(false)
                });
                (cookies.len(), has_auth)
            }
            _ => (0, false),
        }
    } else {
        (0, false)
    };
    json!({
        "present": present,
        "updatedAt": updated_at,
        "bytes": bytes,
        "cookieCount": cookie_count,
        "hasAuthCookie": has_auth_cookie,
        "pairingToken": pairing_token,
    })
}

pub async fn get_spotify_cookies_handler(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let token = pairing_token(&app)?;
    Ok(Json(spotify_cookies_status(
        &app.cfg.spotify_cookies_path(),
        &token,
    )))
}

pub async fn put_spotify_cookies_handler(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SpotifyCookiesBody>,
) -> ApiResult<Json<Value>> {
    let token = pairing_token(&app)?;
    check_pairing_token(&headers, &token)?;

    let cookies = match body {
        SpotifyCookiesBody::Cookies { cookies } => {
            if !cookies.is_array() {
                return Err(ApiError::bad_request(
                    "cookies must be a JSON array of cookie objects",
                ));
            }
            let size = serde_json::to_vec(&cookies)
                .map_err(|e| ApiError::internal(format!("Could not read Spotify cookies: {e}")))?
                .len();
            if size > MAX_SPOTIFY_COOKIES_BYTES {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Spotify cookie payload is too large (maximum 256 KiB)",
                ));
            }
            parse_and_normalize_spotify_cookies(&cookies).map_err(ApiError::bad_request)?
        }
        SpotifyCookiesBody::Content { content } => {
            if content.len() > MAX_SPOTIFY_COOKIES_BYTES {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Spotify cookie payload is too large (maximum 256 KiB)",
                ));
            }
            parse_spotify_cookies_text(&content).map_err(ApiError::bad_request)?
        }
    };

    let serialized = serde_json::to_string(&cookies)
        .map_err(|e| ApiError::internal(format!("Could not serialize Spotify cookies: {e}")))?;
    if serialized.len() > MAX_SPOTIFY_COOKIES_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Spotify cookie payload is too large (maximum 256 KiB)",
        ));
    }
    let path = app.cfg.spotify_cookies_path();
    write_cookies_atomically(&path, &serialized).map_err(|e| {
        ApiError::internal(format!("Failed to save Spotify cookies: {e}"))
    })?;
    invalidate_spotify_playlist_cache();
    invalidate_spotify_home_cache();
    Ok(Json(spotify_cookies_status(&path, &token)))
}

pub async fn delete_spotify_cookies_handler(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let token = pairing_token(&app)?;
    check_pairing_token(&headers, &token)?;
    let path = app.cfg.spotify_cookies_path();
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(ApiError::internal(format!(
                "Failed to delete Spotify cookies: {e}"
            )))
        }
    }
    invalidate_spotify_playlist_cache();
    invalidate_spotify_home_cache();
    Ok(Json(spotify_cookies_status(&path, &token)))
}

static SPOTIFY_HOME_CACHE: OnceLock<Mutex<Option<(Instant, Value)>>> = OnceLock::new();
const SPOTIFY_HOME_TTL: Duration = Duration::from_secs(15 * 60);

fn invalidate_spotify_home_cache() {
    if let Some(cache) = SPOTIFY_HOME_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            *guard = None;
        }
    }
}

pub async fn spotify_home_handler(
    State(app): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let force_refresh = matches!(
        q.get("refresh").map(|s| s.as_str()),
        Some("1" | "true" | "yes")
    );
    let cookies_path = app.cfg.spotify_cookies_path();
    let has_cookies = std::fs::read_to_string(&cookies_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.as_array().cloned())
        .is_some_and(|arr| {
            arr.iter().any(|c| {
                c.get("name").and_then(Value::as_str) == Some("sp_dc")
                    && c.get("value")
                        .and_then(Value::as_str)
                        .is_some_and(|v| !v.trim().is_empty())
            })
        });

    if !has_cookies {
        return Ok(Json(json!({
            "configured": false,
            "authenticated": false,
            "profileName": null,
            "shortcuts": [],
            "sections": [],
            "cached": false,
            "fetchedAt": null,
        })));
    }

    if !probe_tool(&app.cfg.obscura_bin, &["--version"]).available {
        return Err(ApiError::unavailable(
            "Obscura browser tool is not available on this server",
        ));
    }

    let cache = SPOTIFY_HOME_CACHE.get_or_init(|| Mutex::new(None));
    if !force_refresh {
        if let Ok(guard) = cache.lock() {
            if let Some((at, payload)) = guard.as_ref() {
                if at.elapsed() < SPOTIFY_HOME_TTL {
                    let mut out = payload.clone();
                    out["cached"] = json!(true);
                    return Ok(Json(out));
                }
            }
        }
    }

    let raw = crate::obscura::fetch_spotify_home_with_cookies(&app, &cookies_path)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, e))?;

    let authenticated = raw
        .get("authenticated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let profile_name = raw
        .get("profileName")
        .and_then(Value::as_str)
        .map(|s| clip_text(s, 120));
    let shortcuts = raw
        .get("shortcuts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let sections = raw
        .get("sections")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let payload = json!({
        "configured": true,
        "authenticated": authenticated,
        "profileName": profile_name,
        "shortcuts": shortcuts,
        "sections": sections,
        "cached": false,
        "fetchedAt": now_secs(),
    });

    if !sections.is_empty() || !shortcuts.is_empty() {
        if let Ok(mut guard) = cache.lock() {
            *guard = Some((Instant::now(), payload.clone()));
        }
    }

    Ok(Json(payload))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateDownloadBody {
    pub source: String,
    pub url: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub thumbnail_url: Option<String>,
    pub downloader: Option<String>,
    pub audio_format: Option<String>,
    pub auto_match: Option<bool>,
    pub write_file_tags: Option<bool>,
    pub organize_file: Option<bool>,
}

struct StagingGuard(PathBuf);
impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub async fn create_download_handler(
    State(app): State<AppState>,
    Json(b): Json<CreateDownloadBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let source = b.source.trim().to_ascii_lowercase();
    if source != "youtube" && source != "spotify" && source != "soundcloud" {
        return Err(ApiError::bad_request(
            "source must be 'youtube', 'spotify', or 'soundcloud'",
        ));
    }

    let canonical_url = match source.as_str() {
        "youtube" => validate_youtube_url(&b.url)
            .ok_or_else(|| ApiError::bad_request("Invalid YouTube track URL"))?,
        "spotify" => validate_spotify_track_url(&b.url)
            .ok_or_else(|| ApiError::bad_request("Invalid Spotify track URL"))?,
        "soundcloud" => validate_soundcloud_track_url(&b.url)
            .ok_or_else(|| ApiError::bad_request("Invalid SoundCloud track URL"))?,
        _ => unreachable!(),
    };

    let downloader = match b.downloader.as_deref().map(str::trim) {
        Some(d) if !d.is_empty() => {
            let low = d.to_ascii_lowercase();
            if low != "yt-dlp" && low != "spotdl" {
                return Err(ApiError::bad_request("downloader must be 'yt-dlp' or 'spotdl'"));
            }
            if source == "youtube" && low != "yt-dlp" {
                return Err(ApiError::bad_request("YouTube downloads require 'yt-dlp'"));
            }
            if source == "soundcloud" && low != "yt-dlp" {
                return Err(ApiError::bad_request(
                    "SoundCloud downloads require 'yt-dlp'",
                ));
            }
            low
        }
        _ => if source == "spotify" { "spotdl".to_string() } else { "yt-dlp".to_string() },
    };

    let source_title = b.title.trim();
    if source_title.is_empty() || source_title.chars().count() > 300 {
        return Err(ApiError::bad_request("title must be 1-300 characters"));
    }
    let source_artist = b.artist.as_deref().map(str::trim).unwrap_or("").to_string();
    let source_album = b
        .album
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let thumbnail_url = b
        .thumbnail_url
        .as_deref()
        .map(str::trim)
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(str::to_string);

    if !app.storage.is_writable(&app).await {
        return Err(ApiError::conflict(
            "Music library is not writable; cannot save downloaded tracks",
        ));
    }

    let (default_fmt, default_auto_match, default_organize, spotify_id, spotify_secret) = {
        let conn = app.db.lock().unwrap();
        if !providers::is_enabled(&conn, &downloader) {
            return Err(ApiError::bad_request(format!(
                "Provider '{downloader}' is currently disabled in Providers"
            )));
        }
        let fmt = db::get_setting(&conn, "downloadFormat").unwrap_or_else(|| "mp3".to_string());
        let am = db::get_bool(&conn, "autoMatchDownloads", true);
        let org = db::get_bool(&conn, "organizeDownloads", true);
        let sid = db::get_setting(&conn, "spotifyClientId")
            .filter(|s| !s.trim().is_empty())
            .or_else(|| app.cfg.spotify_client_id.clone());
        let ssec = db::get_setting(&conn, "spotifyClientSecret")
            .filter(|s| !s.trim().is_empty())
            .or_else(|| app.cfg.spotify_client_secret.clone());
        (fmt, am, org, sid, ssec)
    };

    let audio_format = b
        .audio_format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_fmt)
        .to_ascii_lowercase();
    if !is_allowed_format(&audio_format) {
        return Err(ApiError::bad_request(format!(
            "Unsupported audioFormat '{audio_format}' (allowed: mp3, flac, opus, m4a, ogg, wav)"
        )));
    }

    let bin = if downloader == "spotdl" {
        &app.cfg.spotdl_bin
    } else {
        &app.cfg.ytdlp_bin
    };
    if !probe_tool(bin, &["--version"]).available {
        return Err(ApiError::unavailable(format!(
            "Server tool '{downloader}' ('{bin}') is not installed"
        )));
    }

    let auto_match = b.auto_match.unwrap_or(default_auto_match);
    let write_file_tags = b.write_file_tags.unwrap_or(true);
    let organize_file = b.organize_file.unwrap_or(default_organize);

    let job_json = enqueue_download(
        &app,
        EnqueueJob {
            source,
            downloader,
            canonical_url,
            title: source_title.to_string(),
            artist: source_artist,
            album: source_album,
            thumbnail: thumbnail_url,
            audio_format,
            auto_match,
            write_file_tags,
            organize_file,
            spotify_id,
            spotify_secret,
        },
    )?;

    Ok((StatusCode::ACCEPTED, Json(json!({ "job": job_json }))))
}

struct EnqueueJob {
    source: String,
    downloader: String,
    canonical_url: String,
    title: String,
    artist: String,
    album: Option<String>,
    thumbnail: Option<String>,
    audio_format: String,
    auto_match: bool,
    write_file_tags: bool,
    organize_file: bool,
    spotify_id: Option<String>,
    spotify_secret: Option<String>,
}

/// Insert a queued job row and spawn the existing per-track worker.
fn enqueue_download(app: &AppState, spec: EnqueueJob) -> ApiResult<Value> {
    let EnqueueJob {
        source,
        downloader,
        canonical_url,
        title,
        artist,
        album,
        thumbnail,
        audio_format,
        auto_match,
        write_file_tags,
        organize_file,
        spotify_id,
        spotify_secret,
    } = spec;

    let job_id = Uuid::new_v4().to_string();
    let now = now_secs();
    {
        let conn = app.db.lock().unwrap();
        conn.execute(
            "INSERT INTO download_jobs(
                id, source, downloader, source_url, source_title, source_artist, source_album,
                thumbnail_url, audio_format, status, stage_message, created_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,'queued','Waiting in queue',?10,?10)",
            params![
                job_id,
                source,
                downloader,
                canonical_url,
                title,
                artist,
                album,
                thumbnail,
                audio_format,
                now
            ],
        )?;
    }

    let job_json = {
        let conn = app.db.lock().unwrap();
        fetch_job(&conn, &job_id)?
    };

    let app_bg = app.clone();
    tokio::spawn(async move {
        let ctx = JobRunContext {
            job_id,
            source,
            downloader,
            canonical_url,
            source_title: title,
            source_artist: artist,
            source_album: album,
            thumbnail_url: thumbnail,
            audio_format,
            auto_match,
            write_file_tags,
            organize_file,
            spotify_id,
            spotify_secret,
        };
        run_download_job(app_bg, ctx).await;
    });

    Ok(job_json)
}

fn playlist_track_identity(source: PlaylistSource, url: &str) -> Option<String> {
    match source {
        PlaylistSource::YouTube => validate_youtube_url(url),
        PlaylistSource::Spotify => validate_spotify_track_url(url),
        PlaylistSource::SoundCloud => validate_soundcloud_track_url(url).map(|mut canonical| {
            if canonical.starts_with("https://api-v2.soundcloud.com/tracks/") {
                // The numeric ID identifies the track regardless of access token.
                if let Some(query) = canonical.find('?') {
                    canonical.truncate(query);
                }
            }
            canonical
        }),
    }
}

fn existing_playlist_tracks(app: &AppState, source: PlaylistSource) -> ApiResult<HashMap<String, i64>> {
    let rows = db::linked_download_sources(&app.db.lock().unwrap(), source.as_str())?;
    let mut existing = HashMap::new();
    for (url, track_id) in rows {
        if let Some(key) = playlist_track_identity(source, &url) {
            existing.entry(key).or_insert(track_id);
        }
    }
    Ok(existing)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewPlaylistBody {
    pub url: String,
}

/// Read-only playlist preview; safe on a read-only library.
pub async fn preview_playlist_handler(
    State(app): State<AppState>,
    Json(b): Json<PreviewPlaylistBody>,
) -> ApiResult<Json<Value>> {
    let playlist = parse_playlist_url(&b.url).map_err(ApiError::bad_request)?;
    let mut expanded = match playlist.source {
        PlaylistSource::Spotify => expand_spotify_playlist(&app, &playlist.id).await?,
        PlaylistSource::YouTube | PlaylistSource::SoundCloud => {
            if !probe_tool(&app.cfg.ytdlp_bin, &["--version"]).available {
                return Err(ApiError::unavailable(format!(
                    "Server tool 'yt-dlp' ('{}') is not installed",
                    app.cfg.ytdlp_bin
                )));
            }
            match playlist.source {
                PlaylistSource::YouTube => expand_youtube_playlist(&app, &playlist.canonical_url).await?,
                PlaylistSource::SoundCloud => expand_soundcloud_playlist(&app, &playlist.canonical_url).await?,
                PlaylistSource::Spotify => unreachable!(),
            }
        }
    };
    if expanded.entries.is_empty() {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "Playlist is empty or could not be expanded",
        ));
    }
    if playlist.source == PlaylistSource::Spotify {
        let playlist_cover = expanded.thumbnail.clone();
        hydrate_spotify_thumbnails(&app, &mut expanded.entries, playlist_cover.as_deref()).await;
    }
    let source = playlist.source.as_str();
    let downloader = playlist.source.downloader();
    let existing = existing_playlist_tracks(&app, playlist.source)?;
    let tracks: Vec<Value> = expanded
        .entries
        .iter()
        .enumerate()
        .map(|(idx, e)| {
            let mut track = json!({
                "index": idx + 1,
                "url": e.canonical_url,
                "title": e.title,
                "artist": e.artist,
                "durationSecs": e.duration_secs,
                "thumbnailUrl": e.thumbnail,
                "previewUrl": e.preview_url,
                "source": source,
                "downloader": downloader,
            });
            if let Some(track_id) = playlist_track_identity(playlist.source, &e.canonical_url)
                .and_then(|key| existing.get(&key))
            {
                track["existingTrackId"] = json!(track_id);
            }
            track
        })
        .collect();
    Ok(Json(json!({
        "playlist": {
            "name": expanded.name,
            "source": source,
            "downloader": downloader,
            "url": playlist.canonical_url,
            "thumbnailUrl": expanded.thumbnail,
            "count": expanded.entries.len(),
            "totalCount": expanded.total_count,
            "truncated": expanded.truncated,
            "authenticated": expanded.authenticated,
        },
        "tracks": tracks,
    })))
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistTrackInput {
    pub url: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub thumbnail_url: Option<String>,
    pub downloader: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePlaylistDownloadBody {
    pub url: String,
    pub audio_format: Option<String>,
    pub auto_match: Option<bool>,
    pub write_file_tags: Option<bool>,
    pub organize_file: Option<bool>,
    /// Pre-resolved track selection (skips re-scraping the playlist).
    pub tracks: Option<Vec<PlaylistTrackInput>>,
    pub playlist_name: Option<String>,
    /// URLs to keep from a freshly expanded playlist.
    pub selected_urls: Option<Vec<String>>,
}

struct PreparedEntry {
    canonical_url: String,
    title: String,
    artist: String,
    thumbnail: Option<String>,
    downloader: String,
}

fn safe_http_url(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(str::to_string)
}

fn ensure_provider_enabled(app: &AppState, downloader: &str) -> ApiResult<()> {
    let conn = app.db.lock().unwrap();
    if !providers::is_enabled(&conn, downloader) {
        return Err(ApiError::bad_request(format!(
            "Provider '{downloader}' is currently disabled in Providers"
        )));
    }
    Ok(())
}

fn ensure_downloader_ready(app: &AppState, downloader: &str) -> ApiResult<()> {
    ensure_provider_enabled(app, downloader)?;
    let bin = if downloader == "spotdl" {
        &app.cfg.spotdl_bin
    } else {
        &app.cfg.ytdlp_bin
    };
    if !probe_tool(bin, &["--version"]).available {
        return Err(ApiError::unavailable(format!(
            "Server tool '{downloader}' ('{bin}') is not installed"
        )));
    }
    Ok(())
}

pub async fn create_playlist_download_handler(
    State(app): State<AppState>,
    Json(b): Json<CreatePlaylistDownloadBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let playlist = parse_playlist_url(&b.url).map_err(ApiError::bad_request)?;
    let source = playlist.source.as_str().to_string();
    let default_downloader = playlist.source.downloader().to_string();

    let (default_fmt, default_auto_match, default_organize, spotify_id, spotify_secret) = {
        let conn = app.db.lock().unwrap();
        let fmt = db::get_setting(&conn, "downloadFormat").unwrap_or_else(|| "mp3".to_string());
        let am = db::get_bool(&conn, "autoMatchDownloads", true);
        let org = db::get_bool(&conn, "organizeDownloads", true);
        let sid = db::get_setting(&conn, "spotifyClientId")
            .filter(|s| !s.trim().is_empty())
            .or_else(|| app.cfg.spotify_client_id.clone());
        let ssec = db::get_setting(&conn, "spotifyClientSecret")
            .filter(|s| !s.trim().is_empty())
            .or_else(|| app.cfg.spotify_client_secret.clone());
        (fmt, am, org, sid, ssec)
    };

    let audio_format = b
        .audio_format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_fmt)
        .to_ascii_lowercase();
    if !is_allowed_format(&audio_format) {
        return Err(ApiError::bad_request(format!(
            "Unsupported audioFormat '{audio_format}' (allowed: mp3, flac, opus, m4a, ogg, wav)"
        )));
    }

    let auto_match = b.auto_match.unwrap_or(default_auto_match);
    let write_file_tags = b.write_file_tags.unwrap_or(true);
    let organize_file = b.organize_file.unwrap_or(default_organize);
    let requested_name = b
        .playlist_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let direct_tracks = b.tracks.as_ref().filter(|t| !t.is_empty());
    let selected_urls = b.selected_urls.as_ref().filter(|u| !u.is_empty());

    let (playlist_name, entries): (String, Vec<PreparedEntry>) = if let Some(tracks) = direct_tracks {
        // Explicit selection: validate, dedupe, and enqueue immediately without scraping.
        if tracks.len() > MAX_PLAYLIST_TRACKS {
            return Err(ApiError::bad_request(format!(
                "At most {MAX_PLAYLIST_TRACKS} tracks can be selected at once"
            )));
        }
        let mut seen = HashSet::new();
        let mut prepared = Vec::with_capacity(tracks.len());
        for track in tracks {
            let canonical = match playlist.source {
                PlaylistSource::YouTube => validate_youtube_url(&track.url),
                PlaylistSource::Spotify => validate_spotify_track_url(&track.url),
                PlaylistSource::SoundCloud => validate_soundcloud_track_url(&track.url),
            }
            .ok_or_else(|| {
                ApiError::bad_request(format!("Invalid {} track URL: {}", source, track.url))
            })?;
            if !seen.insert(canonical.clone()) {
                continue;
            }
            let downloader = match track
                .downloader
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
            {
                Some(raw) => {
                    let low = raw.to_ascii_lowercase();
                    if low != "yt-dlp" && low != "spotdl" {
                        return Err(ApiError::bad_request(
                            "downloader must be 'yt-dlp' or 'spotdl'",
                        ));
                    }
                    if matches!(playlist.source, PlaylistSource::YouTube | PlaylistSource::SoundCloud)
                        && low != "yt-dlp"
                    {
                        let label = if playlist.source == PlaylistSource::YouTube {
                            "YouTube"
                        } else {
                            "SoundCloud"
                        };
                        return Err(ApiError::bad_request(format!("{label} tracks require 'yt-dlp'")));
                    }
                    low
                }
                None => default_downloader.clone(),
            };
            prepared.push(PreparedEntry {
                canonical_url: canonical,
                title: entry_title(track.title.as_deref()),
                artist: entry_artist(track.artist.as_deref()),
                thumbnail: safe_http_url(track.thumbnail_url.as_deref()),
                downloader,
            });
        }
        if prepared.is_empty() {
            return Err(ApiError::bad_request("No valid tracks were selected"));
        }
        (
            requested_name.unwrap_or_else(|| "Selected Tracks".to_string()),
            prepared,
        )
    } else {
        // Expansion path: respects the existing tool/provider requirements.
        ensure_downloader_ready(&app, &default_downloader)?;
        let expanded = match playlist.source {
            PlaylistSource::Spotify => expand_spotify_playlist(&app, &playlist.id).await?,
            PlaylistSource::YouTube => expand_youtube_playlist(&app, &playlist.canonical_url).await?,
            PlaylistSource::SoundCloud => expand_soundcloud_playlist(&app, &playlist.canonical_url).await?,
        };
        if expanded.entries.is_empty() {
            return Err(ApiError::new(
                StatusCode::BAD_GATEWAY,
                "Playlist is empty or could not be expanded",
            ));
        }
        let mut prepared: Vec<PreparedEntry> = expanded
            .entries
            .into_iter()
            .map(|e| PreparedEntry {
                canonical_url: e.canonical_url,
                title: e.title,
                artist: e.artist,
                thumbnail: e.thumbnail,
                downloader: default_downloader.clone(),
            })
            .collect();
        if let Some(urls) = selected_urls {
            let wanted: HashSet<String> = urls
                .iter()
                .filter_map(|u| match playlist.source {
                    PlaylistSource::YouTube => validate_youtube_url(u),
                    PlaylistSource::Spotify => validate_spotify_track_url(u),
                    PlaylistSource::SoundCloud => validate_soundcloud_track_url(u),
                })
                .collect();
            prepared.retain(|e| wanted.contains(&e.canonical_url));
            if prepared.is_empty() {
                return Err(ApiError::bad_request(
                    "None of the selected tracks were found in the playlist",
                ));
            }
        }
        let name = requested_name.unwrap_or(expanded.name);
        (name, prepared)
    };

    let existing = existing_playlist_tracks(&app, playlist.source)?;
    let requested_count = entries.len();
    let entries: Vec<_> = entries
        .into_iter()
        .filter(|entry| {
            !playlist_track_identity(playlist.source, &entry.canonical_url)
                .is_some_and(|key| existing.contains_key(&key))
        })
        .collect();
    let skipped_count = requested_count - entries.len();

    if !entries.is_empty() && !app.storage.is_writable(&app).await {
        return Err(ApiError::conflict(
            "Music library is not writable; cannot save downloaded tracks",
        ));
    }
    if direct_tracks.is_some() {
        let downloaders: HashSet<_> = entries.iter().map(|e| e.downloader.as_str()).collect();
        for downloader in downloaders {
            ensure_provider_enabled(&app, downloader)?;
        }
    }

    let album = Some(playlist_name.clone());
    let mut jobs = Vec::with_capacity(entries.len());
    for entry in entries {
        jobs.push(enqueue_download(
            &app,
            EnqueueJob {
                source: source.clone(),
                downloader: entry.downloader,
                canonical_url: entry.canonical_url,
                title: entry.title,
                artist: entry.artist,
                album: album.clone(),
                thumbnail: entry.thumbnail,
                audio_format: audio_format.clone(),
                auto_match,
                write_file_tags,
                organize_file,
                spotify_id: spotify_id.clone(),
                spotify_secret: spotify_secret.clone(),
            },
        )?);
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "playlist": {
                "source": source,
                "name": playlist_name,
                "count": jobs.len(),
                "skippedCount": skipped_count,
            },
            "jobs": jobs,
        })),
    ))
}

struct JobRunContext {
    job_id: String,
    source: String,
    downloader: String,
    canonical_url: String,
    source_title: String,
    source_artist: String,
    source_album: Option<String>,
    thumbnail_url: Option<String>,
    audio_format: String,
    auto_match: bool,
    write_file_tags: bool,
    organize_file: bool,
    spotify_id: Option<String>,
    spotify_secret: Option<String>,
}

fn set_job_stage(conn: &Connection, id: &str, status: &str, msg: &str) {
    let _ = conn.execute(
        "UPDATE download_jobs SET status = ?1, stage_message = ?2, updated_at = ?3 WHERE id = ?4",
        params![status, msg, now_secs(), id],
    );
}

fn fail_job(conn: &Connection, id: &str, err: &str) {
    let clipped: String = err.trim().chars().take(600).collect();
    let _ = conn.execute(
        "UPDATE download_jobs SET status = 'failed', stage_message = 'Failed', error = ?1, updated_at = ?2 WHERE id = ?3",
        params![clipped, now_secs(), id],
    );
}

fn find_staging_files(dir: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let mut audio: Option<PathBuf> = None;
    let mut info_json: Option<PathBuf> = None;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            if scanner::is_audio(&p) && audio.is_none() {
                audio = Some(p);
            } else if p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.ends_with(".info.json"))
                .unwrap_or(false)
                && info_json.is_none()
            {
                info_json = Some(p);
            }
        }
    }
    (audio, info_json)
}

async fn unique_library_destination(app: &AppState, desired_rel: &str) -> ApiResult<String> {
    let clean = file_ops::validate_destination(app, desired_rel)?;
    let exists_db = |rel: &str| -> bool {
        let conn = app.db.lock().unwrap();
        conn.query_row("SELECT EXISTS(SELECT 1 FROM tracks WHERE path = ?1)", params![rel], |r| r.get(0))
            .unwrap_or(false)
    };
    if !app.storage.exists(app, &clean).await.unwrap_or(true) && !exists_db(&clean) {
        return Ok(clean);
    }
    let (base, ext) = clean.rsplit_once('.').unwrap_or((&clean, ""));
    for idx in 2..=99 {
        let cand_rel = if ext.is_empty() {
            format!("{base} ({idx})")
        } else {
            format!("{base} ({idx}).{ext}")
        };
        if let Ok(cand) = file_ops::validate_destination(app, &cand_rel) {
            if !app.storage.exists(app, &cand).await.unwrap_or(true) && !exists_db(&cand) {
                return Ok(cand);
            }
        }
    }
    Err(ApiError::conflict("Could not allocate a unique filename in library"))
}

async fn run_download_job(app: AppState, ctx: JobRunContext) {
    let Ok(_permit) = app.download_sem.acquire().await else {
        let conn = app.db.lock().unwrap();
        fail_job(&conn, &ctx.job_id, "Download queue unavailable");
        return;
    };

    // The job may have been cancelled while waiting for a semaphore permit. Only
    // resume rows that are still queued/downloading; a missing row exits silently.
    {
        let conn = app.db.lock().unwrap();
        match conn.query_row(
            "SELECT status FROM download_jobs WHERE id = ?1",
            params![ctx.job_id],
            |r| r.get::<_, String>(0),
        ) {
            Ok(status) if matches!(status.as_str(), "queued" | "downloading") => {}
            Ok(_) => return,
            Err(rusqlite::Error::QueryReturnedNoRows) => return,
            Err(_) => {} // Fail open: proceed as before if the lookup itself fails.
        }
    }

    let staging = app.cfg.downloads_staging_dir().join(&ctx.job_id);
    if let Err(e) = std::fs::create_dir_all(&staging) {
        let conn = app.db.lock().unwrap();
        fail_job(&conn, &ctx.job_id, &format!("Could not create staging directory: {e}"));
        return;
    }
    let _staging_guard = StagingGuard(staging.clone());

    {
        let conn = app.db.lock().unwrap();
        set_job_stage(
            &conn,
            &ctx.job_id,
            "downloading",
            &format!("Downloading via {} ({})", ctx.downloader, ctx.audio_format.to_ascii_uppercase()),
        );
    }

    let dl_res = if ctx.downloader == "yt-dlp" {
        run_ytdlp_process(&app, &staging, &ctx).await
    } else {
        run_spotdl_process(&app, &staging, &ctx).await
    };
    if let Err(err) = dl_res {
        let conn = app.db.lock().unwrap();
        fail_job(&conn, &ctx.job_id, &err);
        return;
    }

    {
        let conn = app.db.lock().unwrap();
        set_job_stage(&conn, &ctx.job_id, "importing", "Extracting metadata & importing track");
    }

    let (Some(staged_audio), info_json_path) = find_staging_files(&staging) else {
        let conn = app.db.lock().unwrap();
        fail_job(&conn, &ctx.job_id, "Downloader completed without producing an audio file");
        return;
    };

    let info_val: Value = info_json_path
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);

    let pulled = if !info_val.is_null() {
        parse_ytdlp_info_json(
            &info_val,
            &ctx.source_title,
            &ctx.source_artist,
            ctx.source_album.as_deref(),
            ctx.thumbnail_url.as_deref(),
        )
    } else {
        PulledMetadata {
            title: recognition::clean_query_text(&ctx.source_title),
            artist: if ctx.source_artist.is_empty() {
                "Unknown Artist".to_string()
            } else {
                ctx.source_artist.clone()
            },
            album_artist: if ctx.source_artist.is_empty() {
                "Unknown Artist".to_string()
            } else {
                ctx.source_artist.clone()
            },
            album: ctx
                .source_album
                .clone()
                .unwrap_or_else(|| "Unknown Album".to_string()),
            year: None,
            release_date: None,
            track_no: None,
            disc_no: None,
            genre: None,
            thumbnail_url: ctx.thumbnail_url.clone(),
        }
    };

    let parsed = match scanner::parse_file(&staging, &staged_audio) {
        Ok(p) => p,
        Err(e) => {
            let conn = app.db.lock().unwrap();
            fail_job(&conn, &ctx.job_id, &format!("Failed reading downloaded audio file: {e}"));
            return;
        }
    };

    // Merge lofty tags + downloader info.json / search metadata.
    let use_parsed_primary = ctx.downloader == "spotdl"
        && !parsed.title.is_empty()
        && parsed.artist != "Unknown Artist";

    let final_title = if use_parsed_primary {
        parsed.title.clone()
    } else if !pulled.title.trim().is_empty() {
        pulled.title.clone()
    } else {
        parsed.title.clone()
    };
    let final_artist = if use_parsed_primary {
        parsed.artist.clone()
    } else if pulled.artist != "Unknown Artist" {
        pulled.artist.clone()
    } else {
        parsed.artist.clone()
    };
    let final_album_artist = if use_parsed_primary && !parsed.album_artist.is_empty() && parsed.album_artist != "Unknown Artist" {
        parsed.album_artist.clone()
    } else if pulled.album_artist != "Unknown Artist" {
        pulled.album_artist.clone()
    } else {
        final_artist.clone()
    };
    let final_album = if use_parsed_primary && parsed.album != "Unknown Album" {
        parsed.album.clone()
    } else if pulled.album != "Unknown Album" {
        pulled.album.clone()
    } else {
        parsed.album.clone()
    };
    let final_year = parsed.year.or(pulled.year);
    let final_release_date = parsed.release_date.clone().or_else(|| pulled.release_date.clone());
    let final_track_no = parsed.track_no.or(pulled.track_no);
    let final_disc_no = parsed.disc_no.or(pulled.disc_no);
    let final_genre = parsed.genre.clone().or_else(|| pulled.genre.clone());

    let ext = staged_audio
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
        .unwrap_or(&parsed.format);

    let desired_rel = if ctx.organize_file {
        let tpl = {
            let conn = app.db.lock().unwrap();
            db::get_setting(&conn, "organizeTemplate")
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| file_ops::DEFAULT_ORGANIZE_TEMPLATE.to_string())
        };
        let meta = file_ops::OrganizeTrackMeta {
            id: 0,
            rel_path: String::new(),
            artist: final_artist.clone(),
            album_artist: final_album_artist.clone(),
            album: final_album.clone(),
            title: final_title.clone(),
            release_date: final_release_date.clone(),
            year: final_year,
            track_no: final_track_no,
            disc_no: final_disc_no,
            format: ext.to_string(),
        };
        file_ops::render_template(&tpl, &meta, ext)
    } else {
        let safe_name = file_ops::sanitize_component(&format!("{final_artist} - {final_title}"), "track");
        format!("Downloads/{safe_name}.{ext}")
    };

    let final_rel = match unique_library_destination(&app, &desired_rel).await {
        Ok(v) => v,
        Err(e) => {
            let conn = app.db.lock().unwrap();
            fail_job(&conn, &ctx.job_id, &e.message);
            return;
        }
    };

    // Audio + optional .lrc sidecar land directly in the configured library (local directory or
    // SMB share); the storage layer creates parent folders and consumes the staged files.
    let (final_size, final_mtime) = match app.storage.put_file_from_local(&app, &staged_audio, &final_rel).await {
        Ok(v) => v,
        Err(e) => {
            let conn = app.db.lock().unwrap();
            fail_job(&conn, &ctx.job_id, &format!("Failed moving downloaded track into library: {e}"));
            return;
        }
    };
    let sidecar_lrc = staged_audio.with_extension("lrc");
    if sidecar_lrc.is_file() {
        if let Some((base, _)) = final_rel.rsplit_once('.') {
            let dst_lrc = format!("{base}.lrc");
            let _ = app.storage.put_file_from_local(&app, &sidecar_lrc, &dst_lrc).await;
        }
    }

    // Resolve artwork bytes (embedded cover first, else download source thumbnail).
    let thumb_bytes = if let Some((b, _)) = &parsed.artwork {
        Some((b.clone(), "embedded"))
    } else if let Some(url) = pulled.thumbnail_url.as_deref().or(ctx.thumbnail_url.as_deref()) {
        metadata::download_image(&app, url).await.map(|b| (b, "download"))
    } else {
        None
    };

    let track_id: i64 = {
        let conn = app.db.lock().unwrap();
        let res: rusqlite::Result<i64> = (|| {
            conn.execute(
                "INSERT INTO tracks(
                    path, title, artist, album_artist, album, track_no, disc_no, year, release_date,
                    genre, duration_secs, bitrate, sample_rate, format, size_bytes, mtime_secs,
                    provider_source, recognition_status, metadata_locked, added_at
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,'unmatched',0,?18)",
                params![
                    final_rel,
                    final_title,
                    final_artist,
                    final_album_artist,
                    final_album,
                    final_track_no,
                    final_disc_no,
                    final_year,
                    final_release_date,
                    final_genre,
                    parsed.duration,
                    parsed.bitrate,
                    parsed.sample_rate,
                    parsed.format,
                    final_size,
                    final_mtime,
                    ctx.downloader,
                    now_secs()
                ],
            )?;
            Ok(conn.last_insert_rowid())
        })();
        let tid = match res {
            Ok(id) => id,
            Err(e) => {
                fail_job(&conn, &ctx.job_id, &format!("Database insert error: {e}"));
                return;
            }
        };

        if let Some((synced, plain, src)) = &parsed.lyrics {
            let _ = conn.execute(
                "UPDATE tracks SET lyrics_synced=?1, lyrics_plain=?2, lyrics_source=?3 WHERE id=?4",
                params![synced, plain, src, tid],
            );
        }
        if let Some((bytes, src)) = &thumb_bytes {
            if let Ok(art_id) = scanner::store_artwork(&conn, &app.cfg, bytes) {
                let _ = conn.execute(
                    "UPDATE tracks SET artwork_id=?1, artwork_source=?2 WHERE id=?3",
                    params![art_id, src, tid],
                );
            }
        }

        let extracted_json = serde_json::to_string(&pulled).ok();
        let _ = conn.execute(
            "UPDATE download_jobs SET track_id=?1, file_rel_path=?2, extracted_meta=?3, updated_at=?4 WHERE id=?5",
            params![tid, final_rel, extracted_json, now_secs(), ctx.job_id],
        );
        tid
    };

    if ctx.write_file_tags {
        if let Err(e) = file_ops::write_track_tags_from_db(&app, track_id).await {
            tracing::warn!("download {}: tag write failed: {}", ctx.job_id, e.message);
        }
    }

    if ctx.auto_match {
        {
            let conn = app.db.lock().unwrap();
            set_job_stage(&conn, &ctx.job_id, "matching", "Matching metadata via MusicBrainz, iTunes & Deezer");
        }
        let providers_used = {
            let conn = app.db.lock().unwrap();
            let mut p = Vec::new();
            for cand in [
                recognition::ProviderId::MusicBrainz,
                recognition::ProviderId::Itunes,
                recognition::ProviderId::Deezer,
            ] {
                if providers::is_enabled(&conn, cand.as_str()) {
                    p.push(cand);
                }
            }
            p
        };

        let query = recognition::build_search_query(&final_title, &final_artist, &final_album);
        if !query.is_empty() && !providers_used.is_empty() {
            let (candidates, _) = recognition::run_provider_search(
                &app,
                &query,
                &final_title,
                &final_artist,
                &final_album,
                Some(parsed.duration),
                &providers_used,
            )
            .await;

            if let Some(best) = candidates.first() {
                let m_score = best.score;
                let m_prov = best.provider.clone();
                if best.score >= 0.78 {
                    let opts = ApplyOptions {
                        apply_metadata: true,
                        apply_artwork: true,
                        fetch_lyrics: true,
                        write_file_tags: ctx.write_file_tags,
                        organize_file: ctx.organize_file,
                        lock_metadata: false,
                    };
                    if let Ok(applied_v) = recognition::apply_candidate(&app, track_id, best, &opts).await {
                        let new_rel = applied_v["movedTo"].as_str().map(str::to_string);
                        let conn = app.db.lock().unwrap();
                        let _ = conn.execute(
                            "UPDATE download_jobs
                             SET status = 'completed', stage_message = 'Ready', match_status = 'matched',
                                 match_score = ?1, match_provider = ?2,
                                 file_rel_path = COALESCE(?3, file_rel_path), updated_at = ?4
                             WHERE id = ?5",
                            params![m_score, m_prov, new_rel, now_secs(), ctx.job_id],
                        );
                        return;
                    }
                } else {
                    let _ = metadata::refresh_lyrics(&app, track_id, false).await;
                    let conn = app.db.lock().unwrap();
                    let _ = conn.execute("UPDATE tracks SET recognition_status = 'needs_review' WHERE id = ?1", params![track_id]);
                    let _ = conn.execute(
                        "UPDATE download_jobs
                         SET status = 'completed', stage_message = 'Ready · Needs manual match',
                             match_status = 'needs_review', match_score = ?1, match_provider = ?2, updated_at = ?3
                         WHERE id = ?4",
                        params![m_score, m_prov, now_secs(), ctx.job_id],
                    );
                    return;
                }
            }
        }

        let _ = metadata::refresh_lyrics(&app, track_id, false).await;
        let conn = app.db.lock().unwrap();
        let _ = conn.execute(
            "UPDATE download_jobs
             SET status = 'completed', stage_message = 'Ready · Unmatched', match_status = 'unmatched', updated_at = ?1
             WHERE id = ?2",
            params![now_secs(), ctx.job_id],
        );
    } else {
        let conn = app.db.lock().unwrap();
        let _ = conn.execute(
            "UPDATE download_jobs
             SET status = 'completed', stage_message = 'Ready', match_status = 'skipped', updated_at = ?1
             WHERE id = ?2",
            params![now_secs(), ctx.job_id],
        );
    }
}

async fn run_ytdlp_process(app: &AppState, staging: &Path, ctx: &JobRunContext) -> Result<(), String> {
    let target = if ctx.source == "spotify" {
        let q = recognition::build_search_query(&ctx.source_title, &ctx.source_artist, "");
        format!("ytsearch1:{}", if q.is_empty() { ctx.source_title.as_str() } else { q.as_str() })
    } else {
        ctx.canonical_url.clone()
    };

    let out_tpl = staging.join("%(id)s.%(ext)s");
    let mut cmd = tokio::process::Command::new(&app.cfg.ytdlp_bin);
    cmd.args([
        "--no-playlist",
        "--ignore-config",
        "--newline",
        "-x",
        "--audio-format",
        &ctx.audio_format,
        "--audio-quality",
        "0",
        "--add-metadata",
        "--write-info-json",
    ]);
    if matches!(ctx.audio_format.as_str(), "mp3" | "flac" | "m4a" | "opus") {
        cmd.arg("--embed-thumbnail");
    }
    if app.cfg.ffmpeg_bin != "ffmpeg" {
        cmd.arg("--ffmpeg-location").arg(&app.cfg.ffmpeg_bin);
    }
    let cookies_path = app.cfg.youtube_cookies_path();
    if cookies_path.exists() {
        cmd.arg("--cookies").arg(&cookies_path);
    }
    cmd.arg("-o").arg(&out_tpl).arg("--").arg(&target);
    cmd.stdin(Stdio::null());

    let output = tokio::time::timeout(Duration::from_secs(300), cmd.output())
        .await
        .map_err(|_| "yt-dlp download timed out after 5 minutes".to_string())?
        .map_err(|e| format!("Failed launching yt-dlp: {e}"))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(ytdlp_error_message(&err, output.status));
    }
    Ok(())
}

const YOUTUBE_COOKIE_ERROR: &str =
    "YouTube cookies expired or invalid. Re-sync them from the Hitori Cookie Sync extension.";

/// Map yt-dlp failures to actionable messages. Cookie/auth failures keep the concise public
/// message while the raw tail is retained in logs for diagnosis.
fn ytdlp_error_message<T: std::fmt::Display>(stderr: &str, status: T) -> String {
    let tail = stderr
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" | ");
    let lower = stderr.to_ascii_lowercase();
    let cookie_failure = lower.contains("cookies are no longer valid")
        || lower.contains("sign in to confirm you")
        || (lower.contains("cookie")
            && (lower.contains("expired")
                || lower.contains("invalid")
                || lower.contains("rotated")));
    if cookie_failure {
        tracing::warn!("yt-dlp cookie/auth failure ({status}): {tail}");
        return YOUTUBE_COOKIE_ERROR.to_string();
    }
    if tail.is_empty() {
        format!("yt-dlp exited with {status}")
    } else {
        format!("yt-dlp error: {tail}")
    }
}

/// spotDL 4.x can exit with status 0 even when a per-track download fails, so
/// inspect its output for known failure markers. Returns an actionable message
/// when one is present.
fn spotdl_output_error(stdout: &str, stderr: &str) -> Option<String> {
    let combined = format!("{stdout}\n{stderr}");
    let lower = combined.to_ascii_lowercase();

    if lower.contains("some youtube downloads require deno")
        || lower.contains("no supported javascript runtime")
    {
        return Some(
            "spotDL needs the Deno JavaScript runtime to download from YouTube. Install Deno on the server (or run `spotdl --download-deno` as the Hitori service user)."
                .to_string(),
        );
    }

    if lower.contains("not a bot") {
        return Some(
            "YouTube blocked the download with a bot check. Try again later, or configure a YouTube cookie file for spotDL."
                .to_string(),
        );
    }

    let provider_failure = [
        "audioprovidererror",
        "downloaderror",
        "youtube error",
        "lookuperror",
        "yt-dlp download error",
    ]
    .iter()
    .any(|marker| lower.contains(marker));
    let error_line = combined
        .lines()
        .any(|line| line.trim_start().to_ascii_lowercase().starts_with("error:"));

    if provider_failure || error_line {
        let tail = combined
            .lines()
            .rev()
            .filter(|l| !l.trim().is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");
        let tail = if tail.chars().count() > 500 {
            format!("{}...", tail.chars().take(500).collect::<String>())
        } else {
            tail
        };
        return Some(format!("spotDL download failed: {tail}"));
    }

    None
}

async fn run_spotdl_process(app: &AppState, staging: &Path, ctx: &JobRunContext) -> Result<(), String> {
    let out_tpl = staging.join("{artist} - {title}.{output-ext}");
    let mut cmd = tokio::process::Command::new(&app.cfg.spotdl_bin);
    cmd.arg("download")
        .arg(&ctx.canonical_url)
        .args(["--audio", "youtube-music", "youtube", "soundcloud", "bandcamp"])
        .arg("--output")
        .arg(&out_tpl)
        .arg("--format")
        .arg(&ctx.audio_format)
        .arg("--simple-tui")
        .arg("--print-errors");
    if ctx.audio_format == "mp3" {
        cmd.args(["--bitrate", "320k"]);
    }
    let cookies_path = app.cfg.youtube_cookies_path();
    if cookies_path.exists() {
        cmd.arg("--cookie-file").arg(&cookies_path);
    }
    if let (Some(cid), Some(csec)) = (&ctx.spotify_id, &ctx.spotify_secret) {
        cmd.arg("--client-id").arg(cid).arg("--client-secret").arg(csec);
    }
    cmd.stdin(Stdio::null());

    let output = tokio::time::timeout(Duration::from_secs(300), cmd.output())
        .await
        .map_err(|_| "spotDL download timed out after 5 minutes".to_string())?
        .map_err(|e| format!("Failed launching spotdl: {e}"))?;

    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();

    if !output.status.success() {
        let tail = stderr
            .lines()
            .chain(stdout.lines())
            .rev()
            .filter(|l| !l.trim().is_empty())
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ");
        return Err(if tail.is_empty() {
            format!("spotDL exited with {}", output.status)
        } else {
            format!("spotDL error: {tail}")
        });
    }

    if let Some(message) = spotdl_output_error(&stdout, &stderr) {
        return Err(message);
    }

    Ok(())
}

pub async fn list_downloads_handler(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let mut jobs = Vec::new();
    let mut relinks = Vec::new();
    let active_states = "('queued', 'downloading', 'importing', 'matching')";

    // Every active job is returned (oldest queue order first), so batches never hide workers.
    {
        let sql = format!(
            "{JOB_SELECT} WHERE status IN {active_states} ORDER BY created_at ASC, id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map([], |r| row_to_job_json(&conn, r))?
            .collect::<Result<Vec<_>, _>>()?;
        for (job, relink) in rows {
            jobs.push(job);
            if let Some(pair) = relink {
                relinks.push(pair);
            }
        }
    }

    // Recent finished history is bounded to avoid unbounded growth.
    {
        let sql = format!(
            "{JOB_SELECT} WHERE status IN ('completed', 'failed') \
             ORDER BY created_at DESC, id DESC LIMIT 100"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt
            .query_map([], |r| row_to_job_json(&conn, r))?
            .collect::<Result<Vec<_>, _>>()?;
        for (job, relink) in rows {
            jobs.push(job);
            if let Some(pair) = relink {
                relinks.push(pair);
            }
        }
    }

    for (job_id, tid) in relinks {
        let _ = conn.execute(
            "UPDATE download_jobs SET track_id = ?1 WHERE id = ?2",
            params![tid, job_id],
        );
    }

    let active: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM download_jobs WHERE status IN {active_states}"),
        [],
        |r| r.get(0),
    )?;
    let queued: i64 = conn.query_row(
        "SELECT COUNT(*) FROM download_jobs WHERE status = 'queued'",
        [],
        |r| r.get(0),
    )?;
    let failed: i64 = conn.query_row(
        "SELECT COUNT(*) FROM download_jobs WHERE status = 'failed'",
        [],
        |r| r.get(0),
    )?;

    Ok(Json(json!({
        "jobs": jobs,
        "counts": { "active": active, "queued": queued, "failed": failed },
    })))
}

/// Safe bulk cancel: removes every still-queued row. In-flight workers are untouched.
pub async fn cancel_queued_downloads_handler(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let cancelled = conn.execute("DELETE FROM download_jobs WHERE status = 'queued'", [])?;
    Ok(Json(json!({ "cancelled": cancelled })))
}

pub async fn get_download_handler(
    State(app): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let job = fetch_job(&conn, &id)?;
    Ok(Json(json!({ "job": job })))
}

pub async fn delete_download_handler(
    State(app): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let status: String = conn
        .query_row("SELECT status FROM download_jobs WHERE id = ?1", params![id], |r| r.get(0))
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Download job not found"),
            other => other.into(),
        })?;
    if matches!(status.as_str(), "downloading" | "importing" | "matching") {
        return Err(ApiError::conflict("Cannot cancel a download that is already in progress"));
    }
    conn.execute("DELETE FROM download_jobs WHERE id = ?1", params![id])?;
    Ok(Json(json!({ "deleted": true, "id": id })))
}

#[cfg(test)]
mod tests {
    use super::{
        ensure_pairing_token, extract_next_data_script, parse_playlist_url,
        parse_soundcloud_playlist_json, parse_spotify_embed_entity, parse_youtube_playlist_json,
        spotdl_output_error, validate_netscape_cookies, validate_soundcloud_track_url,
        ytdlp_error_message, PlaylistSource, MAX_PLAYLIST_TRACKS, YOUTUBE_COOKIE_ERROR,
    };
    use serde_json::{json, Value};

    const NETSCAPE_LINE: &str = ".youtube.com\tTRUE\t/\tTRUE\t1893456000\tSID\tabc123";

    #[test]
    fn ytdlp_cookie_failures_map_to_actionable_message() {
        for stderr in [
            "ERROR: cookies are no longer valid\n",
            "ERROR: [youtube] abc: Sign in to confirm you're not a bot. Use --cookies for authentication.\n",
            "ERROR: YouTube said cookie has expired; rotate it\n",
        ] {
            assert_eq!(
                ytdlp_error_message(stderr, "exit status: 1"),
                YOUTUBE_COOKIE_ERROR
            );
        }
        let network = ytdlp_error_message("ERROR: unable to download: network unreachable\n", "exit status: 1");
        assert_eq!(network, "yt-dlp error: ERROR: unable to download: network unreachable");
        // SABR-only/other diagnostics stay visible when they are the actual fatal tail.
        let sabr = ytdlp_error_message("WARNING: [youtube] SABR streaming unavailable\nERROR: unable to download\n", "exit status: 1");
        assert!(sabr.contains("SABR streaming unavailable"));
    }

    #[test]
    fn pairing_token_is_generated_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("download-cookie-token.txt");
        let first = ensure_pairing_token(&path).expect("token generation should succeed");
        assert_eq!(first.len(), 32, "token should be 32 chars: {first}");
        assert!(
            first.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "token should be lowercase hex: {first}"
        );
        let second = ensure_pairing_token(&path).expect("token read should succeed");
        assert_eq!(first, second);
    }

    #[test]
    fn accepts_valid_netscape_cookie_line() {
        assert!(validate_netscape_cookies(NETSCAPE_LINE).is_ok());
        assert!(validate_netscape_cookies(&format!("# Netscape HTTP Cookie File\n{NETSCAPE_LINE}\n")).is_ok());
    }

    #[test]
    fn rejects_empty_cookie_file() {
        assert_eq!(validate_netscape_cookies("").unwrap_err(), "Cookie file is empty");
        assert_eq!(validate_netscape_cookies("  \n\t\n").unwrap_err(), "Cookie file is empty");
    }

    #[test]
    fn rejects_json_and_garbage_cookie_files() {
        for bad in [
            "{\"cookies\": [{\"name\": \"SID\", \"value\": \"abc\"}]}",
            "not a cookies file at all",
            "# only comments here\n# nothing else\n",
        ] {
            let err = validate_netscape_cookies(bad).unwrap_err();
            assert!(
                err.starts_with("Not a Netscape cookies.txt file."),
                "unexpected error for {bad:?}: {err}"
            );
        }
    }

    #[test]
    fn accepts_crlf_cookie_file() {
        let content = format!("# Netscape HTTP Cookie File\r\n{NETSCAPE_LINE}\r\n");
        assert!(validate_netscape_cookies(&content).is_ok());
    }

    #[test]
    fn validates_soundcloud_track_urls() {
        assert_eq!(
            validate_soundcloud_track_url("https://soundcloud.com/artist/track-name?si=abc").as_deref(),
            Some("https://soundcloud.com/artist/track-name")
        );
        assert_eq!(
            validate_soundcloud_track_url("https://www.soundcloud.com/artist/track-name").as_deref(),
            Some("https://soundcloud.com/artist/track-name")
        );
        assert_eq!(
            validate_soundcloud_track_url("https://on.soundcloud.com/abc123").as_deref(),
            Some("https://on.soundcloud.com/abc123")
        );
        for bad in [
            "https://soundcloud.com/search/sounds?q=daft%20punk",
            "https://soundcloud.com/discover",
            "https://soundcloud.com/you/library",
            "https://soundcloud.com/stream",
            "https://soundcloud.com/artist/sets",
            "https://soundcloud.com/artist/sets/some-playlist",
            "https://example.com/artist/track-name",
            "not a url",
        ] {
            assert_eq!(
                validate_soundcloud_track_url(bad),
                None,
                "should reject SoundCloud URL {bad}"
            );
        }
    }

    #[test]
    fn detects_missing_deno() {
        let stderr = "1/1 complete\nSome YouTube downloads require Deno. Run spotdl --download-deno or install Deno system-wide.\n";
        let err = spotdl_output_error("", stderr).expect("missing Deno should be detected");
        assert_eq!(
            err,
            "spotDL needs the Deno JavaScript runtime to download from YouTube. Install Deno on the server (or run `spotdl --download-deno` as the Hitori service user)."
        );
    }

    #[test]
    fn detects_no_supported_javascript_runtime() {
        let stderr = "No supported JavaScript runtime found.\n";
        let err = spotdl_output_error("", stderr).expect("missing JS runtime should be detected");
        assert!(err.contains("Deno JavaScript runtime"));
    }

    #[test]
    fn detects_youtube_bot_check() {
        let stderr = "ERROR: [youtube] abc: Sign in to confirm you're not a bot. Use --cookies-from-browser or --cookies for the authentication.\n";
        let err = spotdl_output_error("", stderr).expect("bot check should be detected");
        assert_eq!(
            err,
            "YouTube blocked the download with a bot check. Try again later, or configure a YouTube cookie file for spotDL."
        );
    }

    #[test]
    fn formats_audio_provider_error_tail() {
        let stdout = "1/1 complete\n";
        let stderr = "AudioProviderError: YT-DLP download error - https://music.youtube.com/watch?v=abc\n";
        let err = spotdl_output_error(stdout, stderr).expect("AudioProviderError should be detected");
        assert_eq!(
            err,
            "spotDL download failed: 1/1 complete | AudioProviderError: YT-DLP download error - https://music.youtube.com/watch?v=abc"
        );
        assert!(err.len() <= "spotDL download failed: ".len() + 500 + 3);
    }

    #[test]
    fn detects_plain_error_line() {
        let stderr = "Downloading...\nsomething happened\nError: couldn't fetch the track metadata\n";
        let err = spotdl_output_error("", stderr).expect("error line should be detected");
        assert_eq!(
            err,
            "spotDL download failed: Downloading... | something happened | Error: couldn't fetch the track metadata"
        );
    }

    #[test]
    fn clean_output_returns_none() {
        let stdout = "Downloading \"Song\"\n1/1 complete\n";
        let stderr = "";
        assert_eq!(spotdl_output_error(stdout, stderr), None);
    }

    #[test]
    fn detects_spotify_playlist_urls() {
        let r = parse_playlist_url(
            "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc123",
        )
        .unwrap();
        assert_eq!(r.source, PlaylistSource::Spotify);
        assert_eq!(r.id, "37i9dQZF1DXcBWIGoYBM5M");
        assert_eq!(
            r.canonical_url,
            "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"
        );

        let intl = parse_playlist_url(
            "https://open.spotify.com/intl-de/playlist/37i9dQZF1DXcBWIGoYBM5M",
        )
        .unwrap();
        assert_eq!(
            intl.canonical_url,
            "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"
        );
    }

    #[test]
    fn rejects_spotify_non_playlist_urls() {
        for url in [
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
            "https://open.spotify.com/album/1ATL5GLyefJaxhQzSPVrLX",
            "https://open.spotify.com/artist/0gxyHStUsqpMadRV0Di1Qt",
            "https://open.spotify.com/",
            "https://open.spotify.com/playlist/not-a-valid-id!",
        ] {
            assert!(parse_playlist_url(url).is_err(), "should reject {url}");
        }
        assert_eq!(
            parse_playlist_url("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC")
                .unwrap_err(),
            "Only playlist URLs are supported"
        );
    }

    #[test]
    fn detects_youtube_playlist_urls() {
        let watch = parse_playlist_url(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PL1234567890abcdef",
        )
        .unwrap();
        assert_eq!(watch.source, PlaylistSource::YouTube);
        assert_eq!(watch.id, "PL1234567890abcdef");
        assert_eq!(
            watch.canonical_url,
            "https://www.youtube.com/playlist?list=PL1234567890abcdef"
        );

        for url in [
            "https://youtube.com/playlist?list=OLAK5uy_kABCDEFG",
            "https://music.youtube.com/playlist?list=OLAK5uy_kABCDEFG",
            "https://youtu.be/dQw4w9WgXcQ?list=PL1234567890abcdef",
        ] {
            let r = parse_playlist_url(url).unwrap();
            assert_eq!(r.source, PlaylistSource::YouTube, "for {url}");
            assert!(r.canonical_url.starts_with("https://www.youtube.com/playlist?list="));
        }
    }

    #[test]
    fn rejects_non_playlist_youtube_urls() {
        let err = parse_playlist_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ").unwrap_err();
        assert!(err.contains("'list' parameter"), "unexpected error: {err}");

        assert!(parse_playlist_url("https://www.youtube.com/channel/UC123?list=PL123")
            .is_err());
        assert!(parse_playlist_url("https://example.com/playlist?list=PL123").is_err());
        assert!(parse_playlist_url("not a url").is_err());
        assert!(parse_playlist_url("ftp://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M")
            .is_err());
    }

    #[test]
    fn extracts_next_data_script() {
        let html = "<html><body><script id=\"__NEXT_DATA__\" type=\"application/json\">{\"a\":1}</script></body></html>";
        assert_eq!(extract_next_data_script(html), Some("{\"a\":1}"));
        assert_eq!(extract_next_data_script("<html></html>"), None);
    }

    fn spotify_embed_fixture() -> Value {
        json!({
            "props": {
                "pageProps": {
                    "state": {
                        "data": {
                            "entity": {
                                "name": "My Playlist",
                                "coverArt": {
                                    "sources": [{ "url": "https://i.scdn.co/image/cover.jpg" }]
                                },
                                "trackList": [
                                    {
                                        "uri": "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
                                        "title": "Never Gonna Give You Up",
                                        "subtitle": "Rick Astley",
                                        "isPlayable": true
                                    },
                                    {
                                        "uri": "spotify:track:11dFghVXANMlKmJXsNCbNl",
                                        "title": "Duplicate",
                                        "subtitle": "Someone",
                                        "isPlayable": true
                                    },
                                    {
                                        "uri": "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
                                        "title": "Same track again",
                                        "subtitle": "Rick Astley",
                                        "isPlayable": true
                                    },
                                    {
                                        "uri": "spotify:track:0VjIjW4GlUZAMYd2vXMi3b",
                                        "title": "Unplayable",
                                        "subtitle": "Nobody",
                                        "isPlayable": false
                                    },
                                    {
                                        "uri": "spotify:local:abc",
                                        "title": "Local file",
                                        "subtitle": "Nobody",
                                        "isPlayable": true
                                    }
                                ]
                            }
                        }
                    }
                }
            }
        })
    }

    #[test]
    fn parses_spotify_embed_playlist() {
        let playlist = parse_spotify_embed_entity(&spotify_embed_fixture()).unwrap();
        assert_eq!(playlist.name, "My Playlist");
        assert_eq!(playlist.entries.len(), 2);
        assert_eq!(
            playlist.entries[0].canonical_url,
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"
        );
        assert_eq!(playlist.entries[0].title, "Never Gonna Give You Up");
        assert_eq!(playlist.entries[0].artist, "Rick Astley");
        assert_eq!(
            playlist.entries[0].thumbnail.as_deref(),
            Some("https://i.scdn.co/image/cover.jpg")
        );
        assert_eq!(
            playlist.entries[1].canonical_url,
            "https://open.spotify.com/track/11dFghVXANMlKmJXsNCbNl"
        );
    }

    #[test]
    fn rejects_empty_spotify_playlist() {
        let empty = json!({
            "props": { "pageProps": { "state": { "data": { "entity": {
                "name": "Empty",
                "trackList": [
                    { "uri": "spotify:track:0VjIjW4GlUZAMYd2vXMi3b", "title": "X", "isPlayable": false }
                ]
            } } } } }
        });
        assert!(parse_spotify_embed_entity(&empty).is_err());

        let missing = json!({ "props": { "pageProps": { "state": { "data": { "entity": { "name": "No tracks" } } } } } });
        assert!(parse_spotify_embed_entity(&missing).is_err());
    }

    #[test]
    fn parses_youtube_playlist_json() {
        let v = json!({
            "title": "YT Playlist",
            "entries": [
                {
                    "id": "dQw4w9WgXcQ",
                    "title": "Song A",
                    "uploader": "Artist A",
                    "thumbnails": [
                        { "url": "https://i.ytimg.com/small.jpg" },
                        { "url": "https://i.ytimg.com/large.jpg" }
                    ]
                },
                { "id": "dQw4w9WgXcQ", "title": "Duplicate" },
                null,
                { "title": "Missing id" },
                {
                    "id": "oHg5SJYRHA0",
                    "title": "Song B",
                    "channel": "Channel B",
                    "thumbnails": []
                }
            ]
        });
        let playlist = parse_youtube_playlist_json(&v);
        assert_eq!(playlist.name, "YT Playlist");
        assert_eq!(playlist.entries.len(), 2);
        assert_eq!(
            playlist.entries[0].canonical_url,
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );
        assert_eq!(playlist.entries[0].title, "Song A");
        assert_eq!(playlist.entries[0].artist, "Artist A");
        assert_eq!(
            playlist.entries[0].thumbnail.as_deref(),
            Some("https://i.ytimg.com/large.jpg")
        );
        assert_eq!(playlist.entries[1].artist, "Channel B");
        assert_eq!(playlist.entries[1].thumbnail, None);
    }

    #[test]
    fn caps_and_dedupes_playlist_entries() {
        let mut entries = Vec::new();
        for i in 0..(MAX_PLAYLIST_TRACKS + 20) {
            entries.push(json!({
                "id": format!("{i:011}"),
                "title": format!("Track {i}"),
                "uploader": "Artist"
            }));
        }
        let playlist = parse_youtube_playlist_json(&json!({ "title": "Big", "entries": entries }));
        assert_eq!(playlist.entries.len(), MAX_PLAYLIST_TRACKS);

        let mut spotify_tracks = Vec::new();
        for i in 0..(MAX_PLAYLIST_TRACKS + 20) {
            spotify_tracks.push(json!({
                "uri": format!("spotify:track:{i:022}"),
                "title": format!("Track {i}"),
                "subtitle": "Artist",
                "isPlayable": true
            }));
        }
        let fixture = json!({
            "props": { "pageProps": { "state": { "data": { "entity": {
                "name": "Big Spotify",
                "trackList": spotify_tracks
            } } } } }
        });
        let playlist = parse_spotify_embed_entity(&fixture).unwrap();
        assert_eq!(playlist.entries.len(), MAX_PLAYLIST_TRACKS);
    }

    #[test]
    fn soundcloud_playlist_joins_batch_metadata_by_id() {
        let playlist = json!({
            "entries": [
                { "id": "42", "url": "https://api-v2.soundcloud.com/tracks/42" },
                { "id": "23", "url": "https://soundcloud.com/uploader/second" }
            ]
        });
        let metadata = std::collections::HashMap::from([
            ("23".to_owned(), json!({ "title": "Second" })),
            ("42".to_owned(), json!({
                "title": "First",
                "permalink_url": "https://soundcloud.com/uploader/first",
                "publisher_metadata": { "artist": "Recording Artist" },
                "user": { "username": "Uploader" },
                "duration": 12345,
                "artwork_url": "https://i1.sndcdn.com/artwork.jpg"
            })),
        ]);
        let parsed = super::parse_soundcloud_playlist_entries(&playlist, &metadata).unwrap();
        let first = &parsed.entries[0];
        assert_eq!(first.canonical_url, "https://soundcloud.com/uploader/first");
        assert_eq!(first.title, "First");
        assert_eq!(first.artist, "Recording Artist");
        assert_eq!(first.duration_secs, Some(12.345));
        assert_eq!(first.thumbnail.as_deref(), Some("https://i1.sndcdn.com/artwork.jpg"));
        assert_eq!(parsed.entries[1].title, "Second");
    }

    #[test]
    fn detects_and_parses_soundcloud_playlists() {
        let r = parse_playlist_url(
            "https://www.soundcloud.com/artist-name/sets/late-night?si=abc123",
        )
        .unwrap();
        assert_eq!(r.source, PlaylistSource::SoundCloud);
        assert_eq!(r.canonical_url, "https://soundcloud.com/artist-name/sets/late-night");

        let priv_r = parse_playlist_url(
            "https://soundcloud.com/artist-name/sets/late-night/s-secret123",
        )
        .unwrap();
        assert_eq!(priv_r.source, PlaylistSource::SoundCloud);
        assert_eq!(
            priv_r.canonical_url,
            "https://soundcloud.com/artist-name/sets/late-night/s-secret123"
        );

        let short_r = parse_playlist_url("https://on.soundcloud.com/abcXYZ").unwrap();
        assert_eq!(short_r.source, PlaylistSource::SoundCloud);
        assert_eq!(short_r.canonical_url, "https://on.soundcloud.com/abcXYZ");

        assert!(parse_playlist_url("https://soundcloud.com/artist-name/single-track").is_err());
        assert!(parse_playlist_url("https://soundcloud.com/artist-name/sets").is_err());

        let parsed = parse_soundcloud_playlist_json(&json!({
            "title": "SC Set",
            "uploader": "Set Creator",
            "entries": [
                {
                    "webpage_url": "https://soundcloud.com/artist-name/track-one?in=foo",
                    "title": "Track One",
                    "duration": 195.0,
                    "thumbnails": [{ "url": "https://i1.sndcdn.com/art-one.jpg" }]
                },
                {
                    "webpage_url": "https://soundcloud.com/artist-name/track-one",
                    "title": "Duplicate Track One"
                },
                {
                    "webpage_url": "https://soundcloud.com/discover",
                    "title": "Bad Route"
                }
            ]
        }))
        .unwrap();
        assert_eq!(parsed.name, "SC Set");
        assert_eq!(parsed.entries.len(), 1);
        assert_eq!(parsed.entries[0].canonical_url, "https://soundcloud.com/artist-name/track-one");
        assert_eq!(parsed.entries[0].artist, "Unknown Artist");
        assert_eq!(parsed.thumbnail.as_deref(), Some("https://i1.sndcdn.com/art-one.jpg"));

        assert!(parse_soundcloud_playlist_json(&json!({ "title": "Single Track" })).is_err());
    }
}

