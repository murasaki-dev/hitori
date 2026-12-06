use crate::{
    appearance::image_ext,
    db::{self, now_secs},
    error::ApiResult,
    scanner::{classify_lyrics, store_artwork},
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde_json::{json, Value};
use std::{collections::HashMap, time::Duration};

type Lyrics = (Option<String>, Option<String>);

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|s| s.as_str()).map(|s| s.to_string()).filter(|s| !s.trim().is_empty())
}

fn pick_lyrics(v: &Value) -> Option<Lyrics> {
    if v.get("instrumental").and_then(|b| b.as_bool()).unwrap_or(false) {
        return None;
    }
    let synced = str_field(v, "syncedLyrics");
    let plain = str_field(v, "plainLyrics").or_else(|| synced.as_deref().map(crate::scanner::strip_timestamps));
    if synced.is_none() && plain.is_none() {
        return None;
    }
    // Normalise via classifier when LRCLIB gave only one field.
    if synced.is_none() {
        let (s, p) = classify_lyrics(plain.as_deref().unwrap_or(""));
        return Some((s, p));
    }
    Some((synced, plain))
}

/// Fraction of characters that are replacement placeholders (`?` or U+FFFD).
fn replacement_ratio(text: &str) -> f64 {
    let total = text.chars().count();
    if total == 0 {
        return 0.0;
    }
    let bad = text.chars().filter(|c| *c == '?' || *c == '\u{FFFD}').count();
    bad as f64 / total as f64
}

/// LRC line content after its leading timestamp tags, when the line is timed.
fn timed_line_text(line: &str) -> Option<&str> {
    let mut rest = line.trim();
    let mut timed = false;
    while let Some(stripped) = rest.strip_prefix('[') {
        let Some(end) = stripped.find(']') else { break };
        let tag = &stripped[..end];
        if !tag.as_bytes().first().map(|b| b.is_ascii_digit()).unwrap_or(false) {
            break;
        }
        timed = true;
        rest = stripped[end + 1..].trim_start();
    }
    timed.then_some(rest)
}

/// Fraction of timed synced lines that look like `Japanese / reading / translation`.
fn mixed_language_ratio(synced: &str) -> f64 {
    let mut timed = 0usize;
    let mut mixed = 0usize;
    for line in synced.lines() {
        let Some(text) = timed_line_text(line) else { continue };
        timed += 1;
        let segments = text
            .split(" / ")
            .map(str::trim)
            .filter(|segment| !segment.is_empty())
            .count();
        if segments >= 2 {
            mixed += 1;
        }
    }
    if timed == 0 {
        0.0
    } else {
        mixed as f64 / timed as f64
    }
}

fn is_latin_char(c: char) -> bool {
    matches!(
        c,
        'A'..='Z'
            | 'a'..='z'
            | '\u{00C0}'..='\u{024F}'
            | '\u{1E00}'..='\u{1EFF}'
            | '\u{2C60}'..='\u{2C7F}'
            | '\u{A720}'..='\u{A7FF}'
            | '\u{FB00}'..='\u{FB06}'
            | '\u{FF21}'..='\u{FF3A}'
            | '\u{FF41}'..='\u{FF5A}'
    )
}

/// Whether more than half of the alphabetic characters are Latin script.
fn mostly_latin(text: &str) -> bool {
    let mut total = 0usize;
    let mut latin = 0usize;
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        total += 1;
        if is_latin_char(c) {
            latin += 1;
        }
    }
    total > 0 && latin * 2 > total
}

fn candidate_text(v: &Value) -> String {
    let synced = str_field(v, "syncedLyrics").unwrap_or_default();
    let plain = str_field(v, "plainLyrics").unwrap_or_default();
    if plain.is_empty() {
        synced
    } else if synced.is_empty() {
        plain
    } else {
        format!("{synced}\n{plain}")
    }
}

/// Lower is better: match the duration, avoid placeholder-corrupted text and
/// multilingual `original / reading / translation` lines.
fn score_candidate(value: &Value, track_duration: f64) -> f64 {
    let duration_diff = match (value.get("duration").and_then(|d| d.as_f64()), track_duration) {
        (Some(d), t) if d > 0.0 && t > 0.0 => (d - t).abs(),
        _ => 0.0,
    };
    let text = candidate_text(value);
    let synced = str_field(value, "syncedLyrics").unwrap_or_default();
    let mut score =
        duration_diff + 300.0 * replacement_ratio(&text) + 8.0 * mixed_language_ratio(&synced);
    if synced.is_empty() {
        score += 50.0;
    }
    score
}

fn usable_candidate(v: &Value) -> bool {
    !v.get("instrumental").and_then(|b| b.as_bool()).unwrap_or(false)
        && (str_field(v, "syncedLyrics").is_some() || str_field(v, "plainLyrics").is_some())
}

fn dedup_key(v: &Value) -> String {
    match v.get("id") {
        Some(id) if !id.is_null() => format!("id:{id}"),
        _ => {
            let synced = str_field(v, "syncedLyrics").unwrap_or_default();
            let plain = str_field(v, "plainLyrics").unwrap_or_default();
            format!("text:{synced}\u{0}{plain}")
        }
    }
}

/// Pick the cleanest candidate. Deduplicates `/api/get` + `/api/search` hits and
/// prefers records whose duration is within 5s of the track.
fn choose_candidate<'a>(items: &'a [Value], track_duration: f64) -> Option<&'a Value> {
    let mut seen = std::collections::HashSet::new();
    let mut eligible = Vec::new();
    for item in items {
        if !usable_candidate(item) || !seen.insert(dedup_key(item)) {
            continue;
        }
        eligible.push(item);
    }
    if eligible.is_empty() {
        return None;
    }
    let within_duration = |v: &Value| {
        if track_duration <= 0.0 {
            return true;
        }
        v.get("duration")
            .and_then(|d| d.as_f64())
            .map(|d| (d - track_duration).abs() <= 5.0)
            .unwrap_or(true)
    };
    let mut pool: Vec<&Value> =
        eligible.iter().copied().filter(|v| within_duration(*v)).collect();
    if pool.is_empty() {
        // Nothing matched the duration; fall back to the unfiltered set.
        pool = eligible;
    }
    pool.into_iter().min_by(|a, b| {
        score_candidate(a, track_duration)
            .partial_cmp(&score_candidate(b, track_duration))
            .unwrap_or(std::cmp::Ordering::Equal)
    })
}

fn looks_english(s: &str) -> bool {
    if !mostly_latin(s) {
        return false;
    }
    const STOPWORDS: &[&str] = &[
        "the", "and", "you", "that", "was", "for", "are", "with", "this", "have", "from", "not",
        "but", "what", "all", "when", "your", "can", "will", "just", "know", "never", "dont",
        "cant", "wont", "my", "me", "we", "our", "love", "heart", "night",
    ];
    let mut total = 0usize;
    let mut hits = 0usize;
    let mut accented = 0usize;
    let mut letters = 0usize;
    for ch in s.chars() {
        if ch.is_alphabetic() {
            letters += 1;
            if !ch.is_ascii() {
                accented += 1;
            }
        }
    }
    if letters >= 24 && accented >= 3 && (accented as f64 / letters as f64) >= 0.015 {
        return false;
    }
    for raw in s.split(|c: char| !c.is_ascii_alphabetic() && c != '\'') {
        let w: String = raw.chars().filter(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
        if w.len() < 2 {
            continue;
        }
        total += 1;
        if STOPWORDS.contains(&w.as_str()) {
            hits += 1;
        }
    }
    if total < 12 {
        return true;
    }
    (hits as f64 / total as f64) >= 0.08
}

/// Choose an English plain-text translation without mixing a far-away record.
fn translation_for(chosen: &Value, items: &[Value], track_duration: f64) -> Option<String> {
    let synced = str_field(chosen, "syncedLyrics").unwrap_or_default();
    let synced_latin = mostly_latin(&synced);
    let plain = str_field(chosen, "plainLyrics");
    if let Some(p) = plain.as_ref() {
        if looks_english(p) && !synced_latin {
            return Some(p.clone());
        }
    }
    // Only look elsewhere when the chosen plain is missing or in the same script.
    let same_script = plain
        .as_ref()
        .map(|p| mostly_latin(p) == synced_latin)
        .unwrap_or(true);
    if !same_script {
        return None;
    }
    let chosen_key = dedup_key(chosen);
    let mut best: Option<(f64, String)> = None;
    for item in items {
        if dedup_key(item) == chosen_key || !usable_candidate(item) {
            continue;
        }
        let Some(p) = str_field(item, "plainLyrics") else { continue };
        if !looks_english(&p) {
            continue;
        }
        let Some(d) = item.get("duration").and_then(|d| d.as_f64()) else { continue };
        let diff = if track_duration > 0.0 {
            let diff = (d - track_duration).abs();
            if diff > 5.0 {
                continue;
            }
            diff
        } else {
            0.0
        };
        if best.as_ref().map(|(score, _)| diff < *score).unwrap_or(true) {
            best = Some((diff, p));
        }
    }
    best.map(|(_, plain)| plain)
}

fn select_lyrics(items: &[Value], track_duration: f64) -> Option<Lyrics> {
    let chosen = choose_candidate(items, track_duration)?;
    let (synced, plain) = pick_lyrics(chosen)?;
    let plain = translation_for(chosen, items, track_duration).or(plain);
    Some((synced, plain))
}

pub async fn fetch_lyrics(
    app: &AppState,
    title: &str,
    artist: &str,
    album: &str,
    duration: f64,
) -> Option<Lyrics> {
    let mut items: Vec<Value> = Vec::new();

    app.limiter.wait().await;
    let dur = (duration.round() as i64).to_string();
    if let Ok(resp) = app
        .http
        .get("https://lrclib.net/api/get")
        .query(&[("track_name", title), ("artist_name", artist), ("album_name", album), ("duration", dur.as_str())])
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(v) = resp.json::<Value>().await {
                if v.is_object() {
                    items.push(v);
                }
            }
        }
    }

    app.limiter.wait().await;
    if let Ok(resp) = app
        .http
        .get("https://lrclib.net/api/search")
        .query(&[("track_name", title), ("artist_name", artist)])
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(Value::Array(list)) = resp.json::<Value>().await {
                items.extend(list);
            }
        }
    }

    select_lyrics(&items, duration)
}

pub async fn download_image(app: &AppState, url: &str) -> Option<Vec<u8>> {
    app.limiter.wait().await;
    let resp = app.http.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    if bytes.len() > 15 * 1024 * 1024 {
        return None;
    }
    image_ext(&bytes).filter(|e| *e != "ico")?;
    Some(bytes.to_vec())
}

pub async fn fetch_artwork(app: &AppState, artist: &str, album: &str) -> Option<Vec<u8>> {
    let unknown_artist = artist.is_empty() || artist == "Unknown Artist";
    let term = if unknown_artist { album.to_string() } else { format!("{artist} {album}") };
    let (use_itunes, use_mb) = {
        let conn = app.db.lock().unwrap();
        (
            crate::providers::is_enabled(&conn, "itunes"),
            crate::providers::is_enabled(&conn, "musicbrainz"),
        )
    };
    // 1) iTunes Search
    if use_itunes {
        app.limiter.wait().await;
        let url = reqwest::Url::parse_with_params(
            "https://itunes.apple.com/search?media=music&entity=album&limit=5",
            &[("term", term.as_str())],
        )
        .ok()?;
        if let Ok(resp) = app.http.get(url).send().await {
            if resp.status().is_success() {
                if let Ok(v) = resp.json::<Value>().await {
                    let results = v.get("results").and_then(|r| r.as_array()).cloned().unwrap_or_default();
                    let want = album.to_lowercase();
                    let best = results
                        .iter()
                        .find(|r| {
                            r.get("collectionName")
                                .and_then(|n| n.as_str())
                                .map(|n| n.to_lowercase().contains(&want))
                                .unwrap_or(false)
                        })
                        .or_else(|| results.first());
                    if let Some(art) = best.and_then(|r| r.get("artworkUrl100")).and_then(|u| u.as_str()) {
                        let big = art.replace("100x100bb", "600x600bb");
                        if let Some(bytes) = download_image(app, &big).await {
                            return Some(bytes);
                        }
                    }
                }
            }
        }
    }
    // 2) MusicBrainz + Cover Art Archive
    if use_mb {
        let query = if unknown_artist {
            format!("release:\"{album}\"")
        } else {
            format!("release:\"{album}\" AND artist:\"{artist}\"")
        };
        let url = reqwest::Url::parse_with_params(
            "https://musicbrainz.org/ws/2/release/?fmt=json&limit=3",
            &[("query", query.as_str())],
        )
        .ok()?;
        let resp = app.musicbrainz_get(url).await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let v: Value = resp.json().await.ok()?;
        for rel in v.get("releases").and_then(|r| r.as_array()).cloned().unwrap_or_default() {
            if let Some(mbid) = rel.get("id").and_then(|i| i.as_str()) {
                if let Some(bytes) = download_image(app, &format!("https://coverartarchive.org/release/{mbid}/front-500")).await {
                    return Some(bytes);
                }
            }
        }
    }
    None
}

struct TrackKey {
    id: i64,
    title: String,
    artist: String,
    album_artist: String,
    album: String,
    duration: f64,
}

fn load_key(app: &AppState, id: i64) -> ApiResult<TrackKey> {
    let conn = app.db.lock().unwrap();
    Ok(conn.query_row(
        "SELECT id, title, artist, album_artist, album, duration_secs FROM tracks WHERE id=?1",
        [id],
        |r| {
            Ok(TrackKey {
                id: r.get(0)?,
                title: r.get(1)?,
                artist: r.get(2)?,
                album_artist: r.get(3)?,
                album: r.get(4)?,
                duration: r.get(5)?,
            })
        },
    )?)
}

fn has_spotify_auth_cookies(app: &AppState) -> bool {
    let path = app.cfg.spotify_cookies_path();
    std::fs::read_to_string(&path)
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
        })
}

fn known_spotify_track_id(app: &AppState, track_id: i64) -> Option<String> {
    let conn = app.db.lock().unwrap();
    let url: Option<String> = conn
        .query_row(
            "SELECT source_url FROM download_jobs WHERE track_id = ?1 AND source = 'spotify' ORDER BY created_at DESC LIMIT 1",
            [track_id],
            |r| r.get(0),
        )
        .ok();
    let raw = url?;
    let id = raw.strip_prefix("https://open.spotify.com/track/")?;
    let clean = id.split(['?', '#']).next().unwrap_or(id);
    crate::obscura::valid_spotify_id(clean).then(|| clean.to_string())
}

async fn fetch_spotify_lyrics(
    app: &AppState,
    track_id: i64,
    title: &str,
    artist: &str,
) -> Result<Lyrics, String> {
    if !has_spotify_auth_cookies(app) {
        return Err("Spotify cookies are not synced (configure them in Settings → General)".into());
    }
    let query = if artist.is_empty() || artist.eq_ignore_ascii_case("Unknown Artist") {
        title.to_string()
    } else {
        format!("{artist} {title}")
    };
    let known = known_spotify_track_id(app, track_id);
    let val = crate::obscura::fetch_spotify_lyrics_with_cookies(
        app,
        &query,
        known.as_deref(),
        &app.cfg.spotify_cookies_path(),
    )
    .await?;
    if !val.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        let msg = val
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Spotify returned no lyrics for this track");
        return Err(msg.to_string());
    }
    let synced = str_field(&val, "synced");
    let plain = str_field(&val, "plain")
        .or_else(|| synced.as_deref().map(crate::scanner::strip_timestamps));
    if synced.is_none() && plain.is_none() {
        return Err("Spotify returned empty lyrics".into());
    }
    Ok((synced, plain))
}

/// Fetch lyrics for a track. `force` overwrites existing lyrics (including manual).
pub async fn refresh_lyrics(app: &AppState, id: i64, force: bool) -> ApiResult<bool> {
    Ok(refresh_lyrics_from(app, id, force, "auto").await?.is_some())
}

/// Fetch lyrics using a chosen provider: `"auto"` (LRCLIB with Spotify fallback), `"lrclib"`, or `"spotify"`.
/// Returns `Ok(Some(source_name))` when lyrics were updated, or `Ok(None)` when none were found.
pub async fn refresh_lyrics_from(
    app: &AppState,
    id: i64,
    force: bool,
    source: &str,
) -> ApiResult<Option<&'static str>> {
    let source = match source.trim().to_ascii_lowercase().as_str() {
        "lrclib" => "lrclib",
        "spotify" => "spotify",
        _ => "auto",
    };
    let key = load_key(app, id)?;
    if !force {
        let conn = app.db.lock().unwrap();
        if !crate::providers::is_enabled(&conn, "lrclib") && !has_spotify_auth_cookies(app) {
            return Ok(None);
        }
        let has: bool = conn.query_row(
            "SELECT lyrics_source IS NOT NULL FROM tracks WHERE id=?1",
            [id],
            |r| r.get(0),
        )?;
        if has {
            return Ok(None);
        }
    }

    let mut chosen: Option<(Lyrics, &'static str)> = None;

    if source == "spotify" {
        match fetch_spotify_lyrics(app, id, &key.title, &key.artist).await {
            Ok(lyrics) => chosen = Some((lyrics, "spotify")),
            Err(err) => {
                tracing::warn!("spotify lyrics failed for track {id} ({} - {}): {err}", key.artist, key.title);
                if force {
                    return Err(crate::error::ApiError::unavailable(err));
                }
            }
        }
    } else {
        let lrclib = fetch_lyrics(app, &key.title, &key.artist, &key.album, key.duration).await;
        let has_synced = lrclib.as_ref().is_some_and(|(s, _)| s.is_some());
        if let Some(lyrics) = lrclib {
            chosen = Some((lyrics, "lrclib"));
        }
        // In "auto" mode, fall back to Spotify when LRCLIB has no synced lyrics and Spotify cookies exist.
        if source == "auto" && !has_synced && has_spotify_auth_cookies(app) {
            match fetch_spotify_lyrics(app, id, &key.title, &key.artist).await {
                Ok(sp_lyrics) => {
                    if sp_lyrics.0.is_some() || chosen.is_none() {
                        chosen = Some((sp_lyrics, "spotify"));
                    }
                }
                Err(err) => {
                    tracing::debug!("spotify lyrics fallback failed for {id}: {err}");
                }
            }
        }
    }

    let conn = app.db.lock().unwrap();
    match chosen {
        Some(((synced, plain), src_label)) => {
            conn.execute(
                "UPDATE tracks SET lyrics_synced=?1, lyrics_plain=?2, lyrics_source=?3, lyrics_checked_at=?4 WHERE id=?5",
                rusqlite::params![synced, plain, src_label, now_secs(), id],
            )?;
            Ok(Some(src_label))
        }
        None => {
            conn.execute("UPDATE tracks SET lyrics_checked_at=?1 WHERE id=?2", rusqlite::params![now_secs(), id])?;
            Ok(None)
        }
    }
}

/// Fetch album artwork and link every track of that album lacking embedded/folder art.
pub async fn refresh_artwork(app: &AppState, id: i64, force: bool) -> ApiResult<bool> {
    let key = load_key(app, id)?;
    let found = fetch_artwork(app, &key.artist_for_album(), &key.album).await;
    let conn = app.db.lock().unwrap();
    let sql_where = "album = ?2 AND album_artist = ?3";
    let Some(bytes) = found else {
        conn.execute(
            &format!("UPDATE tracks SET artwork_checked_at=?1 WHERE {sql_where}"),
            rusqlite::params![now_secs(), key.album, key.album_artist],
        )?;
        return Ok(false);
    };
    let art_id = store_artwork(&conn, &app.cfg, &bytes)?;
    conn.execute(
        &format!(
            "UPDATE tracks SET artwork_id=?1, artwork_source='fetched', artwork_checked_at=?4
             WHERE {sql_where} AND (artwork_id IS NULL OR artwork_source='fetched')"
        ),
        rusqlite::params![art_id, key.album, key.album_artist, now_secs()],
    )?;
    if force {
        conn.execute(
            "UPDATE tracks SET artwork_id=?1, artwork_source='fetched', artwork_checked_at=?2 WHERE id=?3",
            rusqlite::params![art_id, now_secs(), key.id],
        )?;
    }
    Ok(true)
}

impl TrackKey {
    fn artist_for_album(&self) -> String {
        if self.album_artist.is_empty() { self.artist.clone() } else { self.album_artist.clone() }
    }
}

pub async fn refresh_lyrics_handler(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let requested = q.get("source").map(String::as_str).unwrap_or("auto");
    let source = refresh_lyrics_from(&app, id, true, requested).await?;
    let conn = app.db.lock().unwrap();
    Ok(Json(json!({
        "found": source.is_some(),
        "source": source,
        "track": crate::models::get_track(&conn, id)?
    })))
}

pub async fn refresh_artwork_handler(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let found = refresh_artwork(&app, id, true).await?;
    let conn = app.db.lock().unwrap();
    Ok(Json(json!({ "found": found, "track": crate::models::get_track(&conn, id)? })))
}

/// One enrichment pass: a few lyrics lookups and a few album artwork lookups.
pub async fn enrichment_pass(app: &AppState) {
    let (want_recognize, write_tags, want_lyrics, want_art) = {
        let conn = app.db.lock().unwrap();
        (
            db::get_bool(&conn, "autoRecognize", false),
            db::get_bool(&conn, "writeTagsToFiles", false),
            db::get_bool(&conn, "autoFetchLyrics", true),
            db::get_bool(&conn, "autoFetchArtwork", true),
        )
    };
    if want_recognize && !app.recognition.snapshot.lock().unwrap().running {
        let ids: Vec<i64> = {
            let conn = app.db.lock().unwrap();
            conn.prepare(
                "SELECT id FROM tracks WHERE metadata_locked = 0 AND recognition_status = 'unmatched'
                 ORDER BY added_at DESC LIMIT 2",
            )
            .and_then(|mut s| s.query_map([], |r| r.get(0)).and_then(|rows| rows.collect()))
            .unwrap_or_default()
        };
        for id in ids {
            crate::recognition::auto_recognize_single(app, id, 0.80, write_tags, false).await;
        }
    }
    if want_lyrics {
        let ids: Vec<i64> = {
            let conn = app.db.lock().unwrap();
            conn.prepare(
                "SELECT id FROM tracks WHERE lyrics_source IS NULL AND lyrics_checked_at IS NULL
                 AND lyrics_synced IS NULL AND lyrics_plain IS NULL ORDER BY added_at DESC LIMIT 5",
            )
            .and_then(|mut s| s.query_map([], |r| r.get(0)).and_then(|rows| rows.collect()))
            .unwrap_or_default()
        };
        for id in ids {
            if let Err(e) = refresh_lyrics(app, id, false).await {
                tracing::debug!("lyrics enrichment failed for {id}: {}", e.message);
            }
        }
    }
    if want_art {
        let ids: Vec<i64> = {
            let conn = app.db.lock().unwrap();
            conn.prepare(
                "SELECT MIN(id) FROM tracks WHERE artwork_id IS NULL AND artwork_checked_at IS NULL
                 AND album <> 'Unknown Album' GROUP BY album, album_artist LIMIT 3",
            )
            .and_then(|mut s| s.query_map([], |r| r.get(0)).and_then(|rows| rows.collect()))
            .unwrap_or_default()
        };
        for id in ids {
            if let Err(e) = refresh_artwork(app, id, false).await {
                tracing::debug!("artwork enrichment failed for {id}: {}", e.message);
            }
        }
    }
}

pub fn spawn_worker(app: AppState) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        loop {
            enrichment_pass(&app).await;
            tokio::time::sleep(Duration::from_secs(20)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        choose_candidate, mixed_language_ratio, replacement_ratio, score_candidate, select_lyrics,
    };
    use serde_json::json;

    #[test]
    fn corrupted_trilingual_loses_to_clean_japanese() {
        let items = vec![
            json!({
                "id": 1,
                "duration": 180.0,
                "instrumental": false,
                "syncedLyrics": "[00:01.00]愛して / サランヘ / 愛して\n[00:02.00]? / ? / ?",
                "plainLyrics": "愛して / サランヘ / 愛して\n? / ? / ?"
            }),
            json!({
                "id": 2,
                "duration": 180.0,
                "instrumental": false,
                "syncedLyrics": "[00:01.00]愛してる\n[00:02.00]君の目に",
                "plainLyrics": "愛してる\n君の目に"
            }),
        ];
        let chosen = choose_candidate(&items, 180.0).expect("a candidate should win");
        assert_eq!(chosen.get("id").and_then(|v| v.as_i64()), Some(2));
        let (synced, _) = select_lyrics(&items, 180.0).expect("lyrics should be selected");
        let synced = synced.expect("synced lyrics");
        assert!(synced.contains("愛してる"));
        assert!(!synced.contains('?'));
    }

    #[test]
    fn replacement_and_mixed_language_penalties_apply() {
        assert!(replacement_ratio("??") > 0.9);
        assert_eq!(replacement_ratio("abc"), 0.0);
        // One of two timed lines is a multi-segment translation line.
        let ratio = mixed_language_ratio("[00:01.00]愛して / サランヘ\n[00:02.00]君の目");
        assert!((ratio - 0.5).abs() < f64::EPSILON);

        let corrupted = json!({
            "duration": 180.0,
            "syncedLyrics": "[00:01.00]? / ? / ?\n[00:02.00]? / ? / ?",
            "plainLyrics": "? / ? / ?"
        });
        let clean = json!({
            "duration": 180.0,
            "syncedLyrics": "[00:01.00]愛してる\n[00:02.00]君の目に",
            "plainLyrics": "愛してる"
        });
        assert!(score_candidate(&corrupted, 180.0) > score_candidate(&clean, 180.0));
    }

    #[test]
    fn english_plain_from_close_candidate_becomes_translation() {
        let items = vec![
            json!({
                "id": 10,
                "duration": 180.0,
                "syncedLyrics": "[00:01.00]こんにちは\n[00:02.00]世界",
                "plainLyrics": "こんにちは\n世界"
            }),
            json!({
                "id": 11,
                "duration": 182.0,
                "plainLyrics": "Hello\nWorld"
            }),
        ];
        let (synced, plain) = select_lyrics(&items, 180.0).expect("lyrics should be selected");
        assert!(synced.expect("synced lyrics").contains("こんにちは"));
        assert_eq!(plain.as_deref(), Some("Hello\nWorld"));
    }

    #[test]
    fn no_candidates_yields_none() {
        assert!(choose_candidate(&[], 180.0).is_none());
        assert!(select_lyrics(&[], 180.0).is_none());
    }
}
