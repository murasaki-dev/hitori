use crate::{config::Config, error::{ApiError, ApiResult}, providers, state::AppState};
use axum::{
    extract::{Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
};
use uuid::Uuid;

pub fn default_kind_track() -> String {
    "track".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchResult {
    pub source: String,
    pub id: String,
    pub url: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
    pub thumbnail_url: Option<String>,
    pub published: Option<String>,
    pub downloader: String,
    pub explicit: Option<bool>,
    #[serde(default = "default_kind_track")]
    pub kind: String,
    pub track_count: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolStatus {
    pub available: bool,
    pub command: String,
    pub version: Option<String>,
}

static TOOL_CACHE: OnceLock<Mutex<HashMap<String, (Instant, ToolStatus)>>> = OnceLock::new();

pub fn probe_tool(cmd: &str, args: &[&str]) -> ToolStatus {
    let cache_key = format!("{cmd}\x00{}", args.join("\x00"));
    let cache = TOOL_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some((ts, cached)) = guard.get(&cache_key) {
            if ts.elapsed() < Duration::from_secs(30) {
                return cached.clone();
            }
        }
    }

    let status = match std::process::Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            let err_text = String::from_utf8_lossy(&out.stderr);
            let version = text
                .lines()
                .chain(err_text.lines())
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(|l| l.chars().take(120).collect::<String>());
            ToolStatus {
                available: true,
                command: cmd.to_string(),
                version,
            }
        }
        _ => ToolStatus {
            available: false,
            command: cmd.to_string(),
            version: None,
        },
    };

    if let Ok(mut guard) = cache.lock() {
        guard.insert(cache_key, (Instant::now(), status.clone()));
    }
    status
}

pub fn tools_status(cfg: &Config, library_writable: bool) -> Value {
    let obscura = probe_tool(&cfg.obscura_bin, &["--version"]);
    let ytdlp = probe_tool(&cfg.ytdlp_bin, &["--version"]);
    let spotdl = probe_tool(&cfg.spotdl_bin, &["--version"]);
    let ffmpeg = probe_tool(&cfg.ffmpeg_bin, &["-version"]);
    json!({
        "obscura": obscura,
        "ytdlp": ytdlp,
        "spotdl": spotdl,
        "ffmpeg": ffmpeg,
        "libraryWritable": library_writable,
    })
}

pub async fn tools_handler(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let cfg = app.cfg.clone();
    let writable = app.storage.is_writable(&app).await;
    let v = tokio::task::spawn_blocking(move || tools_status(&cfg, writable))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(v))
}

const YOUTUBE_SEARCH_JS: &str = r#"(() => {
  const search = globalThis.ytInitialData?.contents?.twoColumnSearchResultsRenderer;
  const results = search?.primaryContents?.sectionListRenderer?.contents
    || globalThis.ytInitialData?.contents?.sectionListRenderer?.contents;
  if (!Array.isArray(results)) return { available: false, items: [] };
  const items = [], ids = new Set();
  const text = v => v?.content || v?.simpleText || v?.runs?.map(r => r.text).join('') || '';
  const promoted = /^(?:ad(?:Slot|Placement|Video|Display|Badge)|.*(?:promoted|sponsored|inFeedAd|inlineAd)|displayAd|searchPyv|inStreamAd)/i;
  for (const section of results) {
    for (const row of section.itemSectionRenderer?.contents || []) {
      const card = row.videoRenderer || row.lockupViewModel;
      if (!card || Object.keys(card).some(k => promoted.test(k))) continue;
      const endpoint = (card.navigationEndpoint || card.rendererContext?.commandContext?.onTap?.innertubeCommand)?.watchEndpoint;
      const id = card.videoId || endpoint?.videoId;
      if (!/^[A-Za-z0-9_-]{11}$/.test(id || '') || ids.has(id)) continue;
      const title = card.metadata?.lockupMetadataViewModel?.title?.content || text(card.title);
      if (!title || !title.trim()) continue;
      ids.add(id);
      const thumbs = card.thumbnail?.thumbnails || card.contentImage?.thumbnailViewModel?.image?.sources || [];
      const bestThumb = thumbs.length ? thumbs[thumbs.length - 1]?.url : null;
      items.push({
        id,
        title: title.trim(),
        channel: text(card.ownerText || card.shortBylineText).trim(),
        durationText: text(card.lengthText).trim(),
        published: text(card.publishedTimeText).trim() || null,
        thumbnailUrl: typeof bestThumb === 'string' ? bestThumb.replace(/^\/\//, 'https://') : null,
      });
      if (items.length >= 16) return { available: true, items };
    }
  }
  return { available: true, items };
})()"#;

const SPOTIFY_SEARCH_JS: &str = r#"(() => {
  const rows = Array.from(document.querySelectorAll('[data-testid="tracklist-row"], [role="row"]'));
  const items = [], ids = new Set();
  for (const row of rows) {
    const trackLink = row.querySelector('a[href*="/track/"]');
    if (!trackLink) continue;
    const href = trackLink.getAttribute('href') || '';
    const m = href.match(/\/track\/([A-Za-z0-9]{16,32})/);
    if (!m) continue;
    const id = m[1];
    if (ids.has(id)) continue;
    const title = (trackLink.textContent || '').trim();
    if (!title) continue;
    ids.add(id);
    const artists = [];
    const seenArtists = new Set();
    for (const a of row.querySelectorAll('a[href*="/artist/"]')) {
      const name = (a.textContent || '').trim();
      if (name && !seenArtists.has(name)) {
        seenArtists.add(name);
        artists.push(name);
      }
    }
    const albumLink = row.querySelector('a[href*="/album/"]');
    const album = albumLink ? (albumLink.textContent || '').trim() : '';
    const img = row.querySelector('img[src*="scdn.co"], img[src]');
    const thumb = img ? img.getAttribute('src') : null;
    const lines = (row.innerText || '').split('\n').map(s => s.trim()).filter(Boolean);
    const dur = lines.slice().reverse().find(l => /^\d+:\d{2}(?::\d{2})?$/.test(l)) || '';
    const explicit = !!row.querySelector('[aria-label="Explicit"]') || lines.includes('E');
    items.push({
      id,
      title,
      artist: artists.join(', '),
      album: album || null,
      durationText: dur,
      thumbnailUrl: thumb || null,
      explicit,
    });
    if (items.length >= 16) break;
  }
  return { available: rows.length > 0, items };
})()"#;

const SOUNDCLOUD_SEARCH_JS: &str = r#"(() => {
  const RESERVED = new Set(['search','discover','you','stream','feed','upload','charts','tags','pages','imprint','terms-of-use','cookies','settings','notifications','messages','people','albums','sets','tracks','playlists','stations','checkout','getstarted','company','download','jobs','marketplace','mobile','pro','creators','community','about','legal','help','support']);
  const RESERVED_SLUGS = new Set(['sets','likes','tracks','albums','reposts','comments','spotlight','popular-tracks','followers','following']);
  const trackPath = (raw) => {
    let url;
    try { url = new URL(raw, 'https://soundcloud.com'); } catch { return null; }
    const host = (url.hostname || '').toLowerCase();
    const segs = url.pathname.split('/').filter(Boolean);
    if (segs.length === 0) return null;
    if (host === 'on.soundcloud.com') {
      if (segs.length !== 1 || !/^[A-Za-z0-9_-]{3,64}$/.test(segs[0])) return null;
      return { href: 'https://on.soundcloud.com/' + segs[0], key: 'on/' + segs[0].toLowerCase() };
    }
    if (host !== 'soundcloud.com' && host !== 'www.soundcloud.com' && host !== 'm.soundcloud.com') return null;
    if (segs.length !== 2 && !(segs.length === 3 && /^s-[A-Za-z0-9_.%-]+$/i.test(segs[2]))) return null;
    if (RESERVED.has(segs[0].toLowerCase())) return null;
    if (RESERVED_SLUGS.has(segs[1].toLowerCase())) return null;
    if (!/^[A-Za-z0-9_.%-]{1,128}$/.test(segs[0]) || !/^[A-Za-z0-9_.%-]{1,200}$/.test(segs[1])) return null;
    const suffix = segs.length === 3 ? '/' + segs[2] : '';
    return { href: 'https://soundcloud.com/' + segs[0] + '/' + segs[1] + suffix, key: (segs[0] + '/' + segs[1] + suffix).toLowerCase() };
  };
  const items = [], seen = new Set();
  let anchors = Array.from(document.querySelectorAll('.soundTitle__title[href], .searchItem__trackItem a[href], .searchItem a[href]'));
  if (!anchors.length) anchors = Array.from(document.querySelectorAll('a[href]'));
  for (const a of anchors) {
    const href = a.getAttribute('href');
    if (!href || href.startsWith('#')) continue;
    const info = trackPath(href);
    if (!info || seen.has(info.key)) continue;
    const card = a.closest('.searchItem__trackItem, .searchItem, .sound, [role="group"]') || a.parentElement;
    const titleLink = card && card.querySelector('.soundTitle__title[href]');
    const title = ((titleLink && titleLink.textContent) || a.textContent || (card && card.getAttribute('title')) || '').replace(/\s+/g, ' ').trim();
    if (!title) continue;
    const userText = card && card.querySelector('.soundTitle__usernameText, .soundTitle__username');
    const artist = (userText && userText.textContent || '').replace(/\s+/g, ' ').trim();
    let thumb = null;
    const art = card && card.querySelector('.sound__coverArt .sc-artwork[style*="background-image"], .sound__artwork .sc-artwork[style*="background-image"], .sc-artwork[style*="background-image"]');
    if (art) {
      const m = /url\(['"]?([^'")]+)/.exec(art.getAttribute('style') || '');
      if (m) thumb = m[1];
    }
    if (!thumb && card) {
      const img = card.querySelector('img[src*="sndcdn.com"], img[src]');
      if (img) thumb = img.getAttribute('src');
    }
    const time = card && card.querySelector('.soundTitle__uploadTime time, time[datetime], time');
    const published = time ? (time.getAttribute('title') || time.getAttribute('datetime') || time.textContent || '').replace(/\s+/g, ' ').trim() : '';
    seen.add(info.key);
    items.push({ href: info.href, title, artist, thumbnailUrl: thumb, published: published || null });
    if (items.length >= 16) break;
  }
  return { available: true, items };
})()"#;

const SOUNDCLOUD_PLAYLIST_SEARCH_JS: &str = r#"(() => {
  const RESERVED = new Set(['search','discover','you','stream','feed','upload','charts','tags','pages','imprint','terms-of-use','cookies','settings','notifications','messages','people','albums','sets','tracks','playlists','stations','checkout','getstarted','company','download','jobs','marketplace','mobile','pro','creators','community','about','legal','help','support']);
  const setPath = (raw) => {
    let url;
    try { url = new URL(raw, 'https://soundcloud.com'); } catch { return null; }
    const host = (url.hostname || '').toLowerCase();
    if (host !== 'soundcloud.com' && host !== 'www.soundcloud.com' && host !== 'm.soundcloud.com') return null;
    const segs = url.pathname.split('/').filter(Boolean);
    if (segs.length !== 3 && !(segs.length === 4 && /^s-[A-Za-z0-9_.%-]+$/i.test(segs[3]))) return null;
    if (RESERVED.has(segs[0].toLowerCase())) return null;
    if (segs[1].toLowerCase() !== 'sets') return null;
    if (!/^[A-Za-z0-9_.%-]{1,128}$/.test(segs[0]) || !/^[A-Za-z0-9_.%-]{1,200}$/.test(segs[2])) return null;
    const suffix = segs.length === 4 ? '/' + segs[3] : '';
    return { href: 'https://soundcloud.com/' + segs[0] + '/sets/' + segs[2] + suffix, key: (segs[0] + '/sets/' + segs[2] + suffix).toLowerCase() };
  };
  const items = [], seen = new Set();
  let anchors = Array.from(document.querySelectorAll('.soundTitle__title[href*="/sets/"], .searchItem__playlistItem a[href*="/sets/"], .searchItem a[href*="/sets/"], a[href*="/sets/"]'));
  for (const a of anchors) {
    const href = a.getAttribute('href');
    if (!href || href.startsWith('#')) continue;
    const info = setPath(href);
    if (!info || seen.has(info.key)) continue;
    const card = a.closest('.searchItem__playlistItem, .searchItem, .sound, [role="group"]') || a.parentElement;
    const titleLink = card && card.querySelector('.soundTitle__title[href*="/sets/"]');
    const title = ((titleLink && titleLink.textContent) || a.textContent || (card && card.getAttribute('title')) || '').replace(/\s+/g, ' ').trim();
    if (!title) continue;
    const userText = card && card.querySelector('.soundTitle__usernameText, .soundTitle__username');
    const artist = (userText && userText.textContent || '').replace(/\s+/g, ' ').trim();
    let thumb = null;
    const art = card && card.querySelector('.sound__coverArt .sc-artwork[style*="background-image"], .sound__artwork .sc-artwork[style*="background-image"], .sc-artwork[style*="background-image"]');
    if (art) {
      const m = /url\(['"]?([^'")]+)/.exec(art.getAttribute('style') || '');
      if (m) thumb = m[1];
    }
    if (!thumb && card) {
      const img = card.querySelector('img[src*="sndcdn.com"], img[src]');
      if (img) thumb = img.getAttribute('src');
    }
    const time = card && card.querySelector('.soundTitle__uploadTime time, time[datetime], time');
    const published = time ? (time.getAttribute('title') || time.getAttribute('datetime') || time.textContent || '').replace(/\s+/g, ' ').trim() : '';
    let countText = '';
    if (card) {
      const countEl = card.querySelector('.compactTrackList__moreLink, .sound__trackCount, .soundTitle__trackCount');
      const countRaw = (countEl && countEl.textContent) || card.innerText || '';
      const cm = countRaw.match(/(\d[\d,.]*[kKmM]?)\s*tracks?\b/i);
      if (cm) countText = cm[1];
    }
    seen.add(info.key);
    items.push({ href: info.href, title, artist, thumbnailUrl: thumb, published: published || null, countText: countText || null });
    if (items.length >= 16) break;
  }
  return { available: true, items };
})()"#;

const SPOTIFY_PLAYLIST_SEARCH_JS: &str = r#"(() => {
  const anchors = Array.from(document.querySelectorAll('a[href*="/playlist/"]'));
  const items = [], ids = new Set();
  for (const a of anchors) {
    const href = a.getAttribute('href') || '';
    const m = href.match(/\/playlist\/([A-Za-z0-9]{16,32})/);
    if (!m) continue;
    const id = m[1];
    if (ids.has(id)) continue;
    const title = (a.textContent || '').trim();
    if (!title) continue;
    const card = a.closest('[data-testid], [role="gridcell"], li') || a.parentElement;
    const img = (card || a).querySelector('img[src*="scdn.co"], img[src]');
    const thumb = img ? img.getAttribute('src') : null;
    const lines = ((card && card.innerText) || '').split('\n').map(s => s.trim()).filter(Boolean);
    let artist = '';
    for (const line of lines) {
      if (line !== title && line.length <= 80 && !/^\d+ (songs?|tracks?)/i.test(line)) {
        artist = line;
        break;
      }
    }
    ids.add(id);
    items.push({ id, title: title, artist: artist || 'Spotify', thumbnailUrl: thumb || null });
    if (items.length >= 16) break;
  }
  return { available: anchors.length > 0, items };
})()"#;

const YOUTUBE_PLAYLIST_SEARCH_JS: &str = r#"(() => {
  const search = globalThis.ytInitialData?.contents?.twoColumnSearchResultsRenderer;
  const results = search?.primaryContents?.sectionListRenderer?.contents
    || globalThis.ytInitialData?.contents?.sectionListRenderer?.contents;
  if (!Array.isArray(results)) return { available: false, items: [] };
  const items = [], ids = new Set();
  const text = v => v?.content || v?.simpleText || v?.runs?.map(r => r.text).join('') || '';
  for (const section of results) {
    for (const row of section.itemSectionRenderer?.contents || []) {
      const card = row.playlistRenderer || row.lockupViewModel;
      if (!card) continue;
      if (card.contentType && card.contentType !== 'LOCKUP_CONTENT_TYPE_PLAYLIST') continue;
      const endpoint = card.navigationEndpoint?.watchEndpoint
        || card.rendererContext?.commandContext?.onTap?.innertubeCommand?.watchEndpoint;
      const id = card.playlistId || card.contentId || endpoint?.playlistId;
      if (!/^[A-Za-z0-9_-]{12,64}$/.test(id || '') || ids.has(id)) continue;
      const title = text(card.title) || card.metadata?.lockupMetadataViewModel?.title?.content;
      if (!title || !title.trim()) continue;
      ids.add(id);
      const thumbs = card.thumbnails || card.thumbnail?.thumbnails
        || card.contentImage?.thumbnailViewModel?.image?.sources || [];
      const thumb = thumbs.length ? thumbs[thumbs.length - 1]?.url : null;
      let countText = text(card.videoCountText) || text(card.videoCountShortText);
      const metaRows = card.metadata?.lockupMetadataViewModel?.metadata?.contentMetadataViewModel?.metadataRows;
      if (Array.isArray(metaRows)) {
        for (const r of metaRows) for (const p of r.metadataParts || []) {
          const t = text(p);
          if (/videos?/i.test(t)) countText = t;
        }
      }
      items.push({
        id,
        title: title.trim(),
        channel: (text(card.shortBylineText) || text(card.longBylineText)).trim(),
        countText: countText.trim(),
        thumbnailUrl: typeof thumb === 'string' ? thumb.replace(/^\/\//, 'https://') : null,
      });
      if (items.length >= 16) return { available: true, items };
    }
  }
  return { available: true, items };
})()"#;

pub fn valid_youtube_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn valid_spotify_id(id: &str) -> bool {
    (16..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub fn parse_duration_str(s: &str) -> Option<f64> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let mut total: u64 = 0;
    for (idx, p) in parts.iter().enumerate() {
        let n: u64 = p.parse().ok()?;
        if idx > 0 && n >= 60 {
            return None;
        }
        total = total.checked_mul(60)?.checked_add(n)?;
    }
    (total > 0).then_some(total as f64)
}

pub fn parse_youtube_eval(v: &Value) -> Vec<WebSearchResult> {
    let Some(items) = v.get("items").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(|x| x.as_str()).map(str::trim) else {
            continue;
        };
        if !valid_youtube_id(id) {
            continue;
        }
        let Some(title) = item
            .get("title")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let artist = item
            .get("channel")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("YouTube")
            .to_string();
        let thumbnail_url = item
            .get("thumbnailUrl")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(str::to_string)
            .or_else(|| Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")));
        let duration_secs = item
            .get("durationText")
            .and_then(|x| x.as_str())
            .and_then(parse_duration_str);
        let published = item
            .get("published")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        out.push(WebSearchResult {
            source: "youtube".to_string(),
            id: id.to_string(),
            url: format!("https://www.youtube.com/watch?v={id}"),
            title: title.to_string(),
            artist,
            album: None,
            duration_secs,
            thumbnail_url,
            published,
            downloader: "yt-dlp".to_string(),
            explicit: None,
            kind: "track".to_string(),
            track_count: None,
        });
    }
    out
}

pub fn parse_spotify_eval(v: &Value) -> Vec<WebSearchResult> {
    let Some(items) = v.get("items").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(|x| x.as_str()).map(str::trim) else {
            continue;
        };
        if !valid_spotify_id(id) {
            continue;
        }
        let Some(title) = item
            .get("title")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let artist = item
            .get("artist")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Spotify")
            .to_string();
        let album = item
            .get("album")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let thumbnail_url = item
            .get("thumbnailUrl")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(|u| u.replace("ab67616d00004851", "ab67616d0000b273"));
        let duration_secs = item
            .get("durationText")
            .and_then(|x| x.as_str())
            .and_then(parse_duration_str);
        let explicit = item.get("explicit").and_then(|x| x.as_bool());

        out.push(WebSearchResult {
            source: "spotify".to_string(),
            id: id.to_string(),
            url: format!("https://open.spotify.com/track/{id}"),
            title: title.to_string(),
            artist,
            album,
            duration_secs,
            thumbnail_url,
            published: None,
            downloader: "spotdl".to_string(),
            explicit,
            kind: "track".to_string(),
            track_count: None,
        });
    }
    out
}

const SOUNDCLOUD_RESERVED_PATHS: &[&str] = &[
    "search",
    "discover",
    "you",
    "stream",
    "feed",
    "upload",
    "charts",
    "tags",
    "pages",
    "imprint",
    "terms-of-use",
    "cookies",
    "settings",
    "notifications",
    "messages",
    "people",
    "albums",
    "sets",
    "tracks",
    "playlists",
    "stations",
    "checkout",
    "getstarted",
    "company",
    "download",
    "jobs",
    "marketplace",
    "mobile",
    "pro",
    "creators",
    "community",
    "about",
    "legal",
    "help",
    "support",
];

const SOUNDCLOUD_RESERVED_SLUGS: &[&str] = &[
    "sets",
    "likes",
    "tracks",
    "albums",
    "reposts",
    "comments",
    "spotlight",
    "popular-tracks",
    "followers",
    "following",
];

fn valid_soundcloud_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 200
        && seg != "."
        && seg != ".."
        && seg.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
}

/// Canonicalize a SoundCloud track URL.
///
/// Accepts `soundcloud.com/<user>/<slug>` (also `www.` / `m.` hosts) and
/// `on.soundcloud.com/<code>` short links. App routes such as `/search`,
/// `/discover`, `/you`, and `/stream` are rejected.
pub fn validate_soundcloud_url(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let segs: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    if host == "on.soundcloud.com" {
        if segs.len() != 1 || !valid_soundcloud_segment(segs[0]) {
            return None;
        }
        return Some(format!("https://on.soundcloud.com/{}", segs[0]));
    }
    if host != "soundcloud.com" && host != "www.soundcloud.com" && host != "m.soundcloud.com" {
        return None;
    }
    let has_secret_token = segs.len() == 3
        && segs[2].len() > 2
        && segs[2][..2].eq_ignore_ascii_case("s-")
        && valid_soundcloud_segment(segs[2]);
    if segs.len() != 2 && !has_secret_token {
        return None;
    }
    let user = segs[0].to_ascii_lowercase();
    let slug = segs[1].to_ascii_lowercase();
    if SOUNDCLOUD_RESERVED_PATHS.contains(&user.as_str())
        || SOUNDCLOUD_RESERVED_SLUGS.contains(&slug.as_str())
        || !valid_soundcloud_segment(segs[0])
        || !valid_soundcloud_segment(segs[1])
    {
        return None;
    }
    if has_secret_token {
        Some(format!("https://soundcloud.com/{}/{}/{}", segs[0], segs[1], segs[2]))
    } else {
        Some(format!("https://soundcloud.com/{}/{}", segs[0], segs[1]))
    }
}

/// Canonicalize a SoundCloud playlist URL (`soundcloud.com/<user>/sets/<slug>` with an optional `/s-<token>`).
pub fn validate_soundcloud_playlist_url(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    if host != "soundcloud.com" && host != "www.soundcloud.com" && host != "m.soundcloud.com" {
        return None;
    }
    let segs: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    let has_secret_token = segs.len() == 4
        && segs[3].len() > 2
        && segs[3][..2].eq_ignore_ascii_case("s-")
        && valid_soundcloud_segment(segs[3]);
    if segs.len() != 3 && !has_secret_token {
        return None;
    }
    let user = segs[0].to_ascii_lowercase();
    if SOUNDCLOUD_RESERVED_PATHS.contains(&user.as_str())
        || !segs[1].eq_ignore_ascii_case("sets")
        || !valid_soundcloud_segment(segs[0])
        || !valid_soundcloud_segment(segs[2])
    {
        return None;
    }
    if has_secret_token {
        Some(format!(
            "https://soundcloud.com/{}/sets/{}/{}",
            segs[0], segs[2], segs[3]
        ))
    } else {
        Some(format!("https://soundcloud.com/{}/sets/{}", segs[0], segs[2]))
    }
}

pub fn parse_soundcloud_eval(v: &Value) -> Vec<WebSearchResult> {
    let Some(items) = v.get("items").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let Some(raw_url) = item
            .get("href")
            .or_else(|| item.get("url"))
            .and_then(|x| x.as_str())
        else {
            continue;
        };
        let Some(url) = validate_soundcloud_url(raw_url) else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let Some(title) = item
            .get("title")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let artist = item
            .get("artist")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("SoundCloud")
            .to_string();
        let thumbnail_url = item
            .get("thumbnailUrl")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(str::to_string);
        let duration_secs = item
            .get("durationText")
            .and_then(|x| x.as_str())
            .and_then(parse_duration_str);
        let published = item
            .get("published")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let id = url
            .split_once("://")
            .map(|(_, rest)| rest.to_string())
            .unwrap_or_else(|| url.clone());

        out.push(WebSearchResult {
            source: "soundcloud".to_string(),
            id,
            url,
            title: title.to_string(),
            artist,
            album: None,
            duration_secs,
            thumbnail_url,
            published,
            downloader: "yt-dlp".to_string(),
            explicit: None,
            kind: "track".to_string(),
            track_count: None,
        });
    }
    out
}

fn parse_count_text(raw: &str) -> Option<u64> {
    let t = raw.trim().to_ascii_lowercase();
    if t.is_empty() {
        return None;
    }
    let mut num = String::new();
    for ch in t.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            num.push(ch);
        } else if ch == ',' {
            continue;
        } else {
            break;
        }
    }
    let value: f64 = num.parse().ok()?;
    let multiplier = if t.contains('m') {
        1_000_000.0
    } else if t.contains('k') {
        1_000.0
    } else {
        1.0
    };
    let count = (value * multiplier).round();
    (count >= 0.0).then_some(count as u64)
}

fn valid_playlist_id(id: &str) -> bool {
    (12..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn parse_youtube_playlist_search_eval(v: &Value) -> Vec<WebSearchResult> {
    let Some(items) = v.get("items").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let Some(id) = item.get("id").and_then(|x| x.as_str()).map(str::trim) else {
            continue;
        };
        if !valid_playlist_id(id) || !seen.insert(id.to_string()) {
            continue;
        }
        let Some(title) = item
            .get("title")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let artist = item
            .get("channel")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("YouTube")
            .to_string();
        let thumbnail_url = item
            .get("thumbnailUrl")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(str::to_string);
        let track_count = item
            .get("countText")
            .and_then(|x| x.as_str())
            .and_then(parse_count_text);

        out.push(WebSearchResult {
            source: "youtube".to_string(),
            id: id.to_string(),
            url: format!("https://www.youtube.com/playlist?list={id}"),
            title: title.to_string(),
            artist,
            album: None,
            duration_secs: None,
            thumbnail_url,
            published: None,
            downloader: "yt-dlp".to_string(),
            explicit: None,
            kind: "playlist".to_string(),
            track_count,
        });
    }
    out
}

pub fn parse_soundcloud_playlist_search_eval(v: &Value) -> Vec<WebSearchResult> {
    let Some(items) = v.get("items").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let Some(raw_url) = item
            .get("href")
            .or_else(|| item.get("url"))
            .and_then(|x| x.as_str())
        else {
            continue;
        };
        let Some(url) = validate_soundcloud_playlist_url(raw_url) else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let Some(title) = item
            .get("title")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let artist = item
            .get("artist")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("SoundCloud")
            .to_string();
        let thumbnail_url = item
            .get("thumbnailUrl")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(str::to_string);
        let published = item
            .get("published")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let track_count = item
            .get("countText")
            .and_then(|x| x.as_str())
            .and_then(parse_count_text)
            .or_else(|| item.get("trackCount").and_then(|x| x.as_u64()));
        let id = url
            .split_once("://")
            .map(|(_, rest)| rest.to_string())
            .unwrap_or_else(|| url.clone());

        out.push(WebSearchResult {
            source: "soundcloud".to_string(),
            id,
            url,
            title: title.to_string(),
            artist,
            album: None,
            duration_secs: None,
            thumbnail_url,
            published,
            downloader: "yt-dlp".to_string(),
            explicit: None,
            kind: "playlist".to_string(),
            track_count,
        });
    }
    out
}

pub fn parse_spotify_playlist_search_eval(v: &Value) -> Vec<WebSearchResult> {
    let Some(items) = v.get("items").and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let Some(id) = item.get("id").and_then(|x| x.as_str()).map(str::trim) else {
            continue;
        };
        if !valid_spotify_id(id) || !seen.insert(id.to_string()) {
            continue;
        }
        let Some(title) = item
            .get("title")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let artist = item
            .get("artist")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Spotify")
            .to_string();
        let thumbnail_url = item
            .get("thumbnailUrl")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .map(str::to_string);

        out.push(WebSearchResult {
            source: "spotify".to_string(),
            id: id.to_string(),
            url: format!("https://open.spotify.com/playlist/{id}"),
            title: title.to_string(),
            artist,
            album: None,
            duration_secs: None,
            thumbnail_url,
            published: None,
            downloader: "spotdl".to_string(),
            explicit: None,
            kind: "playlist".to_string(),
            track_count: None,
        });
    }
    out
}

struct TempStorageGuard(PathBuf);
impl Drop for TempStorageGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ───────────────────────── loopback CDP / WebSocket (RFC 6455) ─────────────────────────

const SPOTIFY_CDP_HOOK: &str = r##"(() => {
  const TARGET_URI = 'spotify:playlist:__PLAYLIST_ID__';
  const cap = window.__hitoriSp = {
    auth: null,
    clientToken: null,
    fetchPlaylist: null,
    fetchPlaylistContents: null,
    fetchPlaylistContentsFallback: null,
  };
  const origFetch = window.fetch;
  window.fetch = function(input, init) {
    try {
      const url = typeof input === 'string' ? input : (input && input.url) || '';
      const headers = (init && init.headers) || (input && input.headers) || {};
      const getH = (k) => {
        if (typeof Headers !== 'undefined' && headers instanceof Headers) return headers.get(k);
        if (Array.isArray(headers)) {
          const found = headers.find((x) => Array.isArray(x) && String(x[0]).toLowerCase() === k);
          return found ? found[1] : null;
        }
        for (const key of Object.keys(headers)) {
          if (key.toLowerCase() === k) return headers[key];
        }
        return null;
      };
      const auth = getH('authorization');
      const ct = getH('client-token');
      if (auth && String(auth).startsWith('Bearer ')) cap.auth = String(auth);
      if (ct) cap.clientToken = String(ct);
      const bodyStr = init && typeof init.body === 'string' ? init.body : '';
      if (url.includes('pathfinder') && bodyStr.startsWith('{')) {
        const j = JSON.parse(bodyStr);
        const op = j && j.operationName;
        const uri = j && j.variables && j.variables.uri;
        if (op === 'fetchPlaylist' && uri === TARGET_URI && !cap.fetchPlaylist) {
          cap.fetchPlaylist = { url, bodyStr };
        } else if (op === 'fetchPlaylistContents') {
          if (uri === TARGET_URI && !cap.fetchPlaylistContents) {
            cap.fetchPlaylistContents = { url, bodyStr };
          } else if (!cap.fetchPlaylistContentsFallback) {
            cap.fetchPlaylistContentsFallback = { url, bodyStr };
          }
        }
      }
    } catch {}
    return origFetch.apply(this, arguments);
  };
})();"##;

const SPOTIFY_CDP_SCRIPT: &str = r##"(() => {
  const TARGET_URI = 'spotify:playlist:__PLAYLIST_ID__';
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const txt = el => ((el && el.textContent) || '').trim();
  const pickCover = (sources) => {
    if (!Array.isArray(sources)) return null;
    const valid = sources.filter(s => s && typeof s.url === 'string' && s.url.startsWith('https://'));
    if (!valid.length) return null;
    let best = null;
    let bestDiff = Infinity;
    for (const s of valid) {
      const w = Number(s.width || s.maxWidth || 0);
      if (w >= 200 && w <= 640) {
        const diff = Math.abs(w - 300);
        if (diff < bestDiff) { bestDiff = diff; best = s.url; }
      }
    }
    return best || valid[0].url;
  };
  return (async () => {
    const deadline = Date.now() + 15000;
    let seenTrackRowAt = 0;
    while (Date.now() < deadline) {
      const cap = window.__hitoriSp;
      const capReady = cap && cap.auth && (cap.fetchPlaylist || cap.fetchPlaylistContents || cap.fetchPlaylistContentsFallback);
      const hasAuthUi = !!document.querySelector('[data-testid="user-widget-link"], [data-testid="user-widget-avatar"], [data-testid="login-button"], [data-testid="signup-button"]');
      const hasTrackRow = !!document.querySelector('[data-testid="tracklist-row"]');
      if (capReady && (hasAuthUi || (hasTrackRow && seenTrackRowAt && Date.now() - seenTrackRowAt >= 250))) break;
      if (hasTrackRow && !seenTrackRowAt) seenTrackRowAt = Date.now();
      await sleep(200);
    }
    const cap = window.__hitoriSp;
    const hasUserMenu = !!document.querySelector('[data-testid="user-widget-link"], [data-testid="user-widget-avatar"]');
    const hasLoginBtn = !!document.querySelector('[data-testid="login-button"], [data-testid="signup-button"]');
    const authenticated = Boolean(cap && cap.auth) && (hasUserMenu || !hasLoginBtn);

    const titleEl = document.querySelector('[data-testid="entityTitle"] h1, [data-testid="playlist-page"] h1, main h1');
    let name = txt(titleEl) || ((document.querySelector('meta[property="og:title"]') || {}).content || '').trim();
    let thumbnail = ((document.querySelector('meta[property="og:image"]') || {}).content || '').trim() || null;
    const headerImg = document.querySelector(
      '[data-testid="playlist-page"] img[src*="scdn.co"], [data-testid="playlist-page"] img[src*="spotifycdn.com"], header img[src*="scdn.co"], header img[src*="spotifycdn.com"]'
    );
    if (headerImg && headerImg.getAttribute('src')) thumbnail = headerImg.getAttribute('src');

    let totalCount = 0;
    const headerMatch = (document.body.innerText || '').match(/([\d,.]+)\s+songs?/i);
    if (headerMatch) totalCount = parseInt(headerMatch[1].replace(/[,.]/g, ''), 10) || 0;
    const grid = document.querySelector('main [role="grid"]');
    const aria = grid ? parseInt(grid.getAttribute('aria-rowcount') || '0', 10) : 0;
    if (!totalCount && Number.isFinite(aria) && aria > 1) totalCount = aria - 1;

    const items = new Map();
    if (authenticated && cap && cap.auth && (cap.fetchPlaylist || cap.fetchPlaylistContents || cap.fetchPlaylistContentsFallback)) {
      const hdrs = {
        'Content-Type': 'application/json;charset=UTF-8',
        'Accept': 'application/json',
        'Authorization': cap.auth,
      };
      if (cap.clientToken) hdrs['client-token'] = cap.clientToken;

      let offset = 0;
      let pageLimit = 250;
      let retriedSmallerLimit = false;
      for (let reqCount = 0; reqCount < 60 && items.size < 5000; reqCount++) {
        const tmpl = offset === 0
          ? (cap.fetchPlaylist || cap.fetchPlaylistContents || cap.fetchPlaylistContentsFallback)
          : (cap.fetchPlaylistContents || cap.fetchPlaylistContentsFallback || cap.fetchPlaylist);
        if (!tmpl) break;
        const body = JSON.parse(tmpl.bodyStr);
        body.variables = Object.assign({}, body.variables, { uri: TARGET_URI, offset, limit: pageLimit });
        let resp;
        try {
          resp = await fetch(tmpl.url, { method: 'POST', headers: hdrs, body: JSON.stringify(body) });
        } catch {
          break;
        }
        if (!resp.ok) {
          if (pageLimit > 100 && !retriedSmallerLimit) {
            pageLimit = 100;
            retriedSmallerLimit = true;
            continue;
          }
          break;
        }
        let json;
        try { json = await resp.json(); } catch { break; }
        const pl = json && json.data && json.data.playlistV2;
        if (!pl) break;
        if (offset === 0) {
          if (pl.name && String(pl.name).trim()) name = String(pl.name).trim();
          const plImg = pickCover(pl.images && pl.images.items && pl.images.items[0] && pl.images.items[0].sources)
            || pickCover(pl.visualIdentity && pl.visualIdentity.squareCoverImage && pl.visualIdentity.squareCoverImage.image && pl.visualIdentity.squareCoverImage.image.data && pl.visualIdentity.squareCoverImage.image.data.sources);
          if (plImg) thumbnail = plImg;
        }
        const content = pl.content;
        const pageItems = Array.isArray(content && content.items) ? content.items : [];
        const reportedTotal = Number(content && content.totalCount);
        if (Number.isFinite(reportedTotal) && reportedTotal > totalCount) totalCount = reportedTotal;

        for (let idx = 0; idx < pageItems.length; idx++) {
          const item = pageItems[idx];
          const d2 = item && item.itemV2 && item.itemV2.data;
          const d3 = item && item.itemV3 && item.itemV3.data;
          const uri = String((d2 && d2.uri) || (d3 && d3.uri) || '');
          const m = uri.match(/^spotify:track:([A-Za-z0-9]{16,32})$/);
          if (!m) continue;
          const id = m[1];
          const title = String((d2 && d2.name) || (d3 && d3.identityTrait && d3.identityTrait.name) || '').trim();
          if (!title) continue;
          const d2Artists = d2 && d2.artists && Array.isArray(d2.artists.items)
            ? d2.artists.items.map(a => a && a.profile && a.profile.name)
            : null;
          const d3Artists = d3 && d3.identityTrait && d3.identityTrait.contributors && Array.isArray(d3.identityTrait.contributors.items)
            ? d3.identityTrait.contributors.items.map(a => a && a.name)
            : null;
          const artist = (d2Artists || d3Artists || []).map(s => String(s || '').trim()).filter(Boolean).join(', ');
          const d3Sec = Number(d3 && d3.consumptionExperienceTrait && d3.consumptionExperienceTrait.duration && d3.consumptionExperienceTrait.duration.seconds || 0);
          const rawMs = (d2 && d2.trackDuration && d2.trackDuration.totalMilliseconds)
            || (d2 && d2.duration && d2.duration.totalMilliseconds)
            || (d3Sec > 0 ? d3Sec * 1000 : 0);
          const durationMs = Number.isFinite(Number(rawMs)) && Number(rawMs) > 0 ? Number(rawMs) : null;
          const thumbnailUrl = pickCover(d2 && d2.albumOfTrack && d2.albumOfTrack.coverArt && d2.albumOfTrack.coverArt.sources)
            || pickCover(d3 && d3.visualIdentityTrait && d3.visualIdentityTrait.squareCoverImage && d3.visualIdentityTrait.squareCoverImage.image && d3.visualIdentityTrait.squareCoverImage.image.data && d3.visualIdentityTrait.squareCoverImage.image.data.sources);
          if (!items.has(id)) {
            items.set(id, { rowIndex: offset + idx + 1, id, title, artist, durationMs, thumbnailUrl });
          }
          if (items.size >= 5000) break;
        }

        if (pageItems.length === 0) break;
        offset += pageItems.length;
        if (totalCount > 0 && offset >= totalCount) break;
      }
      if (items.size > 0) {
        const tracks = Array.from(items.values()).sort((a, b) => a.rowIndex - b.rowIndex);
        return { authenticated, name, thumbnail, totalCount, tracks };
      }
    }

    const scope = document.querySelector('main') || document;
    const rows = Array.from(scope.querySelectorAll('[data-testid="tracklist-row"]'));
    for (const row of rows) {
      const link = row.querySelector('a[href*="/track/"]');
      const href = link ? (link.getAttribute('href') || '') : '';
      const m = href.match(/\/track\/([A-Za-z0-9]{16,32})/);
      if (!m) continue;
      const id = m[1];
      const rowHolder = row.closest('[role="row"]');
      let rowIndex = parseInt(
        row.getAttribute('aria-rowindex') || (rowHolder && rowHolder.getAttribute('aria-rowindex')) || '0',
        10
      );
      if (!Number.isFinite(rowIndex) || rowIndex <= 0) {
        const cell = row.querySelector('[aria-colindex="1"]');
        rowIndex = parseInt(txt(cell) || '0', 10);
      }
      if (!Number.isFinite(rowIndex) || rowIndex <= 0) rowIndex = items.size + 1;
      const artists = Array.from(row.querySelectorAll('a[href*="/artist/"]')).map(a => txt(a)).filter(Boolean);
      const lines = (row.innerText || '').split('\n').map(s => s.trim()).filter(Boolean);
      const durationText = lines.slice().reverse().find(l => /^(?:\d{1,2}:)?\d{1,2}:\d{2}$/.test(l)) || '';
      const img = row.querySelector('img[src*="scdn.co"], img[src*="spotifycdn.com"]');
      const rowThumb = img ? (img.getAttribute('src') || null) : null;
      if (!items.has(id)) {
        items.set(id, { rowIndex, id, title: txt(link), artist: artists.join(', '), durationText, thumbnailUrl: rowThumb });
      } else if (!items.get(id).thumbnailUrl && rowThumb) {
        items.get(id).thumbnailUrl = rowThumb;
      }
    }
    const tracks = Array.from(items.values()).sort((a, b) => a.rowIndex - b.rowIndex);
    return { authenticated, name, thumbnail, totalCount, tracks };
  })();
})()"##;

fn ws_key() -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = Uuid::new_v4().into_bytes();
    let mut out = String::with_capacity(24);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { T[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
    }
    out
}

async fn ws_send(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len < 126 {
        frame.push(0x80 | len as u8);
    } else if len <= u16::MAX as usize {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    let mask = Uuid::new_v4().into_bytes();
    frame.extend_from_slice(&mask[..4]);
    stream.write_all(&frame).await?;
    let mut masked = Vec::with_capacity(len);
    for (i, b) in payload.iter().enumerate() {
        masked.push(b ^ mask[i % 4]);
    }
    stream.write_all(&masked).await?;
    stream.flush().await
}

struct WsFrame {
    opcode: u8,
    fin: bool,
    payload: Vec<u8>,
}

async fn ws_read_frame(reader: &mut BufReader<TcpStream>) -> std::io::Result<WsFrame> {
    let mut header = [0u8; 2];
    reader.read_exact(&mut header).await?;
    let fin = header[0] & 0x80 != 0;
    let opcode = header[0] & 0x0f;
    let masked = header[1] & 0x80 != 0;
    let mut len = (header[1] & 0x7f) as u64;
    if len == 126 {
        let mut b = [0u8; 2];
        reader.read_exact(&mut b).await?;
        len = u16::from_be_bytes(b) as u64;
    } else if len == 127 {
        let mut b = [0u8; 8];
        reader.read_exact(&mut b).await?;
        len = u64::from_be_bytes(b);
    }
    if len > 64 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "WebSocket frame too large",
        ));
    }
    let mask = if masked {
        let mut m = [0u8; 4];
        reader.read_exact(&mut m).await?;
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0u8; len as usize];
    reader.read_exact(&mut payload).await?;
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    Ok(WsFrame { opcode, fin, payload })
}

async fn ws_connect(host: &str, port: u16, path: &str) -> Result<BufReader<TcpStream>, String> {
    let stream = TcpStream::connect((host, port))
        .await
        .map_err(|e| format!("CDP WebSocket connect failed: {e}"))?;
    let mut reader = BufReader::new(stream);
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {}\r\nSec-WebSocket-Version: 13\r\n\r\n",
        ws_key()
    );
    reader
        .get_mut()
        .write_all(request.as_bytes())
        .await
        .map_err(|e| format!("CDP WebSocket handshake write failed: {e}"))?;
    let mut head = Vec::with_capacity(512);
    loop {
        let mut b = [0u8; 1];
        reader
            .read_exact(&mut b)
            .await
            .map_err(|e| format!("CDP WebSocket handshake read failed: {e}"))?;
        head.push(b[0]);
        if head.ends_with(b"\r\n\r\n") {
            break;
        }
        if head.len() > 8192 {
            return Err("CDP WebSocket handshake response too large".to_string());
        }
    }
    let text = String::from_utf8_lossy(&head);
    let status = text.lines().next().unwrap_or("");
    if !status.contains("101") {
        return Err(format!("CDP WebSocket upgrade failed: {status}"));
    }
    Ok(reader)
}

struct CdpClient {
    reader: BufReader<TcpStream>,
    next_id: u64,
    fragments: Vec<u8>,
    fragmented: bool,
}

impl CdpClient {
    fn new(reader: BufReader<TcpStream>) -> Self {
        Self { reader, next_id: 0, fragments: Vec::new(), fragmented: false }
    }

    async fn next_message(&mut self) -> Result<String, String> {
        loop {
            let frame = ws_read_frame(&mut self.reader)
                .await
                .map_err(|e| format!("CDP WebSocket read failed: {e}"))?;
            match frame.opcode {
                0x8 => return Err("CDP WebSocket closed by server".to_string()),
                0x9 => {
                    ws_send(self.reader.get_mut(), 0xA, &frame.payload)
                        .await
                        .map_err(|e| format!("CDP WebSocket pong failed: {e}"))?;
                    continue;
                }
                0xA => continue,
                0x1 | 0x2 => {
                    if frame.fin {
                        return String::from_utf8(frame.payload)
                            .map_err(|_| "CDP WebSocket sent invalid UTF-8".to_string());
                    }
                    self.fragments.clear();
                    self.fragments.extend_from_slice(&frame.payload);
                    self.fragmented = true;
                }
                0x0 if self.fragmented => {
                    self.fragments.extend_from_slice(&frame.payload);
                    if frame.fin {
                        self.fragmented = false;
                        let payload = std::mem::take(&mut self.fragments);
                        return String::from_utf8(payload)
                            .map_err(|_| "CDP WebSocket sent invalid UTF-8".to_string());
                    }
                }
                _ => {}
            }
        }
    }

    async fn call(
        &mut self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
    ) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let mut message = serde_json::json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session_id {
            message["sessionId"] = Value::String(session.to_string());
        }
        ws_send(self.reader.get_mut(), 0x1, message.to_string().as_bytes())
            .await
            .map_err(|e| format!("CDP WebSocket send failed: {e}"))?;
        loop {
            let text = self.next_message().await?;
            let value: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if value.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = value.get("error") {
                return Err(format!("CDP {method} failed: {error}"));
            }
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

async fn wait_for_ready(path: &Path) -> Result<(String, u16, String), String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = tokio::fs::read_to_string(path).await {
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                let host = v.get("host").and_then(Value::as_str).unwrap_or("127.0.0.1").to_string();
                let port = v
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|p| u16::try_from(p).ok());
                let ws_path = v
                    .get("websocket_path")
                    .and_then(Value::as_str)
                    .filter(|s| s.starts_with('/'))
                    .map(str::to_string);
                if let (Some(port), Some(ws_path)) = (port, ws_path) {
                    return Ok((host, port, ws_path));
                }
            }
        }
        if Instant::now() >= deadline {
            return Err("Obscura serve did not become ready within 10s".to_string());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn run_spotify_cdp(
    host: &str,
    port: u16,
    ws_path: &str,
    playlist_id: &str,
) -> Result<Value, String> {
    let reader = ws_connect(host, port, ws_path).await?;
    let mut cdp = CdpClient::new(reader);
    let target = cdp
        .call("Target.createTarget", serde_json::json!({ "url": "about:blank" }), None)
        .await?;
    let target_id = target
        .get("targetId")
        .and_then(Value::as_str)
        .ok_or_else(|| "CDP Target.createTarget returned no targetId".to_string())?
        .to_string();
    let attached = cdp
        .call(
            "Target.attachToTarget",
            serde_json::json!({ "targetId": target_id, "flatten": true }),
            None,
        )
        .await?;
    let session_id = attached
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| "CDP Target.attachToTarget returned no sessionId".to_string())?
        .to_string();
    let hook = SPOTIFY_CDP_HOOK.replace("__PLAYLIST_ID__", playlist_id);
    let _ = cdp
        .call(
            "Page.addScriptToEvaluateOnNewDocument",
            serde_json::json!({ "source": hook }),
            Some(&session_id),
        )
        .await;
    cdp.call(
        "Page.navigate",
        serde_json::json!({ "url": format!("https://open.spotify.com/playlist/{playlist_id}") }),
        Some(&session_id),
    )
    .await?;
    let nav_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(state) = cdp
            .call(
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": "(location.hostname || '') + '|' + document.readyState",
                    "returnByValue": true
                }),
                Some(&session_id),
            )
            .await
        {
            let val = state.pointer("/result/value").and_then(Value::as_str).unwrap_or("");
            if let Some((host, ready)) = val.split_once('|') {
                if host.contains("spotify.com") && ready != "loading" {
                    break;
                }
            }
        }
        if Instant::now() >= nav_deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let script = SPOTIFY_CDP_SCRIPT.replace("__PLAYLIST_ID__", playlist_id);
    let evaluated = cdp
        .call(
            "Runtime.evaluate",
            serde_json::json!({
                "expression": script,
                "awaitPromise": true,
                "returnByValue": true
            }),
            Some(&session_id),
        )
        .await?;
    evaluated
        .pointer("/result/value")
        .cloned()
        .ok_or_else(|| "CDP Runtime.evaluate returned no playlist value".to_string())
}

/// Expand a Spotify playlist through an authenticated Obscura browser session using the
/// configured `spotify-cookies.json`. Returns the raw JS result (see `parse_spotify_cdp_playlist`).
pub async fn fetch_spotify_playlist_with_cookies(
    app: &AppState,
    playlist_id: &str,
    cookies_path: &Path,
) -> Result<Value, String> {
    let _permit = app
        .obscura_sem
        .acquire()
        .await
        .map_err(|_| "Obscura worker unavailable".to_string())?;

    let base_tmp = app.cfg.obscura_tmp_dir();
    let storage = base_tmp.join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(&storage)
        .map_err(|e| format!("Failed creating Obscura staging dir: {e}"))?;
    let _cleanup = TempStorageGuard(storage.clone());
    std::fs::copy(cookies_path, storage.join("cookies.json"))
        .map_err(|e| format!("Failed staging Spotify cookies for Obscura: {e}"))?;

    let ready_file = storage.join("obscura-ready.json");
    let mut child = tokio::process::Command::new(&app.cfg.obscura_bin)
        .arg("serve")
        .arg("--stealth")
        .arg("--storage-dir")
        .arg(&storage)
        .arg("--port")
        .arg("0")
        .arg("--ready-file")
        .arg(&ready_file)
        .arg("--quiet")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "Obscura binary '{}' is not installed on the server",
                    app.cfg.obscura_bin
                )
            } else {
                format!("Failed to launch Obscura serve: {e}")
            }
        })?;

    let outcome = async {
        let (host, port, ws_path) = wait_for_ready(&ready_file).await?;
        tokio::time::timeout(
            Duration::from_secs(75),
            run_spotify_cdp(&host, port, &ws_path, playlist_id),
        )
        .await
        .map_err(|_| "Obscura CDP playlist fetch timed out after 75s".to_string())?
    }
    .await;

    let _ = child.kill().await;
    let _ = child.wait().await;
    outcome
}

const SPOTIFY_HOME_CDP_SCRIPT: &str = r##"(() => {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const txt = (el) => ((el && el.textContent) || '').replace(/\s+/g, ' ').trim();
  const pickImg = (el) => {
    const img = el && el.querySelector('img[src*="scdn.co"], img[src*="spotifycdn.com"], img[src^="https://"]');
    return img ? (img.getAttribute('src') || null) : null;
  };
  return (async () => {
    const deadline = Date.now() + 18000;
    while (Date.now() < deadline) {
      const links = document.querySelectorAll('main a[href*="/playlist/"]');
      if (links.length >= 6) break;
      await sleep(350);
    }
    const scroller = document.querySelector('.main-view-container__scroll-node [data-overlayscrollbars-viewport]')
      || document.querySelector('.main-view-container__scroll-node')
      || document.querySelector('main')
      || document.scrollingElement;
    if (scroller) {
      for (let i = 0; i < 4; i++) {
        scroller.scrollTop = (scroller.scrollTop || 0) + 900;
        await sleep(350);
      }
      scroller.scrollTop = 0;
    }

    const userBtn = document.querySelector('[data-testid="user-widget-link"], [data-testid="user-widget-avatar"]');
    const loginBtn = document.querySelector('[data-testid="login-button"]');
    const authenticated = Boolean(userBtn) || (!loginBtn && document.querySelectorAll('main a[href*="/playlist/37i9dQZF1E"]').length > 0);
    const profileName = userBtn ? (userBtn.getAttribute('aria-label') || userBtn.getAttribute('title') || txt(userBtn) || null) : null;

    const sections = [];
    const seenGlobal = new Set();

    const extractCard = (el) => {
      const link = el.matches('a[href*="/playlist/"]') ? el : el.querySelector('a[href*="/playlist/"]');
      if (!link) return null;
      const href = link.getAttribute('href') || '';
      const m = href.match(/\/playlist\/([A-Za-z0-9]{16,32})/);
      if (!m) return null;
      const id = m[1];
      const titleEl = el.querySelector('[data-testid="card-title"], a[title], p[dir="auto"]') || link;
      const title = (titleEl && (titleEl.getAttribute('title') || txt(titleEl))) || txt(link);
      if (!title) return null;
      const subEl = el.querySelector('[data-testid="card-subtitle"], [class*="LineClamp"]:not([data-testid="card-title"])');
      let subtitle = subEl ? txt(subEl) : '';
      if (subtitle === title) subtitle = '';
      const thumbnailUrl = pickImg(el);
      return {
        id,
        url: 'https://open.spotify.com/playlist/' + id,
        title,
        subtitle,
        thumbnailUrl
      };
    };

    const main = document.querySelector('main') || document;

    // 1. Capture Spotify's top shortcut grid (Daily Mixes / Jump back in).
    const shortcuts = [];
    const shortcutNodes = main.querySelectorAll('[data-testid="shortcut-item"], [data-testid="home-page"] > section:first-of-type a[href*="/playlist/"]');
    for (const node of shortcutNodes) {
      const card = extractCard(node.closest('[data-testid="shortcut-item"]') || node);
      if (card && !seenGlobal.has('shortcut:' + card.id)) {
        seenGlobal.add('shortcut:' + card.id);
        shortcuts.push(card);
      }
      if (shortcuts.length >= 8) break;
    }

    // 2. Capture all named Spotify Home shelves.
    const shelfEls = Array.from(main.querySelectorAll('section[aria-label], [data-testid="component-shelf"]'));
    const usedShelfTitles = new Set();
    for (const shelf of shelfEls) {
      const headingEl = shelf.querySelector('h2, [data-testid="component-shelf-header"] a, [data-testid="component-shelf-header"] span');
      const title = (shelf.getAttribute('aria-label') || txt(headingEl) || '').trim();
      if (!title || usedShelfTitles.has(title.toLowerCase())) continue;

      const items = [];
      const seenShelf = new Set();
      const cards = shelf.querySelectorAll('[data-testid="card"], [role="group"], [data-testid="herocard-click-handler"]');
      const candidates = cards.length ? Array.from(cards) : Array.from(shelf.querySelectorAll('a[href*="/playlist/"]'));
      for (const node of candidates) {
        const card = extractCard(node);
        if (!card || seenShelf.has(card.id)) continue;
        seenShelf.add(card.id);
        items.push(card);
        if (items.length >= 20) break;
      }
      if (items.length > 0) {
        usedShelfTitles.add(title.toLowerCase());
        sections.push({ title, items });
      }
    }

    // Fallback: if Spotify changed shelf wrappers, gather all playlist links on the page.
    if (sections.length === 0) {
      const fallback = [];
      const seen = new Set();
      for (const a of Array.from(main.querySelectorAll('a[href*="/playlist/"]'))) {
        const card = extractCard(a.closest('div') || a);
        if (card && !seen.has(card.id)) {
          seen.add(card.id);
          fallback.push(card);
          if (fallback.length >= 30) break;
        }
      }
      if (fallback.length > 0) {
        sections.push({ title: 'Made For You', items: fallback });
      }
    }

    return { authenticated, profileName, shortcuts, sections };
  })();
})()"##;

async fn run_spotify_home_cdp(host: &str, port: u16, ws_path: &str) -> Result<Value, String> {
    let reader = ws_connect(host, port, ws_path).await?;
    let mut cdp = CdpClient::new(reader);
    let target = cdp
        .call("Target.createTarget", serde_json::json!({ "url": "about:blank" }), None)
        .await?;
    let target_id = target
        .get("targetId")
        .and_then(Value::as_str)
        .ok_or_else(|| "CDP Target.createTarget returned no targetId".to_string())?
        .to_string();
    let attached = cdp
        .call(
            "Target.attachToTarget",
            serde_json::json!({ "targetId": target_id, "flatten": true }),
            None,
        )
        .await?;
    let session_id = attached
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| "CDP Target.attachToTarget returned no sessionId".to_string())?
        .to_string();
    cdp.call(
        "Page.navigate",
        serde_json::json!({ "url": "https://open.spotify.com/" }),
        Some(&session_id),
    )
    .await?;
    let nav_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(state) = cdp
            .call(
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": "(location.hostname || '') + '|' + document.readyState",
                    "returnByValue": true
                }),
                Some(&session_id),
            )
            .await
        {
            let val = state.pointer("/result/value").and_then(Value::as_str).unwrap_or("");
            if let Some((h, ready)) = val.split_once('|') {
                if h.contains("spotify.com") && ready != "loading" {
                    break;
                }
            }
        }
        if Instant::now() >= nav_deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let evaluated = cdp
        .call(
            "Runtime.evaluate",
            serde_json::json!({
                "expression": SPOTIFY_HOME_CDP_SCRIPT,
                "awaitPromise": true,
                "returnByValue": true
            }),
            Some(&session_id),
        )
        .await?;
    evaluated
        .pointer("/result/value")
        .cloned()
        .ok_or_else(|| "CDP Runtime.evaluate returned no Spotify Home payload".to_string())
}

/// Fetch the user's personalized Spotify Home shelves (Daily Mixes, Discover Weekly,
/// Recommended Radio, etc.) via an authenticated Obscura CDP session.
pub async fn fetch_spotify_home_with_cookies(
    app: &AppState,
    cookies_path: &Path,
) -> Result<Value, String> {
    let _permit = app
        .obscura_sem
        .acquire()
        .await
        .map_err(|_| "Obscura worker unavailable".to_string())?;

    let base_tmp = app.cfg.obscura_tmp_dir();
    let storage = base_tmp.join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(&storage)
        .map_err(|e| format!("Failed creating Obscura staging dir: {e}"))?;
    let _cleanup = TempStorageGuard(storage.clone());
    std::fs::copy(cookies_path, storage.join("cookies.json"))
        .map_err(|e| format!("Failed staging Spotify cookies for Obscura: {e}"))?;

    let ready_file = storage.join("obscura-ready.json");
    let mut child = tokio::process::Command::new(&app.cfg.obscura_bin)
        .arg("serve")
        .arg("--stealth")
        .arg("--storage-dir")
        .arg(&storage)
        .arg("--port")
        .arg("0")
        .arg("--ready-file")
        .arg(&ready_file)
        .arg("--quiet")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Failed to launch Obscura serve: {e}"))?;

    let outcome = async {
        let (host, port, ws_path) = wait_for_ready(&ready_file).await?;
        tokio::time::timeout(
            Duration::from_secs(45),
            run_spotify_home_cdp(&host, port, &ws_path),
        )
        .await
        .map_err(|_| "Spotify Home fetch timed out after 45s".to_string())?
    }
    .await;

    let _ = child.kill().await;
    let _ = child.wait().await;
    outcome
}

const SPOTIFY_LYRICS_CDP_HOOK: &str = r##"(() => {
  window.__hitoriToken = null;
  window.__hitoriClientToken = null;
  const recordHeader = (name, value) => {
    if (!name || typeof value !== 'string') return;
    const k = String(name).toLowerCase();
    if (k === 'authorization' && value.startsWith('Bearer ')) {
      window.__hitoriToken = value.slice(7);
    } else if (k === 'client-token' && value.length > 10) {
      window.__hitoriClientToken = value;
    }
  };
  const scanHeaders = (headers) => {
    if (!headers) return;
    if (typeof headers.forEach === 'function') {
      headers.forEach((v, k) => recordHeader(k, v));
    } else if (Array.isArray(headers)) {
      for (const pair of headers) {
        if (Array.isArray(pair) && pair.length >= 2) recordHeader(pair[0], pair[1]);
      }
    } else if (typeof headers === 'object') {
      for (const [k, v] of Object.entries(headers)) recordHeader(k, v);
    }
  };
  const origFetch = window.fetch;
  if (typeof origFetch === 'function') {
    window.fetch = function(input, init) {
      try {
        if (init && init.headers) scanHeaders(init.headers);
        if (input && input.headers) scanHeaders(input.headers);
      } catch (_) {}
      return origFetch.apply(this, arguments);
    };
  }
  const origSetHeader = XMLHttpRequest && XMLHttpRequest.prototype && XMLHttpRequest.prototype.setRequestHeader;
  if (typeof origSetHeader === 'function') {
    XMLHttpRequest.prototype.setRequestHeader = function(name, value) {
      try {
        recordHeader(name, value);
      } catch (_) {}
      return origSetHeader.apply(this, arguments);
    };
  }
})()"##;

const SPOTIFY_LYRICS_CDP_SCRIPT: &str = r##"(() => {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const QUERY = __QUERY_JSON__;
  const KNOWN_ID = __TRACK_ID_JSON__;
  const fmtLrcTime = (ms) => {
    const total = Math.max(0, Number(ms) || 0);
    const mins = Math.floor(total / 60000);
    const secs = Math.floor((total % 60000) / 1000);
    const cs = Math.floor((total % 1000) / 10);
    return '[' + String(mins).padStart(2, '0') + ':' + String(secs).padStart(2, '0') + '.' + String(cs).padStart(2, '0') + ']';
  };
  const findTrackIdInDom = () => {
    const links = document.querySelectorAll('main a[href*="/track/"], [data-testid="tracklist-row"] a[href*="/track/"]');
    for (const a of links) {
      const href = a.getAttribute('href') || '';
      const m = href.match(/\/track\/([A-Za-z0-9]{22})/);
      if (m) return m[1];
    }
    return null;
  };
  return (async () => {
    const deadline = Date.now() + 16000;
    while (!window.__hitoriToken && Date.now() < deadline) {
      await sleep(250);
    }
    const token = window.__hitoriToken;
    if (!token) {
      return { ok: false, error: 'Could not obtain Spotify session token; re-sync Spotify cookies in Settings.' };
    }
    // Give Spotify a short moment to also issue its client-token header if not captured yet.
    const ctDeadline = Date.now() + 3000;
    while (!window.__hitoriClientToken && Date.now() < ctDeadline) {
      await sleep(200);
    }

    const headers = {
      Authorization: 'Bearer ' + token,
      'app-platform': 'WebPlayer',
      Accept: 'application/json'
    };
    if (window.__hitoriClientToken) {
      headers['client-token'] = window.__hitoriClientToken;
    }

    let trackId = KNOWN_ID || null;
    if (!trackId) {
      try {
        const searchUrl = 'https://api.spotify.com/v1/search?type=track&limit=5&q=' + encodeURIComponent(QUERY);
        const sResp = await fetch(searchUrl, { headers });
        if (sResp.ok) {
          const sData = await sResp.json();
          const first = sData && sData.tracks && Array.isArray(sData.tracks.items) ? sData.tracks.items[0] : null;
          if (first && first.id) trackId = String(first.id);
        }
      } catch (_) {}
      if (!trackId) {
        const domDeadline = Date.now() + 6000;
        while (!trackId && Date.now() < domDeadline) {
          trackId = findTrackIdInDom();
          if (trackId) break;
          await sleep(300);
        }
      }
      if (!trackId) {
        return { ok: false, error: 'No matching track found on Spotify' };
      }
    }

    const lyrUrl = 'https://spclient.wg.spotify.com/color-lyrics/v2/track/' + encodeURIComponent(trackId) + '?format=json&vocalRemoval=false&market=from_token';
    const lResp = await fetch(lyrUrl, { headers });
    if (lResp.status === 404) {
      return { ok: false, error: 'Spotify has no lyrics for this track', trackId };
    }
    if (!lResp.ok) {
      return { ok: false, error: 'Spotify lyrics request failed (HTTP ' + lResp.status + ')', trackId };
    }
    const data = await lResp.json();
    const lyrics = data && data.lyrics;
    const lines = lyrics && Array.isArray(lyrics.lines) ? lyrics.lines : [];
    if (!lines.length) {
      return { ok: false, error: 'Spotify returned empty lyrics', trackId };
    }
    const syncType = String(lyrics.syncType || '');
    const plainLines = [];
    const syncedLines = [];
    for (const line of lines) {
      const words = String((line && line.words) || '').trim();
      if (!words) continue;
      plainLines.push(words);
      if (syncType === 'LINE_SYNCED' && line.startTimeMs !== undefined && line.startTimeMs !== null) {
        syncedLines.push(fmtLrcTime(line.startTimeMs) + ' ' + words);
      }
    }
    if (!plainLines.length && !syncedLines.length) {
      return { ok: false, error: 'Spotify returned empty lyrics', trackId };
    }
    return {
      ok: true,
      trackId,
      syncType,
      synced: syncedLines.length ? syncedLines.join('\n') : null,
      plain: plainLines.length ? plainLines.join('\n') : null
    };
  })();
})()"##;

async fn run_spotify_lyrics_cdp(
    host: &str,
    port: u16,
    ws_path: &str,
    query: &str,
    track_id: Option<&str>,
) -> Result<Value, String> {
    let reader = ws_connect(host, port, ws_path).await?;
    let mut cdp = CdpClient::new(reader);
    let target = cdp
        .call("Target.createTarget", serde_json::json!({ "url": "about:blank" }), None)
        .await?;
    let target_id = target
        .get("targetId")
        .and_then(Value::as_str)
        .ok_or_else(|| "CDP Target.createTarget returned no targetId".to_string())?
        .to_string();
    let attached = cdp
        .call(
            "Target.attachToTarget",
            serde_json::json!({ "targetId": target_id, "flatten": true }),
            None,
        )
        .await?;
    let session_id = attached
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| "CDP Target.attachToTarget returned no sessionId".to_string())?
        .to_string();
    let _ = cdp
        .call("Page.enable", serde_json::json!({}), Some(&session_id))
        .await;
    let _ = cdp
        .call(
            "Page.addScriptToEvaluateOnNewDocument",
            serde_json::json!({ "source": SPOTIFY_LYRICS_CDP_HOOK }),
            Some(&session_id),
        )
        .await;
    let nav_url = match track_id {
        Some(id) => format!("https://open.spotify.com/track/{id}"),
        None => {
            let trimmed = query.trim();
            if trimmed.is_empty() {
                "https://open.spotify.com/".to_string()
            } else {
                let mut encoded = String::with_capacity(trimmed.len() * 3);
                for b in trimmed.as_bytes() {
                    if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                        encoded.push(*b as char);
                    } else {
                        encoded.push_str(&format!("%{:02X}", b));
                    }
                }
                format!("https://open.spotify.com/search/{encoded}/tracks")
            }
        }
    };
    cdp.call(
        "Page.navigate",
        serde_json::json!({ "url": nav_url }),
        Some(&session_id),
    )
    .await?;
    let nav_deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if let Ok(state) = cdp
            .call(
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": "(location.hostname || '') + '|' + document.readyState",
                    "returnByValue": true
                }),
                Some(&session_id),
            )
            .await
        {
            let val = state.pointer("/result/value").and_then(Value::as_str).unwrap_or("");
            if let Some((h, ready)) = val.split_once('|') {
                if h.contains("spotify.com") && ready != "loading" {
                    break;
                }
            }
        }
        if Instant::now() >= nav_deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let q_json = serde_json::to_string(query).unwrap_or_else(|_| "\"\"".to_string());
    let id_json = serde_json::to_string(&track_id).unwrap_or_else(|_| "null".to_string());
    let script = SPOTIFY_LYRICS_CDP_SCRIPT
        .replace("__QUERY_JSON__", &q_json)
        .replace("__TRACK_ID_JSON__", &id_json);
    let evaluated = cdp
        .call(
            "Runtime.evaluate",
            serde_json::json!({
                "expression": script,
                "awaitPromise": true,
                "returnByValue": true
            }),
            Some(&session_id),
        )
        .await?;
    evaluated
        .pointer("/result/value")
        .cloned()
        .ok_or_else(|| "CDP Runtime.evaluate returned no Spotify lyrics payload".to_string())
}

/// Fetch synced/plain lyrics from Spotify's color-lyrics API using synced Spotify cookies via Obscura.
pub async fn fetch_spotify_lyrics_with_cookies(
    app: &AppState,
    query: &str,
    track_id: Option<&str>,
    cookies_path: &Path,
) -> Result<Value, String> {
    let _permit = app
        .obscura_sem
        .acquire()
        .await
        .map_err(|_| "Obscura worker unavailable".to_string())?;

    let base_tmp = app.cfg.obscura_tmp_dir();
    let storage = base_tmp.join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(&storage)
        .map_err(|e| format!("Failed creating Obscura staging dir: {e}"))?;
    let _cleanup = TempStorageGuard(storage.clone());
    std::fs::copy(cookies_path, storage.join("cookies.json"))
        .map_err(|e| format!("Failed staging Spotify cookies for Obscura: {e}"))?;

    let ready_file = storage.join("obscura-ready.json");
    let mut child = tokio::process::Command::new(&app.cfg.obscura_bin)
        .arg("serve")
        .arg("--stealth")
        .arg("--storage-dir")
        .arg(&storage)
        .arg("--port")
        .arg("0")
        .arg("--ready-file")
        .arg(&ready_file)
        .arg("--quiet")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Failed to launch Obscura serve: {e}"))?;

    let outcome = async {
        let (host, port, ws_path) = wait_for_ready(&ready_file).await?;
        tokio::time::timeout(
            Duration::from_secs(35),
            run_spotify_lyrics_cdp(&host, port, &ws_path, query, track_id),
        )
        .await
        .map_err(|_| "Spotify lyrics fetch timed out after 35s".to_string())?
    }
    .await;

    let _ = child.kill().await;
    let _ = child.wait().await;
    outcome
}

async fn run_obscura_fetch(
    app: &AppState,
    url: &str,
    script: &str,
    stealth: bool,
    wait_until: &str,
    wait_secs: u32,
    timeout_secs: u32,
) -> Result<Value, String> {
    let _permit = app
        .obscura_sem
        .acquire()
        .await
        .map_err(|_| "Obscura worker unavailable".to_string())?;
    let base_tmp = app.cfg.obscura_tmp_dir();
    let storage = base_tmp.join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(&storage).map_err(|e| format!("Failed creating Obscura staging dir: {e}"))?;
    let _cleanup = TempStorageGuard(storage.clone());

    let mut cmd = tokio::process::Command::new(&app.cfg.obscura_bin);
    cmd.env("RUST_LOG", "off");
    cmd.arg("fetch");
    if stealth {
        cmd.arg("--stealth");
    }
    cmd.arg("--storage-dir").arg(&storage);
    cmd.arg(url);
    cmd.args([
        "--quiet",
        "--timeout",
        &timeout_secs.to_string(),
        "--wait-until",
        wait_until,
        "--wait",
        &wait_secs.to_string(),
        "--eval",
        script,
    ]);
    cmd.stdin(Stdio::null());

    let output = tokio::time::timeout(
        Duration::from_secs(timeout_secs as u64 + 12),
        cmd.output(),
    )
    .await
    .map_err(|_| "Obscura timed out loading page".to_string())?
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("Obscura binary '{}' is not installed on the server", app.cfg.obscura_bin)
        } else {
            format!("Failed to launch Obscura: {e}")
        }
    })?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let detail = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
        return Err(if detail.is_empty() {
            format!("Obscura exited with {}", output.status)
        } else {
            format!("Obscura error: {detail}")
        });
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("Invalid Obscura JSON output: {e}"))
}

pub async fn search_youtube(app: &AppState, query: &str) -> Result<Vec<WebSearchResult>, String> {
    let url = reqwest::Url::parse_with_params("https://www.youtube.com/results", &[("search_query", query)])
        .map_err(|e| e.to_string())?
        .to_string();
    let v = run_obscura_fetch(app, &url, YOUTUBE_SEARCH_JS, false, "domcontentloaded", 0, 22).await?;
    Ok(parse_youtube_eval(&v))
}

pub fn build_spotify_search_url(query: &str) -> String {
    let mut url = reqwest::Url::parse("https://open.spotify.com/search").unwrap();
    url.path_segments_mut().unwrap().push(query).push("tracks");
    url.to_string()
}

pub async fn search_spotify(app: &AppState, query: &str) -> Result<Vec<WebSearchResult>, String> {
    let url = build_spotify_search_url(query);
    let v = run_obscura_fetch(app, &url, SPOTIFY_SEARCH_JS, true, "load", 9, 32).await?;
    let mut parsed = parse_spotify_eval(&v);
    if parsed.is_empty() {
        // Retry once with longer settle delay if Spotify SPA hydrated slowly.
        if let Ok(v2) = run_obscura_fetch(app, &url, SPOTIFY_SEARCH_JS, true, "load", 13, 35).await {
            parsed = parse_spotify_eval(&v2);
        }
    }
    Ok(parsed)
}

pub fn build_soundcloud_search_url(query: &str) -> String {
    let mut url = reqwest::Url::parse("https://soundcloud.com/search/sounds").unwrap();
    url.query_pairs_mut().append_pair("q", query);
    url.to_string()
}

pub async fn search_soundcloud(app: &AppState, query: &str) -> Result<Vec<WebSearchResult>, String> {
    let url = build_soundcloud_search_url(query);
    let v = run_obscura_fetch(app, &url, SOUNDCLOUD_SEARCH_JS, false, "load", 7, 30).await?;
    let mut parsed = parse_soundcloud_eval(&v);
    if parsed.is_empty() {
        // Retry once if the SoundCloud client rendered results after the initial settle window.
        if let Ok(v2) = run_obscura_fetch(app, &url, SOUNDCLOUD_SEARCH_JS, false, "load", 12, 34).await {
            parsed = parse_soundcloud_eval(&v2);
        }
    }
    Ok(parsed)
}

pub async fn search_youtube_playlists(app: &AppState, query: &str) -> Result<Vec<WebSearchResult>, String> {
    let url = reqwest::Url::parse_with_params(
        "https://www.youtube.com/results",
        &[("search_query", query), ("sp", "EgIQAw==")],
    )
    .map_err(|e| e.to_string())?
    .to_string();
    let v = run_obscura_fetch(app, &url, YOUTUBE_PLAYLIST_SEARCH_JS, false, "domcontentloaded", 0, 22).await?;
    Ok(parse_youtube_playlist_search_eval(&v))
}

pub fn build_spotify_playlist_search_url(query: &str) -> String {
    let mut url = reqwest::Url::parse("https://open.spotify.com/search").unwrap();
    url.path_segments_mut().unwrap().push(query).push("playlists");
    url.to_string()
}

pub async fn search_spotify_playlists(app: &AppState, query: &str) -> Result<Vec<WebSearchResult>, String> {
    let url = build_spotify_playlist_search_url(query);
    let v = run_obscura_fetch(app, &url, SPOTIFY_PLAYLIST_SEARCH_JS, true, "load", 9, 32).await?;
    let mut parsed = parse_spotify_playlist_search_eval(&v);
    if parsed.is_empty() {
        if let Ok(v2) = run_obscura_fetch(app, &url, SPOTIFY_PLAYLIST_SEARCH_JS, true, "load", 13, 35).await {
            parsed = parse_spotify_playlist_search_eval(&v2);
        }
    }
    Ok(parsed)
}

pub fn build_soundcloud_playlist_search_url(query: &str) -> String {
    let mut url = reqwest::Url::parse("https://soundcloud.com/search/sets").unwrap();
    url.query_pairs_mut().append_pair("q", query);
    url.to_string()
}

pub async fn search_soundcloud_playlists(app: &AppState, query: &str) -> Result<Vec<WebSearchResult>, String> {
    let url = build_soundcloud_playlist_search_url(query);
    let v = run_obscura_fetch(app, &url, SOUNDCLOUD_PLAYLIST_SEARCH_JS, false, "load", 7, 30).await?;
    let mut parsed = parse_soundcloud_playlist_search_eval(&v);
    if parsed.is_empty() {
        if let Ok(v2) = run_obscura_fetch(app, &url, SOUNDCLOUD_PLAYLIST_SEARCH_JS, false, "load", 12, 34).await {
            parsed = parse_soundcloud_playlist_search_eval(&v2);
        }
    }
    Ok(parsed)
}

fn parse_sources(raw: Option<&str>) -> Vec<&'static str> {
    match raw {
        Some(s) if !s.trim().is_empty() => {
            let mut out = Vec::new();
            for p in s.split(',').map(|x| x.trim().to_ascii_lowercase()) {
                match p.as_str() {
                    "youtube" | "yt" if !out.contains(&"youtube") => out.push("youtube"),
                    "spotify" | "sp" if !out.contains(&"spotify") => out.push("spotify"),
                    "soundcloud" | "sc" if !out.contains(&"soundcloud") => out.push("soundcloud"),
                    _ => {}
                }
            }
            out
        }
        _ => vec!["youtube", "spotify", "soundcloud"],
    }
}

pub async fn web_search_handler(
    State(app): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let query_str = q
        .get("q")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad_request("Provide non-empty search query 'q'"))?;
    if let Some(link) = exact_track_link(query_str)? {
        let source = link.source;
        let result = lookup_exact_track(link).await?;
        return Ok(Json(json!({"query": query_str, "sourcesUsed": [source], "warnings": [], "results": [result]})));
    }
    if query_str.chars().count() > 160 || query_str.chars().any(char::is_control) {
        return Err(ApiError::bad_request("Query must be 1-160 printable characters"));
    }

    let kind = q
        .get("type")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("tracks")
        .to_ascii_lowercase();
    if kind != "tracks" && kind != "playlists" {
        return Err(ApiError::bad_request("type must be 'tracks' or 'playlists'"));
    }
    let playlists = kind == "playlists";

    {
        let conn = app.db.lock().unwrap();
        if !providers::is_enabled(&conn, "obscura-browser") {
            return Err(ApiError::bad_request(
                "Obscura (Headless Browser) provider is currently disabled in Providers",
            ));
        }
    }

    let sources = parse_sources(q.get("sources").map(String::as_str));
    if sources.is_empty() {
        return Err(ApiError::bad_request(
            "Select at least one source from 'youtube', 'spotify', or 'soundcloud'",
        ));
    }

    if !probe_tool(&app.cfg.obscura_bin, &["--version"]).available {
        return Err(ApiError::unavailable(
            "Obscura browser is not installed on the Hitori server",
        ));
    }

    let cache_key = format!(
        "{}::{}::{}",
        kind,
        sources.join(","),
        query_str.to_ascii_lowercase()
    );
    if let Ok(mut cache) = app.web_search_cache.lock() {
        cache.retain(|_, (ts, _)| ts.elapsed() < Duration::from_secs(120));
        if let Some((_, val)) = cache.get(&cache_key) {
            return Ok(Json(val.clone()));
        }
    }

    let want_yt = sources.contains(&"youtube");
    let want_sp = sources.contains(&"spotify");
    let want_sc = sources.contains(&"soundcloud");

    let (yt_res, sp_res, sc_res) = tokio::join!(
        async {
            if want_yt {
                Some(if playlists {
                    search_youtube_playlists(&app, query_str).await
                } else {
                    search_youtube(&app, query_str).await
                })
            } else {
                None
            }
        },
        async {
            if want_sp {
                Some(if playlists {
                    search_spotify_playlists(&app, query_str).await
                } else {
                    search_spotify(&app, query_str).await
                })
            } else {
                None
            }
        },
        async {
            if want_sc {
                Some(if playlists {
                    search_soundcloud_playlists(&app, query_str).await
                } else {
                    search_soundcloud(&app, query_str).await
                })
            } else {
                None
            }
        }
    );

    let mut results = Vec::new();
    let mut warnings = Vec::new();

    match yt_res {
        Some(Ok(list)) => results.extend(list),
        Some(Err(e)) => warnings.push(format!("YouTube search failed: {e}")),
        None => {}
    }
    match sp_res {
        Some(Ok(list)) => results.extend(list),
        Some(Err(e)) => warnings.push(format!("Spotify search failed: {e}")),
        None => {}
    }
    match sc_res {
        Some(Ok(list)) => results.extend(list),
        Some(Err(e)) => warnings.push(format!("SoundCloud search failed: {e}")),
        None => {}
    }

    // Interleave sources cleanly so "All" shows YouTube, Spotify, and SoundCloud near the top.
    if [want_yt, want_sp, want_sc].iter().filter(|wanted| **wanted).count() > 1 {
        let mut yt = Vec::new();
        let mut sp = Vec::new();
        let mut sc = Vec::new();
        for result in results.drain(..) {
            match result.source.as_str() {
                "youtube" => yt.push(result),
                "spotify" => sp.push(result),
                "soundcloud" => sc.push(result),
                _ => {}
            }
        }
        let mut merged = Vec::with_capacity(yt.len() + sp.len() + sc.len());
        let mut yi = yt.into_iter();
        let mut si = sp.into_iter();
        let mut ci = sc.into_iter();
        loop {
            let batch = [yi.next(), si.next(), ci.next()];
            let mut pushed = false;
            for item in batch.into_iter().flatten() {
                merged.push(item);
                pushed = true;
            }
            if !pushed {
                break;
            }
        }
        results = merged;
    }

    let payload = json!({
        "query": query_str,
        "sourcesUsed": sources,
        "warnings": warnings,
        "results": results,
    });

    if !results.is_empty() && warnings.is_empty() {
        if let Ok(mut cache) = app.web_search_cache.lock() {
            if cache.len() >= 32 {
                cache.clear();
            }
            cache.insert(cache_key, (Instant::now(), payload.clone()));
        }
    }

    Ok(Json(payload))
}

#[cfg(test)]
mod tests {
    use super::{
        build_soundcloud_playlist_search_url, parse_soundcloud_eval,
        parse_soundcloud_playlist_search_eval, validate_soundcloud_playlist_url,
        validate_soundcloud_url,
    };
    use serde_json::json;

    fn soundcloud_fixture() -> serde_json::Value {
        json!({
            "available": true,
            "items": [
                {
                    "href": "https://soundcloud.com/eldjkb/get-lucky-original-version",
                    "title": "Get Lucky [Original Version] - Daft Punk",
                    "artist": "Daft Punk",
                    "thumbnailUrl": "https://i1.sndcdn.com/artworks-000045765973-c2x8ko-t200x200.jpg",
                    "published": "13 years ago"
                },
                {
                    "href": "https://soundcloud.com/daftpunkofficialmusic/around-the-world?in=foo/sets/bar&si=abc",
                    "title": "Around the World",
                    "artist": "Daft Punk",
                    "thumbnailUrl": "https://i1.sndcdn.com/artworks-around-t200x200.jpg",
                    "published": null
                },
                {
                    "href": "https://soundcloud.com/eldjkb/get-lucky-original-version",
                    "title": "Duplicate result",
                    "artist": "Someone"
                },
                { "href": "https://soundcloud.com/search/sounds?q=daft%20punk", "title": "Rejected search route" },
                { "href": "https://soundcloud.com/discover", "title": "Rejected discover route" },
                { "href": "https://soundcloud.com/you/library", "title": "Rejected you route" },
                { "href": "https://soundcloud.com/stream", "title": "Rejected stream route" },
                { "href": "https://soundcloud.com/artist/some-artist/sets", "title": "Rejected playlist route" },
                {
                    "href": "https://on.soundcloud.com/abc123",
                    "title": "Short Link Track"
                }
            ]
        })
    }

    #[test]
    fn parses_soundcloud_search_results_with_dedupe() {
        let parsed = parse_soundcloud_eval(&soundcloud_fixture());
        assert_eq!(parsed.len(), 3, "invalid routes and duplicates must be dropped");
        assert_eq!(parsed[0].source, "soundcloud");
        assert_eq!(parsed[0].url, "https://soundcloud.com/eldjkb/get-lucky-original-version");
        assert_eq!(parsed[0].id, "soundcloud.com/eldjkb/get-lucky-original-version");
        assert_eq!(parsed[0].title, "Get Lucky [Original Version] - Daft Punk");
        assert_eq!(parsed[0].artist, "Daft Punk");
        assert_eq!(parsed[0].album, None);
        assert_eq!(parsed[0].downloader, "yt-dlp");
        assert_eq!(parsed[0].kind, "track");
        assert_eq!(parsed[0].published.as_deref(), Some("13 years ago"));
        assert_eq!(
            parsed[0].thumbnail_url.as_deref(),
            Some("https://i1.sndcdn.com/artworks-000045765973-c2x8ko-t200x200.jpg")
        );
        assert_eq!(parsed[1].url, "https://soundcloud.com/daftpunkofficialmusic/around-the-world");
        assert_eq!(parsed[2].url, "https://on.soundcloud.com/abc123");
        assert_eq!(parsed[2].artist, "SoundCloud", "missing artist falls back to SoundCloud");
        assert_eq!(parsed[2].published, None);
    }

    #[test]
    fn soundcloud_url_validation_rejects_app_routes() {
        assert_eq!(
            validate_soundcloud_url("https://soundcloud.com/user/track-name").as_deref(),
            Some("https://soundcloud.com/user/track-name")
        );
        assert_eq!(
            validate_soundcloud_url("http://m.soundcloud.com/user/track-name?si=1").as_deref(),
            Some("https://soundcloud.com/user/track-name")
        );
        assert_eq!(
            validate_soundcloud_url("https://on.soundcloud.com/abc123").as_deref(),
            Some("https://on.soundcloud.com/abc123")
        );
        for bad in [
            "https://soundcloud.com/search/sounds?q=x",
            "https://soundcloud.com/discover",
            "https://soundcloud.com/you/library",
            "https://soundcloud.com/stream",
            "https://soundcloud.com/artist/sets",
            "https://soundcloud.com/artist/name/sets/playlist",
            "https://soundcloud.com/user",
            "https://example.com/user/track",
        ] {
            assert_eq!(validate_soundcloud_url(bad), None, "should reject {bad}");
        }
        assert_eq!(
            validate_soundcloud_url("https://soundcloud.com/user/track/s-abc123?si=1").as_deref(),
            Some("https://soundcloud.com/user/track/s-abc123")
        );
    }

    #[test]
    fn soundcloud_playlist_validation_and_parser() {
        assert_eq!(
            build_soundcloud_playlist_search_url("Chill Mix"),
            "https://soundcloud.com/search/sets?q=Chill+Mix"
        );
        assert_eq!(
            validate_soundcloud_playlist_url("http://m.soundcloud.com/artist/sets/chill-mix?si=abc").as_deref(),
            Some("https://soundcloud.com/artist/sets/chill-mix")
        );
        assert_eq!(
            validate_soundcloud_playlist_url("https://soundcloud.com/artist/sets/private-set/s-xyz99").as_deref(),
            Some("https://soundcloud.com/artist/sets/private-set/s-xyz99")
        );
        for bad in [
            "https://soundcloud.com/artist/track-name",
            "https://soundcloud.com/artist/sets",
            "https://soundcloud.com/search/sets?q=mix",
            "https://on.soundcloud.com/abc123",
            "https://example.com/artist/sets/mix",
        ] {
            assert_eq!(validate_soundcloud_playlist_url(bad), None, "should reject {bad}");
        }

        let parsed = parse_soundcloud_playlist_search_eval(&json!({
            "items": [
                {
                    "href": "https://soundcloud.com/artist-one/sets/late-night?si=abc",
                    "title": "Late Night",
                    "artist": "Artist One",
                    "thumbnailUrl": "https://i1.sndcdn.com/artworks-set-t200x200.jpg",
                    "countText": "14"
                },
                {
                    "href": "https://soundcloud.com/artist-one/sets/late-night",
                    "title": "Duplicate",
                    "artist": "Artist One"
                },
                {
                    "href": "https://soundcloud.com/artist-one/single-track",
                    "title": "Not a playlist"
                }
            ]
        }));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].source, "soundcloud");
        assert_eq!(parsed[0].kind, "playlist");
        assert_eq!(parsed[0].downloader, "yt-dlp");
        assert_eq!(parsed[0].url, "https://soundcloud.com/artist-one/sets/late-night");
        assert_eq!(parsed[0].track_count, Some(14));
    }
}

#[derive(Debug, Clone)]
struct ExactTrackLink {
    source: &'static str,
    url: String,
    short: bool,
}

fn provider_host(host: &str) -> Option<&'static str> {
    match host {
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" | "youtu.be" => Some("youtube"),
        "open.spotify.com" | "play.spotify.com" | "spotify.link" | "spotify.app.link" => Some("spotify"),
        "soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com" | "on.soundcloud.com" => Some("soundcloud"),
        _ => None,
    }
}

fn safe_provider_url(url: &reqwest::Url, source: &str) -> bool {
    matches!(url.scheme(), "https" | "http") && url.username().is_empty()
        && url.password().is_none() && url.port().is_none()
        && url.host_str().and_then(provider_host) == Some(source)
}

fn exact_track_link(raw: &str) -> ApiResult<Option<ExactTrackLink>> {
    use crate::downloads::{validate_youtube_url, validate_spotify_track_url};
    let normalized;
    let raw = if let Some(id) = raw.strip_prefix("spotify:track:") {
        if !valid_spotify_id(id) { return Err(ApiError::bad_request("Invalid Spotify track ID")); }
        normalized = format!("https://open.spotify.com/track/{id}");
        normalized.as_str()
    } else if ["www.youtube.com/", "youtube.com/", "youtu.be/", "music.youtube.com/", "m.youtube.com/", "open.spotify.com/", "spotify.link/", "spotify.app.link/", "soundcloud.com/", "on.soundcloud.com/"].iter().any(|prefix| raw.starts_with(prefix)) {
        normalized = format!("https://{raw}");
        normalized.as_str()
    } else { raw };
    let Ok(url) = reqwest::Url::parse(raw) else { return Ok(None); };
    let Some(source) = url.host_str().and_then(provider_host) else { return Ok(None); };
    if raw.len() > 4096 || raw.chars().any(char::is_control) || !safe_provider_url(&url, source) {
        return Err(ApiError::bad_request("Invalid provider URL: use a public HTTP(S) share link without credentials or custom ports"));
    }
    let short = matches!(url.host_str(), Some("spotify.link" | "spotify.app.link" | "on.soundcloud.com"));
    if short {
        let path = url.path().trim_matches('/');
        if path.is_empty() || path.len() > 128 || !path.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(ApiError::bad_request("Invalid provider short link"));
        }
        let mut clean = url.clone();
        clean.set_scheme("https").ok();
        clean.set_fragment(None);
        return Ok(Some(ExactTrackLink { source, url: clean.into(), short: true }));
    }
    let canonical = match source {
        "youtube" => validate_youtube_url(raw),
        "spotify" => validate_spotify_track_url(raw),
        "soundcloud" => validate_soundcloud_url(raw),
        _ => None,
    };
    if let Some(url) = canonical {
        return Ok(Some(ExactTrackLink { source, url, short: false }));
    }
    // Playlist-only links retain the existing playlist/text search behavior.
    if crate::downloads::parse_playlist_url(raw).is_ok() { return Ok(None); }
    Err(ApiError::bad_request("This provider URL is not a supported track or playlist link"))
}

fn exact_error(message: &str) -> ApiError {
    ApiError::new(axum::http::StatusCode::BAD_GATEWAY, message)
}

async fn exact_response(client: &reqwest::Client, url: reqwest::Url) -> ApiResult<Vec<u8>> {
    let response = client.get(url).send().await.map_err(|_| exact_error("Exact track metadata could not be reached"))?;
    exact_body(response).await
}

async fn exact_body(mut response: reqwest::Response) -> ApiResult<Vec<u8>> {
    if !response.status().is_success() {
        return Err(exact_error(&format!("Exact track metadata returned HTTP {}. The track may be private, unavailable, or restricted", response.status().as_u16())));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| exact_error("Could not read exact track metadata"))? {
        if chunk.len() > 2 * 1024 * 1024 - bytes.len() { return Err(exact_error("Exact track metadata exceeded size limit")); }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

// Spotify's Branch landing page identifies its exact web destination in this
// designated action. Do not execute scripts or pick arbitrary/recommended links.
fn spotify_share_destination(html: &str) -> ApiResult<ExactTrackLink> {
    let mut destination: Option<ExactTrackLink> = None;
    for anchor in html.split("<a ").skip(1) {
        let Some((tag, _)) = anchor.split_once('>') else { continue; };
        if !tag.contains("class=\"secondary-action\"") { continue; }
        let Some(raw) = tag.split_once("href=\"").and_then(|(_, rest)| rest.split_once('"').map(|(url, _)| url)) else { continue; };
        let raw = raw.replace("&amp;", "&");
        let url = reqwest::Url::parse(&raw).map_err(|_| exact_error("Invalid Spotify share destination"))?;
        if !safe_provider_url(&url, "spotify") || url.host_str() != Some("open.spotify.com") {
            return Err(exact_error("Unsafe Spotify share destination"));
        }
        let candidate = exact_track_link(url.as_str())?.filter(|link| link.source == "spotify" && !link.short)
            .ok_or_else(|| exact_error("Spotify share link does not identify a track"))?;
        if destination.as_ref().is_some_and(|old| old.url != candidate.url) {
            return Err(exact_error("Ambiguous Spotify share destination"));
        }
        destination = Some(candidate);
    }
    destination.ok_or_else(|| exact_error("Spotify share page has no exact track destination"))
}
async fn resolve_short_track(client: &reqwest::Client, mut link: ExactTrackLink) -> ApiResult<ExactTrackLink> {
    for _ in 0..4 {
        if !link.short { return Ok(link); }
        let url = reqwest::Url::parse(&link.url).map_err(|_| exact_error("Invalid provider short link"))?;
        let response = client.get(url.clone()).send().await.map_err(|_| exact_error("Provider short link could not be reached"))?;
        if response.status().is_success() && link.source == "spotify" {
            let bytes = exact_body(response).await?;
            let html = std::str::from_utf8(&bytes).map_err(|_| exact_error("Invalid Spotify share page encoding"))?;
            return spotify_share_destination(html);
        }
        if !response.status().is_redirection() { return Err(exact_error("Provider short link did not redirect to a track")); }
        let target = response.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok())
            .and_then(|location| url.join(location).ok()).ok_or_else(|| exact_error("Invalid provider short-link redirect"))?;
        if !safe_provider_url(&target, link.source) { return Err(exact_error("Provider short link redirected outside the allowed provider")); }
        link = exact_track_link(target.as_str())?.filter(|next| next.source == link.source)
            .ok_or_else(|| exact_error("Provider short link does not identify a track"))?;
    }
    if link.short { Err(exact_error("Too many provider short-link redirects")) } else { Ok(link) }
}

fn exact_result(link: &ExactTrackLink, metadata: &Value) -> ApiResult<WebSearchResult> {
    let text = |key: &str| metadata[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let title = text("title").ok_or_else(|| exact_error("Exact track metadata has no title"))?;
    let artist = text("author_name").ok_or_else(|| exact_error("Exact track metadata has no artist or channel"))?;
    let title = if link.source == "soundcloud" { title.strip_suffix(&format!(" by {artist}")).unwrap_or(title) } else { title };
    let parsed = reqwest::Url::parse(&link.url).map_err(|_| exact_error("Invalid canonical track URL"))?;
    let id = match link.source {
        "youtube" => parsed.query_pairs().find(|(k, _)| k == "v").map(|(_, v)| v.into_owned()).unwrap_or_default(),
        "spotify" => parsed.path().rsplit('/').next().unwrap_or_default().into(),
        _ => format!("soundcloud.com{}", parsed.path()),
    };
    Ok(WebSearchResult { source: link.source.into(), id, url: link.url.clone(), title: title.into(), artist: artist.into(), album: None,
        duration_secs: None, thumbnail_url: text("thumbnail_url").filter(|raw| reqwest::Url::parse(raw).is_ok_and(|u| u.scheme() == "https" && u.username().is_empty() && u.password().is_none())).map(str::to_owned),
        published: None, downloader: if link.source == "spotify" { "spotdl" } else { "yt-dlp" }.into(), explicit: None, kind: "track".into(), track_count: None })
}

fn exact_spotify_result(link: &ExactTrackLink, html: &str) -> ApiResult<WebSearchResult> {
    let data = crate::downloads::extract_next_data_script(html).ok_or_else(|| exact_error("Spotify track embed metadata is unavailable"))?;
    let value: Value = serde_json::from_str(data).map_err(|_| exact_error("Invalid Spotify track embed metadata"))?;
    let entity = value.pointer("/props/pageProps/state/data/entity").ok_or_else(|| exact_error("Spotify track entity is unavailable"))?;
    let id = link.url.rsplit('/').next().unwrap_or_default();
    if entity["uri"].as_str() != Some(format!("spotify:track:{id}").as_str()) || entity["type"] != "track" {
        return Err(exact_error("Spotify metadata did not match the requested track"));
    }
    let artists = entity["artists"].as_array().map(|a| a.iter().filter_map(|a| a["name"].as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    if artists.trim().is_empty() { return Err(exact_error("Spotify track metadata has no artist")); }
    let thumbnail = entity.pointer("/visualIdentity/image/0/url").or_else(|| entity.pointer("/coverArt/sources/0/url")).cloned().unwrap_or(Value::Null);
    let mut result = exact_result(link, &json!({"title": entity["name"], "author_name": artists, "thumbnail_url": thumbnail}))?;
    result.duration_secs = entity["duration"].as_f64().filter(|v| v.is_finite() && *v >= 0.0).map(|v| v / 1000.0);
    result.explicit = entity["isExplicit"].as_bool();
    result.published = entity.pointer("/releaseDate/isoString").and_then(Value::as_str).map(str::to_owned);
    Ok(result)
}

async fn lookup_exact_track(link: ExactTrackLink) -> ApiResult<WebSearchResult> {
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(4)).timeout(Duration::from_secs(10))
        .user_agent("Mozilla/5.0 Hitori exact track metadata").build().map_err(|_| ApiError::internal("Could not initialize metadata client"))?;
    tokio::time::timeout(Duration::from_secs(20), async {
        let link = resolve_short_track(&client, link).await?;
        if link.source == "spotify" {
            let id = link.url.rsplit('/').next().unwrap_or_default();
            let url = reqwest::Url::parse(&format!("https://open.spotify.com/embed/track/{id}")).unwrap();
            let bytes = exact_response(&client, url).await?;
            let html = std::str::from_utf8(&bytes).map_err(|_| exact_error("Invalid Spotify embed encoding"))?;
            return exact_spotify_result(&link, html);
        }
        let endpoint = if link.source == "youtube" { "https://www.youtube.com/oembed" } else { "https://soundcloud.com/oembed" };
        let url = reqwest::Url::parse_with_params(endpoint, &[("url", link.url.as_str()), ("format", "json")]).unwrap();
        let bytes = exact_response(&client, url).await?;
        let metadata = serde_json::from_slice(&bytes).map_err(|_| exact_error("Invalid exact track metadata JSON"))?;
        exact_result(&link, &metadata)
    }).await.map_err(|_| exact_error("Exact track lookup timed out"))?
}


#[cfg(test)]
mod exact_track_tests {
    use super::*;

    #[test]
    fn exact_track_urls_are_canonical_and_video_wins() {
        let cases = [
            ("https://youtu.be/dQw4w9WgXcQ?si=share&list=PL123456789012", "youtube", "https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            ("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=PL123456789012", "youtube", "https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            ("youtube.com/shorts/dQw4w9WgXcQ", "youtube", "https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            ("https://m.youtube.com/live/dQw4w9WgXcQ?feature=share", "youtube", "https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            ("https://www.youtube.com/embed/dQw4w9WgXcQ", "youtube", "https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
            ("https://open.spotify.com/intl-fr/track/4uLU6hMCjMI75M1A2tKUQC?si=share", "spotify", "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"),
            ("spotify:track:4uLU6hMCjMI75M1A2tKUQC", "spotify", "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"),
            ("https://m.soundcloud.com/forss/flickermood?in=forss/sets/a&si=share", "soundcloud", "https://soundcloud.com/forss/flickermood"),
            ("https://soundcloud.com/artist/private-track/s-secret?si=share", "soundcloud", "https://soundcloud.com/artist/private-track/s-secret"),
        ];
        for (raw, source, url) in cases {
            let link = exact_track_link(raw).unwrap().unwrap();
            assert_eq!(link.source, source, "{raw}");
            assert_eq!(link.url, url, "{raw}");
            assert!(!link.short);
        }
        for raw in ["https://spotify.link/abc123", "https://on.soundcloud.com/abc123"] {
            assert!(exact_track_link(raw).unwrap().unwrap().short);
        }
        let long = format!("https://youtu.be/dQw4w9WgXcQ?si={}", "a".repeat(200));
        assert!(exact_track_link(&long).unwrap().is_some());
    }

    #[test]
    fn exact_track_preserves_text_and_playlist_queries_and_rejects_unsafe_links() {
        for raw in ["Daft Punk Get Lucky", "https://www.youtube.com/playlist?list=PL123456789012", "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M", "https://soundcloud.com/artist/sets/playlist"] {
            assert!(exact_track_link(raw).unwrap().is_none(), "{raw}");
        }
        for raw in ["https://user:secret@youtube.com/watch?v=dQw4w9WgXcQ", "https://youtube.com:444/watch?v=dQw4w9WgXcQ", "ftp://youtube.com/watch?v=dQw4w9WgXcQ", "https://soundcloud.com/search/sounds?q=music", "https://open.spotify.com/artist/4uLU6hMCjMI75M1A2tKUQC", "https://spotify.link/../redirect/path", "https://youtube.com/watch?v=invalid"] {
            assert!(exact_track_link(raw).is_err(), "{raw}");
        }
        for raw in ["http://127.0.0.1/track", "http://youtube.com.evil.example/watch?v=dQw4w9WgXcQ", "https://youtube.com@evil.example/video", "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"] {
            let url = reqwest::Url::parse(raw).unwrap();
            assert!(!safe_provider_url(&url, "youtube"), "{raw}");
        }
        assert!(!safe_provider_url(&reqwest::Url::parse("https://soundcloud.com/artist/track").unwrap(), "spotify"));
    }

    #[test]
    fn exact_track_metadata_is_portable_and_identity_checked() {
        let youtube = exact_track_link("https://youtu.be/dQw4w9WgXcQ").unwrap().unwrap();
        let result = exact_result(&youtube, &json!({"title":"Exact video", "author_name":"Channel", "thumbnail_url":"https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"})).unwrap();
        assert_eq!(result.id, "dQw4w9WgXcQ");
        assert_eq!(result.downloader, "yt-dlp");
        assert_eq!(result.title, "Exact video");
        assert!(exact_result(&youtube, &json!({"title":"No author"})).is_err());
        let sc = exact_track_link("https://soundcloud.com/forss/flickermood").unwrap().unwrap();
        let result = exact_result(&sc, &json!({"title":"Flickermood by Forss", "author_name":"Forss"})).unwrap();
        assert_eq!(result.title, "Flickermood");
        assert_eq!(result.artist, "Forss");
        assert_eq!(result.id, "soundcloud.com/forss/flickermood");
        let spotify = exact_track_link("spotify:track:4uLU6hMCjMI75M1A2tKUQC").unwrap().unwrap();
        let data = json!({"props":{"pageProps":{"state":{"data":{"entity":{
            "type":"track", "uri":"spotify:track:4uLU6hMCjMI75M1A2tKUQC", "name":"Exact song", "artists":[{"name":"Artist One"},{"name":"Artist Two"}], "duration":213573, "isExplicit":false,
            "visualIdentity":{"image":[{"url":"https://image-cdn-ak.spotifycdn.com/image/cover"}]}
        }}}}}});
        let html = format!("<script id=\"__NEXT_DATA__\">{data}</script>");
        let result = exact_spotify_result(&spotify, &html).unwrap();
        assert_eq!(result.id, "4uLU6hMCjMI75M1A2tKUQC");
        assert_eq!(result.artist, "Artist One, Artist Two");
        assert_eq!(result.duration_secs, Some(213.573));
        assert_eq!(result.downloader, "spotdl");
        assert_eq!(result.kind, "track");
        assert!(exact_spotify_result(&spotify, &html.replace("spotify:track:4uLU6hMCjMI75M1A2tKUQC", "spotify:track:other")).is_err());
        assert!(exact_spotify_result(&spotify, "<html>not available</html>").is_err());
    }

    #[tokio::test]
    async fn exact_track_transport_rejects_redirect_http_and_oversize() {
        use axum::{Router, routing::get};
        let router = Router::new()
            .route("/redirect", get(|| async { axum::response::Redirect::temporary("http://127.0.0.1/private") }))
            .route("/missing", get(|| async { axum::http::StatusCode::NOT_FOUND }))
            .route("/big", get(|| async { "x".repeat(2 * 1024 * 1024 + 1) }))
            .route("/ok", get(|| async { Json(json!({"title":"Exact", "author_name":"Artist"})) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(2)).build().unwrap();
        for path in ["redirect", "missing", "big"] {
            assert!(exact_response(&client, reqwest::Url::parse(&format!("{origin}/{path}")).unwrap()).await.is_err());
        }
        let bytes = exact_response(&client, reqwest::Url::parse(&format!("{origin}/ok")).unwrap()).await.unwrap();
        let metadata: Value = serde_json::from_slice(&bytes).unwrap();
        let link = exact_track_link("https://youtu.be/dQw4w9WgXcQ").unwrap().unwrap();
        assert_eq!(exact_result(&link, &metadata).unwrap().title, "Exact");
        server.abort();
    }

    #[tokio::test]
    #[ignore = "live provider network smoke test"]
    async fn exact_track_live_handler_ignores_filters_and_text_length() {
        let root = tempfile::tempdir().unwrap();
        let cfg = Config::for_paths(root.path().join("data"), root.path().join("music"));
        let app = AppState::new(std::sync::Arc::new(Mutex::new(crate::db::open_memory().unwrap())), cfg);
        for (raw, source) in [
            (format!("https://youtu.be/dQw4w9WgXcQ?si={}", "a".repeat(200)), "youtube"),
            ("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC".into(), "spotify"),
            ("https://soundcloud.com/forss/flickermood".into(), "soundcloud"),
        ] {
            let query = HashMap::from([("q".into(),raw), ("sources".into(), "unselected".into()), ("type".into(), "playlists".into())]);
            let result = web_search_handler(State(app.clone()), Query(query)).await.unwrap().0;
            assert_eq!(result["sourcesUsed"], json!([source]));
            assert_eq!(result["results"].as_array().unwrap().len(), 1);
            assert_eq!(result["results"][0]["source"], source);
            assert_eq!(result["results"][0]["kind"], "track");
            assert!(!result["results"][0]["title"].as_str().unwrap().is_empty());
            assert!(result["warnings"].as_array().unwrap().is_empty());
        }
        assert!(app.web_search_cache.lock().unwrap().is_empty());
    }
    #[tokio::test]
    #[ignore = "live public short-link and share-variant smoke test"]
    async fn exact_track_live_short_links_keep_identity() {
        for (raw, source, url, title, artist) in [
            ("https://spotify.link/2Po6w4iLQWb", "spotify", "https://open.spotify.com/track/7MXVkk9YMctZqd1Srtv4MB", "Starboy", "The Weeknd"),
            ("https://on.soundcloud.com/X4X7zUCHRWRVoe429", "soundcloud", "https://soundcloud.com/theavamia/break", "BREAK", "Ava Mia"),
            ("https://m.soundcloud.com/forss/flickermood?in=forss/sets/example&si=share&utm_source=clipboard", "soundcloud", "https://soundcloud.com/forss/flickermood", "Flickermood", "Forss"),
            ("https://www.soundcloud.com/forss/flickermood?utm_campaign=social_sharing", "soundcloud", "https://soundcloud.com/forss/flickermood", "Flickermood", "Forss"),
        ] {
            let result = lookup_exact_track(exact_track_link(raw).unwrap().unwrap()).await.unwrap();
            assert_eq!(result.source, source);
            assert_eq!(result.url, url);
            assert_eq!(result.title, title);
            assert!(result.artist.contains(artist));
            assert_eq!(result.downloader, if source == "spotify" { "spotdl" } else { "yt-dlp" });
        }
    }

    #[test]
    fn exact_track_url_size_limit_is_separate_from_text_limit() {
        let base = "https://youtu.be/dQw4w9WgXcQ?si=";
        let accepted = format!("{base}{}", "a".repeat(4096 - base.len()));
        assert!(exact_track_link(&accepted).unwrap().is_some());
        assert!(exact_track_link(&(accepted + "a")).is_err());
        for raw in [
            "https://www.soundcloud.com/forss/flickermood?si=share&utm_medium=text",
            "https://m.soundcloud.com/forss/flickermood?in=forss/sets/example",
            "https://soundcloud.com/forss/flickermood/",
        ] {
            assert_eq!(exact_track_link(raw).unwrap().unwrap().url, "https://soundcloud.com/forss/flickermood");
        }
    }    #[test]
    fn exact_track_spotify_share_page_requires_designated_unique_track() {
        let page = r#"<a href="https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC">Recommendation</a><a class="secondary-action" href="https://open.spotify.com/track/7MXVkk9YMctZqd1Srtv4MB?si=share&amp;nd=1">Open in browser</a>"#;
        let result = spotify_share_destination(page).unwrap();
        assert_eq!(result.url, "https://open.spotify.com/track/7MXVkk9YMctZqd1Srtv4MB");
        for bad in [
            r#"<script>location='https://open.spotify.com/track/7MXVkk9YMctZqd1Srtv4MB'</script>"#,
            r#"<a href="https://open.spotify.com/track/7MXVkk9YMctZqd1Srtv4MB">Unrelated</a>"#,
            r#"<a class="secondary-action" href="https://evil.example/track/7MXVkk9YMctZqd1Srtv4MB">Open</a>"#,
            r#"<a class="secondary-action" href="https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M">Open</a>"#,
        ] {
            assert!(spotify_share_destination(bad).is_err());
        }
        let conflicting = format!("{page}<a class=\"secondary-action\" href=\"https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC\">Other</a>");
        assert!(spotify_share_destination(&conflicting).is_err());
        assert_eq!(exact_track_link("https://spotify.app.link/2Po6w4iLQWb").unwrap().unwrap().source, "spotify");
    }}
