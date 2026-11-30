use crate::{
    db::{self, now_secs},
    error::{ApiError, ApiResult},
    file_ops::{self, OrganizeRequest},
    metadata,
    models::get_track,
    providers,
    scanner::store_artwork,
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::Ordering,
};

/// Extensible music metadata provider identifiers.
/// Future browser-backed providers (e.g., `Obscura`) plug into `ProviderId` and `query_provider`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    MusicBrainz,
    Itunes,
    Deezer,
}

impl ProviderId {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProviderId::MusicBrainz => "musicbrainz",
            ProviderId::Itunes => "itunes",
            ProviderId::Deezer => "deezer",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "musicbrainz" | "mb" => Some(ProviderId::MusicBrainz),
            "itunes" | "apple" => Some(ProviderId::Itunes),
            "deezer" => Some(ProviderId::Deezer),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectTrackRef {
    MusicBrainzRecording(String),
    MusicBrainzTrack(String),
    MusicBrainzRelease(String),
    ItunesTrack { id: String, country: Option<String> },
    ItunesAlbum { id: String, country: Option<String> },
    DeezerTrack(String),
    DeezerShortLink(String),
}

impl DirectTrackRef {
    pub fn provider(&self) -> ProviderId {
        match self {
            DirectTrackRef::MusicBrainzRecording(_)
            | DirectTrackRef::MusicBrainzTrack(_)
            | DirectTrackRef::MusicBrainzRelease(_) => ProviderId::MusicBrainz,
            DirectTrackRef::ItunesTrack { .. } | DirectTrackRef::ItunesAlbum { .. } => {
                ProviderId::Itunes
            }
            DirectTrackRef::DeezerTrack(_) | DirectTrackRef::DeezerShortLink(_) => {
                ProviderId::Deezer
            }
        }
    }
}

fn valid_mbid(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.len() != 36 {
        return None;
    }
    for (idx, b) in trimmed.bytes().enumerate() {
        let is_hyphen = matches!(idx, 8 | 13 | 18 | 23);
        if is_hyphen {
            if b != b'-' {
                return None;
            }
        } else if !b.is_ascii_hexdigit() {
            return None;
        }
    }
    Some(trimmed.to_ascii_lowercase())
}

fn strip_itunes_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let digits = trimmed
        .strip_prefix("id")
        .or_else(|| trimmed.strip_prefix("ID"))
        .unwrap_or(trimmed);
    if !digits.is_empty() && digits.len() <= 20 && digits.bytes().all(|b| b.is_ascii_digit()) {
        Some(digits.to_string())
    } else {
        None
    }
}

/// Parse a direct MusicBrainz, Apple Music / iTunes, or Deezer track or album/release URL (or `mbid:<uuid>`).
pub fn parse_direct_track_url(raw: &str) -> Option<DirectTrackRef> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return None;
    }
    if let Some((prefix, rest)) = trimmed.split_once(':') {
        if prefix.eq_ignore_ascii_case("mbid") || prefix.eq_ignore_ascii_case("musicbrainz") {
            return valid_mbid(rest).map(DirectTrackRef::MusicBrainzRecording);
        }
    }
    let url = reqwest::Url::parse(trimmed).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let segs: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();

    if matches!(
        host.as_str(),
        "musicbrainz.org" | "www.musicbrainz.org" | "beta.musicbrainz.org"
    ) {
        if segs.len() < 2 {
            return None;
        }
        let kind = segs[0].to_ascii_lowercase();
        let mbid = valid_mbid(segs[1])?;
        return match kind.as_str() {
            "recording" => Some(DirectTrackRef::MusicBrainzRecording(mbid)),
            "track" => Some(DirectTrackRef::MusicBrainzTrack(mbid)),
            "release" => Some(DirectTrackRef::MusicBrainzRelease(mbid)),
            _ => None,
        };
    }

    if matches!(
        host.as_str(),
        "music.apple.com" | "itunes.apple.com" | "geo.music.apple.com" | "geo.itunes.apple.com"
    ) {
        if segs.is_empty() {
            return None;
        }
        let has_cc = segs[0].len() == 2 && segs[0].bytes().all(|b| b.is_ascii_alphabetic());
        let country = has_cc.then(|| segs[0].to_ascii_lowercase());
        let rest = if has_cc { &segs[1..] } else { &segs[..] };
        if rest.is_empty() {
            return None;
        }
        let route = rest[0].to_ascii_lowercase();
        let track_param = url
            .query_pairs()
            .find(|(k, _)| k == "i")
            .and_then(|(_, v)| strip_itunes_id(&v));
        if route == "album" {
            if let Some(track_id) = track_param {
                return Some(DirectTrackRef::ItunesTrack {
                    id: track_id,
                    country,
                });
            }
            let album_id = rest.last().and_then(|s| strip_itunes_id(s))?;
            return Some(DirectTrackRef::ItunesAlbum {
                id: album_id,
                country,
            });
        }
        if route == "song" {
            let track_id = track_param.or_else(|| rest.last().and_then(|s| strip_itunes_id(s)))?;
            return Some(DirectTrackRef::ItunesTrack {
                id: track_id,
                country,
            });
        }
        return None;
    }

    if matches!(host.as_str(), "link.deezer.com" | "deezer.page.link") {
        if segs.is_empty() {
            return None;
        }
        return Some(DirectTrackRef::DeezerShortLink(url.to_string()));
    }

    if matches!(host.as_str(), "deezer.com" | "www.deezer.com" | "m.deezer.com") {
        let pos = segs.iter().position(|s| s.eq_ignore_ascii_case("track"))?;
        let raw_id = segs.get(pos + 1).copied()?;
        if !raw_id.is_empty() && raw_id.len() <= 20 && raw_id.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(DirectTrackRef::DeezerTrack(raw_id.to_string()));
        }
        return None;
    }

    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecognitionCandidate {
    pub provider: String,
    pub provider_id: String,
    pub title: String,
    pub artist: String,
    pub album_artist: Option<String>,
    pub album: String,
    pub release_date: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    pub genre: Option<String>,
    pub duration_secs: Option<f64>,
    pub artwork_url: Option<String>,
    pub score: f64,
    pub duration_diff_secs: Option<f64>,
}

const NOISE_PHRASES: &[&str] = &[
    "(official music video)",
    "[official music video]",
    "(official video)",
    "[official video]",
    "(official audio)",
    "[official audio]",
    "(lyric video)",
    "[lyric video]",
    "(lyrics)",
    "[lyrics]",
    "(audio)",
    "[audio]",
    "(hd)",
    "[hd]",
    "(hq)",
    "[hq]",
    "[flac]",
    "(flac)",
    "[mp3]",
    "(mp3)",
    "[320kbps]",
    "(320kbps)",
    "(remastered)",
    "[remastered]",
];

/// Strips YouTube/rip noise tags, underscores, and extra whitespace from search text.
pub fn clean_query_text(s: &str) -> String {
    let mut out = s.replace('_', " ");
    loop {
        let lower = out.to_ascii_lowercase();
        let mut stripped = false;
        for phrase in NOISE_PHRASES {
            if let Some(idx) = lower.find(phrase) {
                let end = idx + phrase.len();
                out.replace_range(idx..end, " ");
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }
    let trimmed = out.split_whitespace().collect::<Vec<_>>().join(" ");
    // Trim leading track prefix like "01 - " or "03. " when cleaning raw filenames.
    let digits = trimmed.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits <= 3 {
        let rest = &trimmed[digits..];
        if rest.starts_with(" - ") || rest.starts_with(". ") || rest.starts_with(" – ") {
            let after = rest.trim_start_matches(|c: char| c == '-' || c == '.' || c == ' ' || c == '–').trim();
            if !after.is_empty() {
                return after.to_string();
            }
        }
    }
    trimmed
}

fn is_placeholder(s: &str) -> bool {
    let low = s.trim().to_ascii_lowercase();
    low.is_empty() || low == "unknown artist" || low == "unknown album" || low == "unknown track" || low == "unknown"
}

pub fn build_search_query(title: &str, artist: &str, album: &str) -> String {
    let mut parts = Vec::new();
    let t = clean_query_text(title);
    let a = clean_query_text(artist);
    let al = clean_query_text(album);
    if !is_placeholder(&a) {
        parts.push(a.clone());
    }
    if !is_placeholder(&t) {
        if parts.is_empty() || !t.to_ascii_lowercase().contains(&a.to_ascii_lowercase()) {
            parts.push(t);
        } else if !parts.is_empty() {
            // Track title already includes artist prefix (e.g. "Artist - Song").
            parts.clear();
            parts.push(t);
        }
    }
    if parts.is_empty() && !is_placeholder(&al) {
        parts.push(al);
    }
    parts.join(" ").trim().to_string()
}

fn normalize_for_match(s: &str) -> String {
    clean_query_text(s)
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn levenshtein_sim(a: &str, b: &str) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=bc.len()).collect();
    let mut cur = vec![0usize; bc.len() + 1];
    for (i, &ca) in ac.iter().enumerate() {
        cur[0] = i + 1;
        for (j, &cb) in bc.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let max_len = ac.len().max(bc.len()) as f64;
    (1.0 - (prev[bc.len()] as f64 / max_len)).clamp(0.0, 1.0)
}

fn token_jaccard(a: &str, b: &str) -> f64 {
    let ta: HashSet<&str> = a.split_whitespace().collect();
    let tb: HashSet<&str> = b.split_whitespace().collect();
    if ta.is_empty() && tb.is_empty() {
        return 1.0;
    }
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    let inter = ta.intersection(&tb).count() as f64;
    let union = ta.union(&tb).count() as f64;
    if union == 0.0 { 0.0 } else { inter / union }
}

fn text_similarity(a: &str, b: &str) -> f64 {
    let na = normalize_for_match(a);
    let nb = normalize_for_match(b);
    if na.is_empty() || nb.is_empty() {
        return 0.0;
    }
    0.55 * levenshtein_sim(&na, &nb) + 0.45 * token_jaccard(&na, &nb)
}

pub fn score_candidate(
    q_title: &str,
    q_artist: &str,
    q_album: &str,
    track_duration: Option<f64>,
    cand: &RecognitionCandidate,
) -> f64 {
    let mut weighted_sum = 0.0;
    let mut weight_total = 0.0;
    let mut penalty = 0.0;

    if !is_placeholder(q_title) {
        weighted_sum += 0.50 * text_similarity(q_title, &cand.title);
        weight_total += 0.50;
    }
    if !is_placeholder(q_artist) {
        weighted_sum += 0.32 * text_similarity(q_artist, &cand.artist);
        weight_total += 0.32;
    }
    if !is_placeholder(q_album) && !cand.album.trim().is_empty() {
        weighted_sum += 0.10 * text_similarity(q_album, &cand.album);
        weight_total += 0.10;
    }
    if let (Some(td), Some(cd)) = (track_duration.filter(|&d| d > 1.0), cand.duration_secs.filter(|&d| d > 1.0)) {
        let diff = (td - cd).abs();
        let dur_score = if diff <= 1.5 {
            1.0
        } else if diff <= 4.0 {
            0.85
        } else if diff <= 8.0 {
            0.50
        } else if diff <= 15.0 {
            0.15
        } else {
            penalty += 0.25;
            0.0
        };
        weighted_sum += 0.18 * dur_score;
        weight_total += 0.18;
    }

    if weight_total == 0.0 {
        return 0.0;
    }
    let raw = ((weighted_sum / weight_total) - penalty).clamp(0.0, 1.0);
    (raw * 1000.0).round() / 1000.0
}

fn non_empty_str(v: Option<&str>) -> Option<String> {
    v.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn join_mb_artist_credits(arr: &[Value]) -> Option<String> {
    if arr.is_empty() {
        return None;
    }
    let mut out = String::new();
    for item in arr {
        if let Some(name) = item
            .get("name")
            .and_then(|v| v.as_str())
            .or_else(|| item.get("artist").and_then(|a| a.get("name")).and_then(|v| v.as_str()))
        {
            out.push_str(name);
            if let Some(jp) = item.get("joinphrase").and_then(|v| v.as_str()) {
                out.push_str(jp);
            }
        }
    }
    let trimmed = out.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn parse_musicbrainz_track_from_media(rel: &Value, target_recording_id: &str) -> (Option<i64>, Option<i64>) {
    let Some(media) = rel.get("media").and_then(|m| m.as_array()) else {
        return (None, None);
    };
    for m in media {
        let disc_no = m.get("position").and_then(|p| p.as_i64());
        let tracks = m
            .get("tracks")
            .and_then(|t| t.as_array())
            .or_else(|| m.get("track").and_then(|t| t.as_array()));
        let Some(tracks) = tracks else {
            continue;
        };
        let matched = tracks
            .iter()
            .find(|t| {
                t.get("recording")
                    .and_then(|r| r.get("id"))
                    .and_then(|id| id.as_str())
                    .map(|id| id.eq_ignore_ascii_case(target_recording_id))
                    .unwrap_or(false)
            })
            .or_else(|| if media.len() == 1 && tracks.len() == 1 { tracks.first() } else { None });
        if let Some(tr) = matched {
            let track_no = tr
                .get("position")
                .and_then(|p| p.as_i64())
                .or_else(|| {
                    tr.get("number")
                        .and_then(|n| n.as_str())
                        .and_then(|s| s.parse::<i64>().ok())
                });
            return (track_no, disc_no);
        }
    }
    let first_disc = media.first().and_then(|m| m.get("position")).and_then(|p| p.as_i64());
    let first_track = media.first().and_then(|m| {
        m.get("tracks")
            .and_then(|t| t.as_array())
            .or_else(|| m.get("track").and_then(|t| t.as_array()))
            .and_then(|t| t.first())
            .and_then(|t| {
                t.get("position").and_then(|p| p.as_i64()).or_else(|| {
                    t.get("number")
                        .and_then(|n| n.as_str())
                        .and_then(|s| s.parse::<i64>().ok())
                })
            })
    });
    (first_track, first_disc)
}

fn parse_musicbrainz_recording(rec: &Value) -> Option<RecognitionCandidate> {
    let mbid = non_empty_str(rec.get("id").and_then(|v| v.as_str()))?;
    let title = non_empty_str(rec.get("title").and_then(|v| v.as_str()))?;
    let artist = rec
        .get("artist-credit")
        .and_then(|v| v.as_array())
        .and_then(|a| join_mb_artist_credits(a))
        .unwrap_or_else(|| "Unknown Artist".to_string());

    let releases = rec
        .get("releases")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let best_rel = releases
        .iter()
        .find(|r| r.get("status").and_then(|v| v.as_str()) == Some("Official"))
        .or_else(|| releases.first());

    let release_mbid = best_rel.and_then(|r| non_empty_str(r.get("id").and_then(|v| v.as_str())));
    let album = best_rel
        .and_then(|r| non_empty_str(r.get("title").and_then(|v| v.as_str())))
        .unwrap_or_else(|| "Unknown Album".to_string());
    let album_artist = best_rel
        .and_then(|r| r.get("artist-credit"))
        .and_then(|v| v.as_array())
        .and_then(|a| join_mb_artist_credits(a));
    let release_date = best_rel
        .and_then(|r| non_empty_str(r.get("date").and_then(|v| v.as_str())))
        .or_else(|| non_empty_str(rec.get("first-release-date").and_then(|v| v.as_str())));
    let year = release_date
        .as_deref()
        .and_then(file_ops::parse_year_from_date);

    let (track_no, disc_no) = best_rel
        .map(|r| parse_musicbrainz_track_from_media(r, &mbid))
        .unwrap_or((None, None));
    let genre = rec
        .get("tags")
        .and_then(|v| v.as_array())
        .and_then(|tags| tags.first())
        .and_then(|t| non_empty_str(t.get("name").and_then(|v| v.as_str())));
    let duration_secs = rec
        .get("length")
        .and_then(|v| v.as_f64())
        .filter(|&ms| ms > 0.0)
        .map(|ms| (ms / 100.0).round() / 10.0);
    let artwork_url =
        release_mbid.map(|id| format!("https://coverartarchive.org/release/{id}/front-500"));

    Some(RecognitionCandidate {
        provider: "musicbrainz".to_string(),
        provider_id: mbid,
        title,
        artist,
        album_artist,
        album,
        release_date,
        year,
        track_no,
        disc_no,
        genre,
        duration_secs,
        artwork_url,
        score: 0.0,
        duration_diff_secs: None,
    })
}

fn parse_musicbrainz_response(body: &Value) -> Vec<RecognitionCandidate> {
    let Some(recs) = body.get("recordings").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    recs.iter()
        .filter_map(parse_musicbrainz_recording)
        .collect()
}

fn parse_musicbrainz_release(rel: &Value) -> Vec<RecognitionCandidate> {
    let release_mbid = non_empty_str(rel.get("id").and_then(|v| v.as_str()));
    let album = non_empty_str(rel.get("title").and_then(|v| v.as_str()))
        .unwrap_or_else(|| "Unknown Album".to_string());
    let album_artist = rel
        .get("artist-credit")
        .and_then(|v| v.as_array())
        .and_then(|a| join_mb_artist_credits(a));
    let release_date = non_empty_str(rel.get("date").and_then(|v| v.as_str()));
    let year = release_date
        .as_deref()
        .and_then(file_ops::parse_year_from_date);
    let release_genre = rel
        .get("tags")
        .and_then(|v| v.as_array())
        .and_then(|tags| tags.first())
        .and_then(|t| non_empty_str(t.get("name").and_then(|v| v.as_str())));
    let artwork_url = release_mbid
        .as_deref()
        .map(|id| format!("https://coverartarchive.org/release/{id}/front-500"));

    let Some(media) = rel.get("media").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for m in media {
        let disc_no = m.get("position").and_then(|v| v.as_i64());
        let tracks = m
            .get("tracks")
            .and_then(|v| v.as_array())
            .or_else(|| m.get("track").and_then(|v| v.as_array()));
        let Some(tracks) = tracks else {
            continue;
        };
        for tr in tracks {
            let rec = tr.get("recording");
            let Some(pid) = rec
                .and_then(|r| non_empty_str(r.get("id").and_then(|v| v.as_str())))
                .or_else(|| non_empty_str(tr.get("id").and_then(|v| v.as_str())))
            else {
                continue;
            };
            let Some(title) = non_empty_str(tr.get("title").and_then(|v| v.as_str()))
                .or_else(|| rec.and_then(|r| non_empty_str(r.get("title").and_then(|v| v.as_str()))))
            else {
                continue;
            };
            let artist = tr
                .get("artist-credit")
                .and_then(|v| v.as_array())
                .and_then(|a| join_mb_artist_credits(a))
                .or_else(|| {
                    rec.and_then(|r| r.get("artist-credit"))
                        .and_then(|v| v.as_array())
                        .and_then(|a| join_mb_artist_credits(a))
                })
                .or_else(|| album_artist.clone())
                .unwrap_or_else(|| "Unknown Artist".to_string());
            let track_no = tr.get("position").and_then(|v| v.as_i64()).or_else(|| {
                tr.get("number")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<i64>().ok())
            });
            let duration_secs = tr
                .get("length")
                .and_then(|v| v.as_f64())
                .or_else(|| rec.and_then(|r| r.get("length").and_then(|v| v.as_f64())))
                .filter(|&ms| ms > 0.0)
                .map(|ms| (ms / 100.0).round() / 10.0);
            let genre = rec
                .and_then(|r| r.get("tags").and_then(|v| v.as_array()))
                .and_then(|tags| tags.first())
                .and_then(|t| non_empty_str(t.get("name").and_then(|v| v.as_str())))
                .or_else(|| release_genre.clone());
            out.push(RecognitionCandidate {
                provider: "musicbrainz".to_string(),
                provider_id: pid,
                title,
                artist,
                album_artist: album_artist.clone(),
                album: album.clone(),
                release_date: release_date.clone(),
                year,
                track_no,
                disc_no,
                genre,
                duration_secs,
                artwork_url: artwork_url.clone(),
                score: 0.0,
                duration_diff_secs: None,
            });
        }
    }
    out
}

pub async fn search_musicbrainz(app: &AppState, query: &str) -> Result<Vec<RecognitionCandidate>, String> {
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }
    app.limiter.wait().await;
    let url = reqwest::Url::parse_with_params(
        "https://musicbrainz.org/ws/2/recording/?fmt=json&limit=8",
        &[("query", query)],
    )
    .map_err(|e| e.to_string())?;
    let resp = app
        .http
        .get(url)
        .send()
        .await
        .map_err(|e| format!("MusicBrainz request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("MusicBrainz returned HTTP {}", resp.status()));
    }
    let v: Value = resp
        .json()
        .await
        .map_err(|e| format!("MusicBrainz JSON parse error: {e}"))?;
    Ok(parse_musicbrainz_response(&v))
}

fn parse_itunes_results(v: &Value) -> Vec<RecognitionCandidate> {
    let results = v.get("results").and_then(|r| r.as_array()).cloned().unwrap_or_default();
    let mut out = Vec::new();
    for item in results {
        let Some(title) = non_empty_str(item.get("trackName").and_then(|v| v.as_str())) else {
            continue;
        };
        let Some(artist) = non_empty_str(item.get("artistName").and_then(|v| v.as_str())) else {
            continue;
        };
        let pid = item
            .get("trackId")
            .and_then(|v| v.as_i64())
            .map(|id| id.to_string())
            .unwrap_or_default();
        let release_date = non_empty_str(item.get("releaseDate").and_then(|v| v.as_str()))
            .map(|d| d.chars().take(10).collect::<String>());
        let year = release_date.as_deref().and_then(file_ops::parse_year_from_date);
        let artwork_url = non_empty_str(item.get("artworkUrl100").and_then(|v| v.as_str()))
            .map(|u| u.replace("100x100bb", "600x600bb"));
        let duration_secs = item
            .get("trackTimeMillis")
            .and_then(|v| v.as_f64())
            .filter(|&ms| ms > 0.0)
            .map(|ms| (ms / 100.0).round() / 10.0);

        out.push(RecognitionCandidate {
            provider: "itunes".to_string(),
            provider_id: pid,
            title,
            artist,
            album_artist: non_empty_str(item.get("collectionArtistName").and_then(|v| v.as_str())),
            album: non_empty_str(item.get("collectionName").and_then(|v| v.as_str()))
                .unwrap_or_else(|| "Unknown Album".to_string()),
            release_date,
            year,
            track_no: item.get("trackNumber").and_then(|v| v.as_i64()),
            disc_no: item.get("discNumber").and_then(|v| v.as_i64()),
            genre: non_empty_str(item.get("primaryGenreName").and_then(|v| v.as_str())),
            duration_secs,
            artwork_url,
            score: 0.0,
            duration_diff_secs: None,
        });
    }
    out
}

pub async fn search_itunes(app: &AppState, query: &str) -> Result<Vec<RecognitionCandidate>, String> {
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }
    let url = reqwest::Url::parse_with_params(
        "https://itunes.apple.com/search?media=music&entity=song&limit=10",
        &[("term", query)],
    )
    .map_err(|e| e.to_string())?;
    let resp = app
        .http
        .get(url)
        .send()
        .await
        .map_err(|e| format!("iTunes request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("iTunes returned HTTP {}", resp.status()));
    }
    let v: Value = resp.json().await.map_err(|e| format!("iTunes JSON error: {e}"))?;
    Ok(parse_itunes_results(&v))
}

fn parse_deezer_track_item(item: &Value) -> Option<RecognitionCandidate> {
    let title = non_empty_str(item.get("title").and_then(|v| v.as_str()))?;
    let artist = item
        .get("artist")
        .and_then(|a| non_empty_str(a.get("name").and_then(|v| v.as_str())))?;
    let pid = item
        .get("id")
        .and_then(|v| v.as_i64())
        .map(|id| id.to_string())
        .unwrap_or_default();
    let album_obj = item.get("album");
    let album = album_obj
        .and_then(|a| non_empty_str(a.get("title").and_then(|v| v.as_str())))
        .unwrap_or_else(|| "Unknown Album".to_string());
    let artwork_url = album_obj
        .and_then(|a| non_empty_str(a.get("cover_xl").and_then(|v| v.as_str())))
        .or_else(|| album_obj.and_then(|a| non_empty_str(a.get("cover_big").and_then(|v| v.as_str()))));
    let release_date = non_empty_str(item.get("release_date").and_then(|v| v.as_str()))
        .or_else(|| album_obj.and_then(|a| non_empty_str(a.get("release_date").and_then(|v| v.as_str()))));
    let year = release_date
        .as_deref()
        .and_then(file_ops::parse_year_from_date);
    let duration_secs = item.get("duration").and_then(|v| v.as_f64()).filter(|&d| d > 0.0);

    Some(RecognitionCandidate {
        provider: "deezer".to_string(),
        provider_id: pid,
        title,
        artist,
        album_artist: None,
        album,
        release_date,
        year,
        track_no: item.get("track_position").and_then(|v| v.as_i64()),
        disc_no: item.get("disk_number").and_then(|v| v.as_i64()),
        genre: None,
        duration_secs,
        artwork_url,
        score: 0.0,
        duration_diff_secs: None,
    })
}

pub async fn search_deezer(app: &AppState, query: &str) -> Result<Vec<RecognitionCandidate>, String> {
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }
    let url = reqwest::Url::parse_with_params("https://api.deezer.com/search/track?limit=10", &[("q", query)])
        .map_err(|e| e.to_string())?;
    let resp = app
        .http
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Deezer request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Deezer returned HTTP {}", resp.status()));
    }
    let v: Value = resp.json().await.map_err(|e| format!("Deezer JSON error: {e}"))?;
    if let Some(err_msg) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
        return Err(format!("Deezer API error: {err_msg}"));
    }
    let items = v.get("data").and_then(|d| d.as_array()).cloned().unwrap_or_default();
    Ok(items.iter().filter_map(parse_deezer_track_item).collect())
}

async fn lookup_musicbrainz_recording(app: &AppState, mbid: &str) -> Result<Vec<RecognitionCandidate>, String> {
    app.limiter.wait().await;
    let url = format!(
        "https://musicbrainz.org/ws/2/recording/{mbid}?fmt=json&inc=artist-credits+releases+media+tags"
    );
    let resp = app
        .http
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("MusicBrainz lookup failed: {e}"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("MusicBrainz recording not found".to_string());
    }
    if !resp.status().is_success() {
        return Err(format!("MusicBrainz returned HTTP {}", resp.status()));
    }
    let v: Value = resp
        .json()
        .await
        .map_err(|e| format!("MusicBrainz JSON parse error: {e}"))?;
    Ok(parse_musicbrainz_recording(&v).into_iter().collect())
}

async fn lookup_musicbrainz_track(app: &AppState, track_mbid: &str) -> Result<Vec<RecognitionCandidate>, String> {
    app.limiter.wait().await;
    let url = reqwest::Url::parse_with_params(
        "https://musicbrainz.org/ws/2/recording/?fmt=json&limit=5",
        &[("query", format!("tid:{track_mbid}"))],
    )
    .map_err(|e| e.to_string())?;
    let resp = app
        .http
        .get(url)
        .send()
        .await
        .map_err(|e| format!("MusicBrainz track lookup failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("MusicBrainz returned HTTP {}", resp.status()));
    }
    let v: Value = resp
        .json()
        .await
        .map_err(|e| format!("MusicBrainz JSON parse error: {e}"))?;
    Ok(parse_musicbrainz_response(&v))
}

async fn lookup_musicbrainz_release(app: &AppState, release_mbid: &str) -> Result<Vec<RecognitionCandidate>, String> {
    app.limiter.wait().await;
    let url = format!(
        "https://musicbrainz.org/ws/2/release/{release_mbid}?fmt=json&inc=recordings+artist-credits+media+tags"
    );
    let resp = app
        .http
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("MusicBrainz release lookup failed: {e}"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("MusicBrainz release not found".to_string());
    }
    if !resp.status().is_success() {
        return Err(format!("MusicBrainz returned HTTP {}", resp.status()));
    }
    let v: Value = resp
        .json()
        .await
        .map_err(|e| format!("MusicBrainz JSON parse error: {e}"))?;
    Ok(parse_musicbrainz_release(&v))
}

async fn lookup_itunes(
    app: &AppState,
    id: &str,
    country: Option<&str>,
) -> Result<Vec<RecognitionCandidate>, String> {
    let fetch = |cc: Option<&str>| {
        let mut params = vec![("id", id.to_string()), ("entity", "song".to_string())];
        if let Some(c) = cc {
            params.push(("country", c.to_string()));
        }
        async move {
            let url = reqwest::Url::parse_with_params("https://itunes.apple.com/lookup", &params)
                .map_err(|e| e.to_string())?;
            let resp = app
                .http
                .get(url)
                .send()
                .await
                .map_err(|e| format!("iTunes lookup failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("iTunes returned HTTP {}", resp.status()));
            }
            let v: Value = resp.json().await.map_err(|e| format!("iTunes JSON error: {e}"))?;
            Ok(parse_itunes_results(&v))
        }
    };

    let res = fetch(country).await?;
    if res.is_empty() && country.is_some() {
        return fetch(None).await;
    }
    Ok(res)
}

async fn lookup_deezer_track(app: &AppState, id: &str) -> Result<Vec<RecognitionCandidate>, String> {
    let url = format!("https://api.deezer.com/track/{id}");
    let resp = app
        .http
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Deezer lookup failed: {e}"))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err("Deezer track not found".to_string());
    }
    if !resp.status().is_success() {
        return Err(format!("Deezer returned HTTP {}", resp.status()));
    }
    let v: Value = resp.json().await.map_err(|e| format!("Deezer JSON error: {e}"))?;
    if let Some(err_msg) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
        return Err(format!("Deezer API error: {err_msg}"));
    }
    Ok(parse_deezer_track_item(&v).into_iter().collect())
}

async fn resolve_deezer_short_link(app: &AppState, short_url: &str) -> Result<Vec<RecognitionCandidate>, String> {
    let resp = app
        .http
        .get(short_url)
        .send()
        .await
        .map_err(|e| format!("Could not resolve Deezer short link: {e}"))?;
    let final_url = resp.url().clone();
    let host = final_url.host_str().unwrap_or("").to_ascii_lowercase();
    if !matches!(host.as_str(), "deezer.com" | "www.deezer.com" | "m.deezer.com") {
        return Err("Deezer short link did not resolve to a Deezer track URL".to_string());
    }
    match parse_direct_track_url(final_url.as_str()) {
        Some(DirectTrackRef::DeezerTrack(id)) => lookup_deezer_track(app, &id).await,
        _ => Err("Deezer link does not point to a single track".to_string()),
    }
}

pub async fn run_direct_lookup(
    app: &AppState,
    direct_ref: &DirectTrackRef,
    score_title: &str,
    score_artist: &str,
    score_album: &str,
    track_duration: Option<f64>,
) -> (ProviderId, Vec<RecognitionCandidate>, Vec<String>) {
    let provider = direct_ref.provider();
    let res = match direct_ref {
        DirectTrackRef::MusicBrainzRecording(id) => lookup_musicbrainz_recording(app, id).await,
        DirectTrackRef::MusicBrainzTrack(id) => lookup_musicbrainz_track(app, id).await,
        DirectTrackRef::MusicBrainzRelease(id) => lookup_musicbrainz_release(app, id).await,
        DirectTrackRef::ItunesTrack { id, country }
        | DirectTrackRef::ItunesAlbum { id, country } => {
            lookup_itunes(app, id, country.as_deref()).await
        }
        DirectTrackRef::DeezerTrack(id) => lookup_deezer_track(app, id).await,
        DirectTrackRef::DeezerShortLink(url) => resolve_deezer_short_link(app, url).await,
    };
    let mut warnings = Vec::new();
    let mut candidates = match res {
        Ok(list) => list,
        Err(err) => {
            warnings.push(format!("{}: {err}", provider.as_str()));
            Vec::new()
        }
    };
    for cand in &mut candidates {
        cand.score = score_candidate(score_title, score_artist, score_album, track_duration, cand);
        cand.duration_diff_secs = match (track_duration.filter(|&d| d > 0.0), cand.duration_secs) {
            (Some(td), Some(cd)) => Some(((cd - td) * 10.0).round() / 10.0),
            _ => None,
        };
    }
    if candidates.len() > 1 {
        candidates.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    }
    (provider, candidates, warnings)
}

async fn query_provider(app: &AppState, id: ProviderId, query: &str) -> Result<Vec<RecognitionCandidate>, String> {
    match id {
        ProviderId::MusicBrainz => search_musicbrainz(app, query).await,
        ProviderId::Itunes => search_itunes(app, query).await,
        ProviderId::Deezer => search_deezer(app, query).await,
    }
}

fn select_providers(conn: &rusqlite::Connection, requested: Option<&[String]>) -> Vec<ProviderId> {
    let mut ids = Vec::new();
    match requested {
        Some(list) if !list.is_empty() => {
            for s in list {
                if let Some(p) = ProviderId::from_name(s) {
                    if !ids.contains(&p) {
                        ids.push(p);
                    }
                }
            }
        }
        _ => {
            for p in [ProviderId::MusicBrainz, ProviderId::Itunes, ProviderId::Deezer] {
                if providers::is_enabled(conn, p.as_str()) {
                    ids.push(p);
                }
            }
        }
    }
    ids
}

#[allow(clippy::too_many_arguments)]
pub async fn run_provider_search(
    app: &AppState,
    query: &str,
    score_title: &str,
    score_artist: &str,
    score_album: &str,
    track_duration: Option<f64>,
    provider_list: &[ProviderId],
) -> (Vec<RecognitionCandidate>, Vec<String>) {
    let mut futures = Vec::with_capacity(provider_list.len());
    for &p in provider_list {
        let q = query.to_string();
        futures.push(async move { (p, query_provider(app, p, &q).await) });
    }
    // Poll concurrently (MusicBrainz calls `app.limiter` internally).
    let mut candidates = Vec::new();
    let mut warnings = Vec::new();
    for (p, res) in join_all_serial_safe(futures).await {
        match res {
            Ok(mut list) => candidates.append(&mut list),
            Err(err) => warnings.push(format!("{}: {err}", p.as_str())),
        }
    }

    for cand in &mut candidates {
        cand.score = score_candidate(score_title, score_artist, score_album, track_duration, cand);
        cand.duration_diff_secs = match (track_duration.filter(|&d| d > 0.0), cand.duration_secs) {
            (Some(td), Some(cd)) => Some(((cd - td) * 10.0).round() / 10.0),
            _ => None,
        };
    }
    candidates.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    (candidates, warnings)
}

async fn join_all_serial_safe<F, T>(futs: Vec<F>) -> Vec<T>
where
    F: std::future::Future<Output = T> + Send,
    T: Send,
{
    let mut handles = Vec::with_capacity(futs.len());
    // Run concurrently without adding an external `futures` crate dependency.
    let mut iter = futs.into_iter();
    match (iter.next(), iter.next(), iter.next()) {
        (Some(f1), Some(f2), Some(f3)) => {
            let (r1, r2, r3) = tokio::join!(f1, f2, f3);
            handles.extend([r1, r2, r3]);
        }
        (Some(f1), Some(f2), None) => {
            let (r1, r2) = tokio::join!(f1, f2);
            handles.extend([r1, r2]);
        }
        (Some(f1), None, None) => {
            handles.push(f1.await);
        }
        (None, None, None) => {}
        _ => {}
    }
    for f in iter {
        handles.push(f.await);
    }
    handles
}

struct TrackMetaRow {
    title: String,
    artist: String,
    album: String,
    duration_secs: f64,
    metadata_locked: bool,
}

fn load_track_meta(conn: &rusqlite::Connection, id: i64) -> ApiResult<TrackMetaRow> {
    conn.query_row(
        "SELECT title, artist, album, duration_secs, metadata_locked FROM tracks WHERE id = ?1",
        params![id],
        |r| {
            Ok(TrackMetaRow {
                title: r.get(0)?,
                artist: r.get(1)?,
                album: r.get(2)?,
                duration_secs: r.get(3)?,
                metadata_locked: r.get::<_, i64>(4)? != 0,
            })
        },
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Track not found"),
        other => other.into(),
    })
}

pub async fn search_handler(
    State(app): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let track_meta = if let Some(tid) = q.get("trackId").and_then(|v| v.parse::<i64>().ok()) {
        let conn = app.db.lock().unwrap();
        Some(load_track_meta(&conn, tid)?)
    } else {
        None
    };

    let raw_uncleaned = q.get("q").map(|s| s.trim().to_string()).unwrap_or_default();
    if let Some(direct_ref) = parse_direct_track_url(&raw_uncleaned) {
        let title = track_meta.as_ref().map(|t| t.title.clone()).unwrap_or_default();
        let artist = track_meta.as_ref().map(|t| t.artist.clone()).unwrap_or_default();
        let album = track_meta.as_ref().map(|t| t.album.clone()).unwrap_or_default();
        let track_dur = track_meta.as_ref().map(|t| t.duration_secs);
        let (provider, candidates, warnings) =
            run_direct_lookup(&app, &direct_ref, &title, &artist, &album, track_dur).await;
        return Ok(Json(json!({
            "query": raw_uncleaned,
            "providersUsed": [provider.as_str()],
            "warnings": warnings,
            "candidates": candidates,
            "directLookup": true,
        })));
    }

    let raw_q = q.get("q").map(|s| clean_query_text(s)).unwrap_or_default();
    let title = q
        .get("title")
        .cloned()
        .or_else(|| track_meta.as_ref().map(|t| t.title.clone()))
        .unwrap_or_else(|| raw_q.clone());
    let artist = q
        .get("artist")
        .cloned()
        .or_else(|| track_meta.as_ref().map(|t| t.artist.clone()))
        .unwrap_or_default();
    let album = q
        .get("album")
        .cloned()
        .or_else(|| track_meta.as_ref().map(|t| t.album.clone()))
        .unwrap_or_default();
    let track_dur = track_meta.as_ref().map(|t| t.duration_secs);

    let search_q = if !raw_q.is_empty() {
        raw_q
    } else {
        build_search_query(&title, &artist, &album)
    };
    if search_q.is_empty() {
        return Err(ApiError::bad_request("Provide 'q', 'title', or a valid 'trackId'"));
    }

    let req_providers: Option<Vec<String>> = q.get("providers").map(|s| {
        s.split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect()
    });
    let providers_used = {
        let conn = app.db.lock().unwrap();
        select_providers(&conn, req_providers.as_deref())
    };
    if providers_used.is_empty() {
        return Err(ApiError::bad_request("No recognition providers enabled"));
    }

    let (candidates, warnings) = run_provider_search(
        &app,
        &search_q,
        &title,
        &artist,
        &album,
        track_dur,
        &providers_used,
    )
    .await;

    Ok(Json(json!({
        "query": search_q,
        "providersUsed": providers_used.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
        "warnings": warnings,
        "candidates": candidates,
    })))
}

pub async fn lookup_url_handler(
    State(app): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let raw_url = q
        .get("url")
        .or_else(|| q.get("q"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::bad_request("Provide a MusicBrainz, Apple Music / iTunes, or Deezer URL in 'url'"))?;

    let direct_ref = parse_direct_track_url(&raw_url).ok_or_else(|| {
        ApiError::bad_request(
            "Unsupported link: paste a MusicBrainz (/recording/, /track/, /release/), Apple Music / iTunes (?i=songId, /song/, /album/), or Deezer (/track/) link",
        )
    })?;

    let track_meta = if let Some(tid) = q.get("trackId").and_then(|v| v.parse::<i64>().ok()) {
        let conn = app.db.lock().unwrap();
        Some(load_track_meta(&conn, tid)?)
    } else {
        None
    };

    let title = track_meta.as_ref().map(|t| t.title.clone()).unwrap_or_default();
    let artist = track_meta.as_ref().map(|t| t.artist.clone()).unwrap_or_default();
    let album = track_meta.as_ref().map(|t| t.album.clone()).unwrap_or_default();
    let track_dur = track_meta.as_ref().map(|t| t.duration_secs);

    let (provider, candidates, warnings) =
        run_direct_lookup(&app, &direct_ref, &title, &artist, &album, track_dur).await;

    Ok(Json(json!({
        "query": raw_url,
        "providersUsed": [provider.as_str()],
        "warnings": warnings,
        "candidates": candidates,
        "directLookup": true,
    })))
}

#[derive(Debug, Clone)]
pub struct ApplyOptions {
    pub apply_metadata: bool,
    pub apply_artwork: bool,
    pub fetch_lyrics: bool,
    pub write_file_tags: bool,
    pub organize_file: bool,
    pub lock_metadata: bool,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self {
            apply_metadata: true,
            apply_artwork: true,
            fetch_lyrics: true,
            write_file_tags: false,
            organize_file: false,
            lock_metadata: true,
        }
    }
}

pub async fn apply_candidate(
    app: &AppState,
    track_id: i64,
    cand: &RecognitionCandidate,
    opts: &ApplyOptions,
) -> ApiResult<Value> {
    if (opts.write_file_tags || opts.organize_file) && !app.storage.is_writable(app).await {
        return Err(ApiError::conflict(
            "Music library is mounted read-only; disable file tag writing and moving",
        ));
    }
    {
        let conn = app.db.lock().unwrap();
        load_track_meta(&conn, track_id)?;
    }

    let mut warnings: Vec<String> = Vec::new();
    let mut artwork_applied = false;
    let mut lyrics_found = false;
    let mut file_tags_written = false;
    let mut moved_to: Option<String> = None;

    if opts.apply_metadata {
        let eff_album_artist = cand
            .album_artist
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cand.artist)
            .to_string();
        let eff_year = cand
            .year
            .or_else(|| cand.release_date.as_deref().and_then(file_ops::parse_year_from_date));
        let mbid = (cand.provider == "musicbrainz" && !cand.provider_id.is_empty())
            .then(|| cand.provider_id.clone());

        let conn = app.db.lock().unwrap();
        conn.execute(
            "UPDATE tracks SET
                title = ?1,
                artist = ?2,
                album_artist = ?3,
                album = ?4,
                release_date = COALESCE(?5, release_date),
                year = COALESCE(?6, year),
                track_no = COALESCE(?7, track_no),
                disc_no = COALESCE(?8, disc_no),
                genre = COALESCE(?9, genre),
                mbid = COALESCE(?10, mbid),
                provider_source = ?11,
                recognition_status = 'matched',
                metadata_locked = ?12
             WHERE id = ?13",
            params![
                cand.title.trim(),
                cand.artist.trim(),
                eff_album_artist,
                cand.album.trim(),
                cand.release_date,
                eff_year,
                cand.track_no,
                cand.disc_no,
                cand.genre,
                mbid,
                cand.provider,
                i64::from(opts.lock_metadata),
                track_id
            ],
        )?;
    } else if opts.lock_metadata {
        let conn = app.db.lock().unwrap();
        conn.execute("UPDATE tracks SET metadata_locked = 1 WHERE id = ?1", params![track_id])?;
    }

    if opts.apply_artwork {
        if let Some(url) = cand.artwork_url.as_deref().filter(|u| !u.trim().is_empty()) {
            if let Some(bytes) = metadata::download_image(app, url).await {
                let conn = app.db.lock().unwrap();
                if let Ok(art_id) = store_artwork(&conn, &app.cfg, &bytes) {
                    conn.execute(
                        "UPDATE tracks SET artwork_id = ?1, artwork_source = ?2, artwork_checked_at = ?3 WHERE id = ?4",
                        params![art_id, format!("recognition:{}", cand.provider), now_secs(), track_id],
                    )?;
                    artwork_applied = true;
                }
            } else {
                warnings.push("Cover art URL could not be downloaded or decoded".to_string());
            }
        }
    }

    if opts.fetch_lyrics {
        let (title, artist, album, dur) = {
            let conn = app.db.lock().unwrap();
            let row = conn.query_row(
                "SELECT title, artist, album, duration_secs FROM tracks WHERE id = ?1",
                params![track_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, f64>(3)?)),
            )?;
            row
        };
        if let Some((synced, plain)) = metadata::fetch_lyrics(app, &title, &artist, &album, dur).await {
            let conn = app.db.lock().unwrap();
            conn.execute(
                "UPDATE tracks SET lyrics_synced = ?1, lyrics_plain = ?2, lyrics_source = 'lrclib', lyrics_checked_at = ?3 WHERE id = ?4",
                params![synced, plain, now_secs(), track_id],
            )?;
            lyrics_found = true;
        }
    }

    if opts.write_file_tags {
        match file_ops::write_track_tags_from_db(app, track_id).await {
            Ok(()) => file_tags_written = true,
            Err(e) => warnings.push(format!("Tag write failed: {}", e.message)),
        }
    }

    if opts.organize_file {
        match file_ops::move_track_file(app, track_id, &OrganizeRequest::default()).await {
            Ok(res) => {
                if res["moved"].as_bool().unwrap_or(false) {
                    moved_to = res["toRelPath"].as_str().map(str::to_string);
                }
            }
            Err(e) => warnings.push(format!("Organize failed: {}", e.message)),
        }
    }

    crate::romaji::refresh_track_romaji(app, track_id).await;

    let conn = app.db.lock().unwrap();
    Ok(json!({
        "track": get_track(&conn, track_id)?,
        "artworkApplied": artwork_applied,
        "lyricsFound": lyrics_found,
        "fileTagsWritten": file_tags_written,
        "movedTo": moved_to,
        "warnings": warnings,
    }))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecognizeTrackBody {
    pub providers: Option<Vec<String>>,
    pub apply_if_confident: Option<bool>,
    pub min_confidence: Option<f64>,
    pub write_file_tags: Option<bool>,
    pub organize_file: Option<bool>,
}

pub async fn recognize_track_handler(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    body: Option<Json<RecognizeTrackBody>>,
) -> ApiResult<Json<Value>> {
    let body = body.map(|b| b.0).unwrap_or_default();
    let (meta, providers_used) = {
        let conn = app.db.lock().unwrap();
        let m = load_track_meta(&conn, id)?;
        let p = select_providers(&conn, body.providers.as_deref());
        (m, p)
    };
    if providers_used.is_empty() {
        return Err(ApiError::bad_request("No recognition providers enabled"));
    }
    let query = build_search_query(&meta.title, &meta.artist, &meta.album);
    if query.is_empty() {
        return Err(ApiError::bad_request("Insufficient track metadata to query providers"));
    }

    let (candidates, mut warnings) = run_provider_search(
        &app,
        &query,
        &meta.title,
        &meta.artist,
        &meta.album,
        Some(meta.duration_secs),
        &providers_used,
    )
    .await;

    let best = candidates.first().cloned();
    let min_conf = body.min_confidence.unwrap_or(0.78).clamp(0.0, 1.0);
    let auto_apply = body.apply_if_confident.unwrap_or(false) && !meta.metadata_locked;
    let mut applied = false;

    if auto_apply {
        if let Some(cand) = &best {
            if cand.score >= min_conf {
                let opts = ApplyOptions {
                    apply_metadata: true,
                    apply_artwork: true,
                    fetch_lyrics: true,
                    write_file_tags: body.write_file_tags.unwrap_or(false),
                    organize_file: body.organize_file.unwrap_or(false),
                    lock_metadata: false,
                };
                match apply_candidate(&app, id, cand, &opts).await {
                    Ok(v) => {
                        applied = true;
                        if let Some(ws) = v["warnings"].as_array() {
                            for w in ws.iter().filter_map(|x| x.as_str()) {
                                warnings.push(w.to_string());
                            }
                        }
                    }
                    Err(e) => warnings.push(e.message),
                }
            }
        }
    }

    let status = if applied {
        "matched"
    } else if candidates.is_empty() {
        "unmatched"
    } else {
        "needs_review"
    };

    if !applied && !meta.metadata_locked {
        let conn = app.db.lock().unwrap();
        let _ = conn.execute(
            "UPDATE tracks SET recognition_status = ?1 WHERE id = ?2 AND metadata_locked = 0",
            params![status, id],
        );
    }

    let conn = app.db.lock().unwrap();
    Ok(Json(json!({
        "status": status,
        "applied": applied,
        "best": best,
        "candidates": candidates,
        "warnings": warnings,
        "track": get_track(&conn, id)?,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchTrackBody {
    pub candidate: RecognitionCandidate,
    pub apply_metadata: Option<bool>,
    pub apply_artwork: Option<bool>,
    pub fetch_lyrics: Option<bool>,
    pub write_file_tags: Option<bool>,
    pub organize_file: Option<bool>,
    pub lock_metadata: Option<bool>,
}

pub async fn match_track_handler(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<MatchTrackBody>,
) -> ApiResult<Json<Value>> {
    let opts = ApplyOptions {
        apply_metadata: b.apply_metadata.unwrap_or(true),
        apply_artwork: b.apply_artwork.unwrap_or(true),
        fetch_lyrics: b.fetch_lyrics.unwrap_or(true),
        write_file_tags: b.write_file_tags.unwrap_or(false),
        organize_file: b.organize_file.unwrap_or(false),
        lock_metadata: b.lock_metadata.unwrap_or(true),
    };
    let result = apply_candidate(&app, id, &b.candidate, &opts).await?;
    Ok(Json(result))
}

/// Auto-recognizes one track (used both by background worker and batch loop).
pub async fn auto_recognize_single(
    app: &AppState,
    id: i64,
    min_confidence: f64,
    write_tags: bool,
    organize_file: bool,
) -> &'static str {
    let (meta, providers_used) = {
        let conn = app.db.lock().unwrap();
        let Ok(m) = load_track_meta(&conn, id) else {
            return "failed";
        };
        let p = select_providers(&conn, None);
        (m, p)
    };
    if meta.metadata_locked {
        return "skipped";
    }
    if providers_used.is_empty() {
        return "failed";
    }
    let query = build_search_query(&meta.title, &meta.artist, &meta.album);
    if query.is_empty() {
        return "failed";
    }

    let (candidates, warnings) = run_provider_search(
        app,
        &query,
        &meta.title,
        &meta.artist,
        &meta.album,
        Some(meta.duration_secs),
        &providers_used,
    )
    .await;

    if let Some(best) = candidates.first() {
        if best.score >= min_confidence {
            let opts = ApplyOptions {
                apply_metadata: true,
                apply_artwork: true,
                fetch_lyrics: true,
                write_file_tags: write_tags,
                organize_file,
                lock_metadata: false,
            };
            if apply_candidate(app, id, best, &opts).await.is_ok() {
                return "matched";
            }
            return "failed";
        }
    }

    let next_status = if candidates.is_empty() && !warnings.is_empty() {
        return "failed";
    } else if !candidates.is_empty() {
        "needs_review"
    } else {
        "unmatched"
    };

    {
        let conn = app.db.lock().unwrap();
        let _ = conn.execute(
            "UPDATE tracks SET recognition_status = ?1 WHERE id = ?2 AND metadata_locked = 0",
            params![next_status, id],
        );
    }
    "needs_review"
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoRecognizeBody {
    pub min_confidence: Option<f64>,
    pub write_file_tags: Option<bool>,
    pub organize_file: Option<bool>,
    pub track_ids: Option<Vec<i64>>,
}

pub async fn auto_recognize_handler(
    State(app): State<AppState>,
    body: Option<Json<AutoRecognizeBody>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let body = body.map(|b| b.0).unwrap_or_default();
    let min_confidence = body.min_confidence.unwrap_or(0.80).clamp(0.0, 1.0);
    let writable = app.storage.is_writable(&app).await;

    let (ids, default_write_tags) = {
        let conn = app.db.lock().unwrap();
        let default_wt = db::get_bool(&conn, "writeTagsToFiles", false);
        let list: Vec<i64> = if let Some(explicit) = body.track_ids {
            explicit
        } else {
            conn.prepare(
                "SELECT id FROM tracks
                 WHERE metadata_locked = 0 AND recognition_status IN ('unmatched', 'needs_review')
                 ORDER BY added_at DESC",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?
        };
        (list, default_wt)
    };

    let write_tags = body.write_file_tags.unwrap_or(default_write_tags) && writable;
    let organize_file = body.organize_file.unwrap_or(false) && writable;

    let mut snap = app.recognition.snapshot.lock().unwrap();
    if snap.running {
        return Ok((
            StatusCode::ACCEPTED,
            json!({ "started": false, "status": snap.clone() }).into(),
        ));
    }
    app.recognition.cancel.store(false, Ordering::SeqCst);
    *snap = crate::state::AutoRecognitionSnapshot {
        running: !ids.is_empty(),
        processed: 0,
        total: ids.len(),
        matched: 0,
        needs_review: 0,
        failed: 0,
    };
    let initial = snap.clone();
    drop(snap);

    if !ids.is_empty() {
        let st = app.clone();
        tokio::spawn(async move {
            for id in ids {
                if st.recognition.cancel.load(Ordering::SeqCst) {
                    break;
                }
                let outcome = auto_recognize_single(&st, id, min_confidence, write_tags, organize_file).await;
                let mut s = st.recognition.snapshot.lock().unwrap();
                s.processed += 1;
                match outcome {
                    "matched" => s.matched += 1,
                    "needs_review" => s.needs_review += 1,
                    "failed" => s.failed += 1,
                    _ => {}
                }
            }
            let mut s = st.recognition.snapshot.lock().unwrap();
            s.running = false;
        });
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "started": true, "status": initial })),
    ))
}

pub async fn auto_status_handler(State(app): State<AppState>) -> Json<Value> {
    let snap = app.recognition.snapshot.lock().unwrap().clone();
    Json(json!(snap))
}

pub async fn auto_cancel_handler(State(app): State<AppState>) -> Json<Value> {
    app.recognition.cancel.store(true, Ordering::SeqCst);
    Json(json!({ "cancelling": true }))
}

#[cfg(test)]
mod tests {
    use super::{
        parse_deezer_track_item, parse_direct_track_url, parse_itunes_results,
        parse_musicbrainz_recording, parse_musicbrainz_release, DirectTrackRef,
    };
    use serde_json::json;

    #[test]
    fn parses_direct_musicbrainz_itunes_and_deezer_urls() {
        assert_eq!(
            parse_direct_track_url("https://musicbrainz.org/recording/b1a9c0e9-d987-4042-ae91-78d6a3267d69"),
            Some(DirectTrackRef::MusicBrainzRecording(
                "b1a9c0e9-d987-4042-ae91-78d6a3267d69".to_string()
            ))
        );
        assert_eq!(
            parse_direct_track_url("mbid:B1A9C0E9-D987-4042-AE91-78D6A3267D69"),
            Some(DirectTrackRef::MusicBrainzRecording(
                "b1a9c0e9-d987-4042-ae91-78d6a3267d69".to_string()
            ))
        );
        assert_eq!(
            parse_direct_track_url("https://musicbrainz.org/track/a1b2c3d4-0000-4000-8000-000000000001"),
            Some(DirectTrackRef::MusicBrainzTrack(
                "a1b2c3d4-0000-4000-8000-000000000001".to_string()
            ))
        );
        assert_eq!(
            parse_direct_track_url("https://musicbrainz.org/release/a1b2c3d4-0000-4000-8000-000000000002"),
            Some(DirectTrackRef::MusicBrainzRelease(
                "a1b2c3d4-0000-4000-8000-000000000002".to_string()
            ))
        );
        assert_eq!(
            parse_direct_track_url(
                "https://music.apple.com/us/album/better-together/1440857781?i=1440857786"
            ),
            Some(DirectTrackRef::ItunesTrack {
                id: "1440857786".to_string(),
                country: Some("us".to_string()),
            })
        );
        assert_eq!(
            parse_direct_track_url("https://itunes.apple.com/jp/album/id1440857781"),
            Some(DirectTrackRef::ItunesAlbum {
                id: "1440857781".to_string(),
                country: Some("jp".to_string()),
            })
        );
        assert_eq!(
            parse_direct_track_url("https://music.apple.com/song/better-together/1440857786"),
            Some(DirectTrackRef::ItunesTrack {
                id: "1440857786".to_string(),
                country: None,
            })
        );
        assert_eq!(
            parse_direct_track_url("https://www.deezer.com/en/track/3135556"),
            Some(DirectTrackRef::DeezerTrack("3135556".to_string()))
        );
        assert_eq!(
            parse_direct_track_url("https://link.deezer.com/s/312abc"),
            Some(DirectTrackRef::DeezerShortLink(
                "https://link.deezer.com/s/312abc".to_string()
            ))
        );
        assert_eq!(parse_direct_track_url("Daft Punk Discovery"), None);
        assert_eq!(parse_direct_track_url("https://example.com/track/123"), None);
    }

    #[test]
    fn parses_direct_lookup_provider_payloads() {
        let mb_rec = json!({
            "id": "b1a9c0e9-d987-4042-ae91-78d6a3267d69",
            "title": "Bohemian Rhapsody",
            "length": 355106,
            "artist-credit": [{ "name": "Queen", "joinphrase": "" }],
            "tags": [{ "name": "rock" }],
            "releases": [{
                "id": "bda7dae2-1212-40e6-83f6-ebbca5e2e569",
                "title": "A Night at the Opera",
                "status": "Official",
                "date": "1975-11-21",
                "artist-credit": [{ "name": "Queen", "joinphrase": "" }],
                "media": [{
                    "position": 1,
                    "tracks": [
                        {
                            "position": 11,
                            "recording": { "id": "b1a9c0e9-d987-4042-ae91-78d6a3267d69" }
                        }
                    ]
                }]
            }]
        });
        let rec = parse_musicbrainz_recording(&mb_rec).unwrap();
        assert_eq!(rec.title, "Bohemian Rhapsody");
        assert_eq!(rec.album, "A Night at the Opera");
        assert_eq!(rec.track_no, Some(11));
        assert_eq!(rec.disc_no, Some(1));
        assert_eq!(rec.year, Some(1975));

        let mb_rel = json!({
            "id": "bda7dae2-1212-40e6-83f6-ebbca5e2e569",
            "title": "A Night at the Opera",
            "date": "1975-11-21",
            "artist-credit": [{ "name": "Queen", "joinphrase": "" }],
            "media": [{
                "position": 1,
                "tracks": [{
                    "position": 1,
                    "title": "Death on Two Legs",
                    "length": 223000,
                    "recording": { "id": "11111111-1111-4111-8111-111111111111" }
                }]
            }]
        });
        let rel_tracks = parse_musicbrainz_release(&mb_rel);
        assert_eq!(rel_tracks.len(), 1);
        assert_eq!(rel_tracks[0].title, "Death on Two Legs");
        assert_eq!(rel_tracks[0].track_no, Some(1));

        let itunes = parse_itunes_results(&json!({
            "results": [
                { "wrapperType": "collection", "collectionName": "Album Header" },
                {
                    "wrapperType": "track",
                    "trackId": 1440857786,
                    "trackName": "Better Together",
                    "artistName": "Jack Johnson",
                    "collectionName": "In Between Dreams",
                    "releaseDate": "2005-01-01T12:00:00Z",
                    "trackNumber": 1,
                    "discNumber": 1,
                    "trackTimeMillis": 207679,
                    "artworkUrl100": "https://is1-ssl.mzstatic.com/image/100x100bb.jpg"
                }
            ]
        }));
        assert_eq!(itunes.len(), 1);
        assert_eq!(itunes[0].provider_id, "1440857786");
        assert_eq!(
            itunes[0].artwork_url.as_deref(),
            Some("https://is1-ssl.mzstatic.com/image/600x600bb.jpg")
        );

        let dz = parse_deezer_track_item(&json!({
            "id": 3135556,
            "title": "Harder, Better, Faster, Stronger",
            "duration": 226,
            "track_position": 4,
            "disk_number": 1,
            "release_date": "2001-03-12",
            "artist": { "name": "Daft Punk" },
            "album": {
                "title": "Discovery",
                "cover_xl": "https://cdn-images.dzcdn.net/images/cover/x/1000x1000.jpg"
            }
        }))
        .unwrap();
        assert_eq!(dz.provider_id, "3135556");
        assert_eq!(dz.year, Some(2001));
        assert_eq!(dz.track_no, Some(4));
    }
}

