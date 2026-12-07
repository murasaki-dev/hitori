use crate::{
    appearance::{image_ext, MAX_UPLOAD},
    db::{self, now_secs},
    error::{ApiError, ApiResult},
    file_ops,
    models::{get_track, track_from_row, TRACK_SELECT},
    scanner,
    state::AppState,
};
use axum::{
    body::Bytes,
    extract::{FromRequest, Multipart, Path, Query, Request, State},
    http::{header, StatusCode},
    Json,
};
use rusqlite::{params, params_from_iter, Connection};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::Ordering,
};

pub const MAX_TAGS_PER_TRACK: usize = 50;
pub const MAX_TAG_LEN: usize = 64;

/// Normalise user-supplied tags: trim, collapse internal whitespace to single spaces, strip a
/// leading `#`, drop empty values, reject control characters and over-long tags, and deduplicate
/// case-insensitively while preserving the first-seen casing.
pub fn normalize_tags(raw: &[String]) -> ApiResult<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in raw {
        if item.chars().any(char::is_control) {
            return Err(ApiError::bad_request("Tags must not contain control characters"));
        }
        let trimmed = item.trim();
        let trimmed = trimmed.strip_prefix('#').unwrap_or(trimmed);
        let normalized = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
        if normalized.is_empty() {
            continue;
        }
        if normalized.chars().count() > MAX_TAG_LEN {
            return Err(ApiError::bad_request(format!(
                "Tags must be at most {MAX_TAG_LEN} characters"
            )));
        }
        if seen.insert(normalized.to_lowercase()) {
            out.push(normalized);
        }
    }
    if out.len() > MAX_TAGS_PER_TRACK {
        return Err(ApiError::bad_request(format!(
            "A track can have at most {MAX_TAGS_PER_TRACK} tags"
        )));
    }
    Ok(out)
}

/// Parse an optional `tags` JSON field (`[…]` of strings). `required` rejects a missing field.
fn tags_field(v: Option<&Value>, required: bool) -> ApiResult<Option<Vec<String>>> {
    match v {
        None if !required => Ok(None),
        None => Err(ApiError::bad_request("tags must be an array of strings")),
        Some(Value::Array(items)) => {
            let mut raw = Vec::with_capacity(items.len());
            for item in items {
                let s = item
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request("tags must be an array of strings"))?;
                raw.push(s.to_string());
            }
            Ok(Some(normalize_tags(&raw)?))
        }
        Some(_) => Err(ApiError::bad_request("tags must be an array of strings")),
    }
}

/// Parse an optional array field (missing/null -> empty) used by batch tag operations.
fn optional_tag_list(v: Option<&Value>, field: &str) -> ApiResult<Vec<String>> {
    match v {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => {
            let mut raw = Vec::with_capacity(items.len());
            for item in items {
                let s = item
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request(format!("{field} must be an array of strings")))?;
                raw.push(s.to_string());
            }
            normalize_tags(&raw)
        }
        Some(_) => Err(ApiError::bad_request(format!("{field} must be an array of strings"))),
    }
}

/// Replace a track's tags without opening a transaction (caller owns it).
fn write_track_tags(conn: &Connection, track_id: i64, tags: &[String]) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM track_tags WHERE track_id = ?1", params![track_id])?;
    for tag in tags {
        conn.execute(
            "INSERT OR IGNORE INTO track_tags(track_id, tag) VALUES (?1, ?2)",
            params![track_id, tag],
        )?;
    }
    Ok(())
}

fn replace_track_tags(conn: &Connection, track_id: i64, tags: &[String]) -> ApiResult<()> {
    let tx = conn.unchecked_transaction()?;
    write_track_tags(&tx, track_id, tags)?;
    tx.commit()?;
    Ok(())
}

fn library_tags(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    conn.prepare("SELECT tag FROM track_tags GROUP BY tag COLLATE NOCASE ORDER BY tag COLLATE NOCASE")?
        .query_map([], |r| r.get(0))?
        .collect()
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// Lowercase Unicode alphanumerics only (used for romaji/collapsed search matching).
pub fn collapse_alnum(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SearchTerm {
    text: String,
    /// A `#hashtag` term matches only custom tags.
    tag_only: bool,
}

fn parse_term(raw: &str) -> Option<SearchTerm> {
    let tag_only = raw.starts_with('#');
    let text = raw.trim_start_matches('#').trim().to_string();
    (!text.is_empty()).then_some(SearchTerm { text, tag_only })
}

/// SQL predicate plus its arguments for one search term.
fn term_sql(term: &SearchTerm) -> (String, Vec<String>) {
    let like = format!("%{}%", escape_like(&term.text));
    let tag_sql = "EXISTS (SELECT 1 FROM track_tags tt WHERE tt.track_id = t.id AND tt.tag LIKE ? ESCAPE '\\')";
    if term.tag_only {
        return (tag_sql.to_string(), vec![like]);
    }

    let lower = term.text.to_lowercase();
    let compact = compact_term(&term.text);
    let mut parts = Vec::new();
    let mut args = Vec::new();
    for column in ["title", "artist", "album_artist", "album", "genre", "search_romaji"] {
        parts.push(format!("track_search_contains(t.{column}, ?, ?)"));
        args.extend([lower.clone(), compact.clone()]);
    }
    parts.push(tag_sql.to_string());
    parts.push("COALESCE(t.lyrics_plain, '') LIKE ? ESCAPE '\\'".into());
    parts.push("COALESCE(t.lyrics_synced, '') LIKE ? ESCAPE '\\'".into());
    args.extend([like.clone(), like.clone(), like]);
    (format!("({})", parts.join(" OR ")), args)
}

fn compact_term(text: &str) -> String {
    let compact = collapse_alnum(text);
    if compact.chars().count() >= 2 {
        compact
    } else {
        String::new()
    }
}

pub(crate) fn search_contains(field: &str, lower: &str, compact: &str) -> bool {
    field.to_lowercase().contains(lower)
        || (!compact.is_empty() && collapse_alnum(field).contains(compact))
}

fn contains_ci(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

fn matched_in(
    track: &Value,
    terms: &[SearchTerm],
    lyrics: Option<&(Option<String>, Option<String>)>,
    search_romaji: Option<&str>,
) -> Vec<String> {
    let field = |key: &str| track.get(key).and_then(|v| v.as_str()).unwrap_or("");
    let matches = |value: &str, term: &SearchTerm| {
        search_contains(value, &term.text.to_lowercase(), &compact_term(&term.text))
    };
    let tag_list: Vec<String> = track
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    let general: Vec<&SearchTerm> = terms.iter().filter(|t| !t.tag_only).collect();

    let mut out = Vec::new();
    if general.iter().any(|t| matches(field("title"), t)) {
        out.push("title");
    }
    if general
        .iter()
        .any(|t| matches(field("artist"), t) || matches(field("albumArtist"), t))
    {
        out.push("artist");
    }
    if general.iter().any(|t| matches(field("album"), t)) {
        out.push("album");
    }
    if general.iter().any(|t| matches(field("genre"), t)) {
        out.push("genre");
    }
    // General terms may also match tags; `#tag` terms match only tags.
    if terms
        .iter()
        .any(|t| tag_list.iter().any(|tag| contains_ci(tag, &t.text)))
    {
        out.push("tag");
    }
    if let Some((plain, synced)) = lyrics {
        if general.iter().any(|t| {
            plain.as_deref().is_some_and(|line| contains_ci(line, &t.text))
                || synced.as_deref().is_some_and(|line| contains_ci(line, &t.text))
        }) {
            out.push("lyrics");
        }
    }
    if let Some(romaji) = search_romaji {
        if general.iter().any(|t| matches(romaji, t)) {
            out.push("romaji");
        }
    }
    out.into_iter().map(str::to_string).collect()
}

/// ~100-character excerpt centred on the first lyric line matching a general search term.
fn lyric_snippet(lyrics: &(Option<String>, Option<String>), terms: &[SearchTerm]) -> Option<String> {
    let general: Vec<&SearchTerm> = terms.iter().filter(|t| !t.tag_only).collect();
    if general.is_empty() {
        return None;
    }
    let matches = |text: &str| general.iter().any(|t| contains_ci(text, &t.text));
    let text = match lyrics.0.as_deref().filter(|s| matches(s)) {
        Some(plain) => plain.to_string(),
        None => scanner::strip_timestamps(lyrics.1.as_deref()?),
    };
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let idx = lines
        .iter()
        .position(|line| general.iter().any(|t| contains_ci(line, &t.text)))?;
    let start = idx.saturating_sub(1);
    let end = (idx + 2).min(lines.len());
    let context = lines[start..end].join(" ");
    let context = context.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = context.to_lowercase();
    let mut match_byte = usize::MAX;
    for t in &general {
        if let Some(pos) = lower.find(&t.text.to_lowercase()) {
            match_byte = match_byte.min(pos);
        }
    }
    if match_byte == usize::MAX {
        return None;
    }
    let match_char = context
        .char_indices()
        .take_while(|(b, _)| *b < match_byte)
        .count();
    let chars: Vec<char> = context.chars().collect();
    const MAX: usize = 100;
    let start = if chars.len() <= MAX {
        0
    } else {
        match_char.saturating_sub(MAX / 3).min(chars.len() - MAX)
    };
    let end = (start + MAX).min(chars.len());
    let mut out: String = chars[start..end].iter().collect();
    out = out.trim().to_string();
    if start > 0 {
        out.insert(0, '…');
    }
    if end < chars.len() {
        out.push('…');
    }
    Some(out)
}


pub async fn health(State(app): State<AppState>) -> Json<Value> {
    let tracks: i64 = app
        .db
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
        .unwrap_or(0);
    Json(json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION"), "tracks": tracks }))
}

pub async fn list_tracks(
    State(app): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let mut wheres: Vec<String> = vec![];
    let mut args: Vec<String> = vec![];
    let mut terms: Vec<SearchTerm> = vec![];
    let has_q = q.get("q").map(|s| !s.trim().is_empty()).unwrap_or(false);
    if let Some(raw) = q.get("q").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        // Separators pasted between title and artist are optional in a multi-token query.
        // An explicit hashtag must pass the tag predicate even if the phrase appears in lyrics.
        let words = raw.split_whitespace();
        let multiple_words = words.clone().take(2).count() == 2;
        let phrase = if multiple_words && !words.clone().skip(1).any(|word| word.starts_with('#')) {
            parse_term(raw)
        } else {
            None
        };
        let tokens: Vec<SearchTerm> = words
            .filter(|word| {
                !multiple_words
                    || !word.chars().all(|c| "-\u{2013}\u{2014}:/|,".contains(c))
            })
            .take(8)
            .filter_map(parse_term)
            .collect();
        let mut parts: Vec<String> = Vec::new();
        if let Some(p) = &phrase {
            let (sql, a) = term_sql(p);
            parts.push(sql);
            args.extend(a);
        }
        if !tokens.is_empty() {
            let mut token_parts: Vec<String> = Vec::new();
            for t in &tokens {
                let (sql, a) = term_sql(t);
                token_parts.push(sql);
                args.extend(a);
            }
            parts.push(format!("({})", token_parts.join(" AND ")));
        }
        if parts.is_empty() {
            wheres.push("0".into());
        } else {
            wheres.push(format!("({})", parts.join(" OR ")));
        }
        if let Some(p) = phrase {
            terms.push(p);
        }
        for t in tokens {
            if !terms.contains(&t) {
                terms.push(t);
            }
        }
    }
    if let Some(s) = q.get("tag").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        wheres.push(
            "EXISTS (SELECT 1 FROM track_tags tt WHERE tt.track_id = t.id AND tt.tag = ? COLLATE NOCASE)"
                .into(),
        );
        args.push(s.to_string());
    }
    if let Some(s) = q.get("artist") {
        wheres.push("(t.artist = ? OR t.album_artist = ?)".into());
        args.extend([s.clone(), s.clone()]);
    }
    if let Some(s) = q.get("album") {
        wheres.push("t.album = ?".into());
        args.push(s.clone());
    }
    if let Some(s) = q.get("albumArtist") {
        wheres.push("t.album_artist = ?".into());
        args.push(s.clone());
    }
    if let Some(s) = q.get("genre").filter(|s| !s.is_empty()) {
        wheres.push("t.genre = ? COLLATE NOCASE".into());
        args.push(s.clone());
    }
    if let Some(s) = q.get("format").filter(|s| !s.is_empty()) {
        wheres.push("t.format = ?".into());
        args.push(s.to_ascii_lowercase());
    }
    if let Some(f) = q.get("folder") {
        let f = f.trim_matches('/');
        if f.is_empty() {
            wheres.push("t.path NOT LIKE '%/%'".into());
        } else {
            let esc = escape_like(f);
            wheres.push("(t.path LIKE ? ESCAPE '\\' AND t.path NOT LIKE ? ESCAPE '\\')".into());
            args.push(format!("{esc}/%"));
            args.push(format!("{esc}/%/%"));
        }
    }
    let clause = if wheres.is_empty() { String::new() } else { format!(" WHERE {}", wheres.join(" AND ")) };
    let default_order = "t.album_artist COLLATE NOCASE, t.album COLLATE NOCASE, COALESCE(t.disc_no,1), COALESCE(t.track_no,0), t.title COLLATE NOCASE";
    let order = match q.get("sort").map(String::as_str) {
        Some("title_asc") | Some("title") => "t.title COLLATE NOCASE ASC",
        Some("title_desc") => "t.title COLLATE NOCASE DESC",
        Some("artist_asc") => "t.artist COLLATE NOCASE ASC, t.album COLLATE NOCASE, COALESCE(t.track_no,0)",
        Some("artist_desc") => "t.artist COLLATE NOCASE DESC, t.album COLLATE NOCASE, COALESCE(t.track_no,0)",
        Some("album_asc") => "t.album COLLATE NOCASE ASC, COALESCE(t.disc_no,1), COALESCE(t.track_no,0)",
        Some("album_desc") => "t.album COLLATE NOCASE DESC, COALESCE(t.disc_no,1), COALESCE(t.track_no,0)",
        Some("added_desc") | Some("recent") => "t.added_at DESC, t.id DESC",
        Some("added_asc") => "t.added_at ASC, t.id ASC",
        Some("plays_desc") | Some("plays") => "t.play_count DESC, t.title COLLATE NOCASE",
        Some("plays_asc") => "t.play_count ASC, t.title COLLATE NOCASE",
        Some("last_played_desc") => "(t.last_played_at IS NULL), t.last_played_at DESC, t.id",
        Some("duration_desc") => "t.duration_secs DESC, t.id",
        Some("duration_asc") => "t.duration_secs ASC, t.id",
        Some("year_desc") => "(t.year IS NULL), t.year DESC, t.title COLLATE NOCASE",
        Some("year_asc") => "(t.year IS NULL), t.year ASC, t.title COLLATE NOCASE",
        Some("random") => "RANDOM()",
        None | Some("") | Some("default") => default_order,
        Some(other) => return Err(ApiError::bad_request(format!("Unknown sort: {other}"))),
    };
    let limit: i64 = q.get("limit").and_then(|v| v.parse().ok()).unwrap_or(500).clamp(1, 5000);
    let offset: i64 = q.get("offset").and_then(|v| v.parse().ok()).unwrap_or(0).max(0);
    let conn = app.db.lock().unwrap();
    let total: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM tracks t{clause}"),
        params_from_iter(args.iter()),
        |r| r.get(0),
    )?;
    let mut stmt = conn.prepare(&format!("{TRACK_SELECT}{clause} ORDER BY {order}, t.id LIMIT {limit} OFFSET {offset}"))?;
    let mut tracks = stmt
        .query_map(params_from_iter(args.iter()), track_from_row)?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    // Match details are only computed for a non-empty `q` (lyrics text is not fetched otherwise).
    if has_q {
        let ids: Vec<i64> = tracks.iter().filter_map(|t| t.get("id").and_then(|v| v.as_i64())).collect();
        let mut lyrics_map: HashMap<i64, (Option<String>, Option<String>, String)> = HashMap::new();
        if !terms.is_empty() && !ids.is_empty() {
            let placeholders = std::iter::repeat("?").take(ids.len()).collect::<Vec<_>>().join(",");
            let mut lstmt = conn.prepare(&format!(
                "SELECT id, lyrics_plain, lyrics_synced, search_romaji FROM tracks WHERE id IN ({placeholders})"
            ))?;
            let rows = lstmt.query_map(params_from_iter(ids.iter()), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                let (id, plain, synced, romaji) = row?;
                lyrics_map.insert(id, (plain, synced, romaji));
            }
        }
        for track in tracks.iter_mut() {
            let id = track.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let lyr = lyrics_map.get(&id).map(|(plain, synced, _)| (plain.clone(), synced.clone()));
            let romaji = lyrics_map.get(&id).map(|(_, _, romaji)| romaji.as_str());
            let matched = matched_in(track, &terms, lyr.as_ref(), romaji);
            let snippet = if matched.iter().any(|m| m == "lyrics") {
                lyr.as_ref().and_then(|l| lyric_snippet(l, &terms))
            } else {
                None
            };
            track["matchedIn"] = json!(matched);
            track["lyricSnippet"] = json!(snippet);
        }
    }
    Ok(Json(json!({ "tracks": tracks, "total": total, "limit": limit, "offset": offset })))
}

/// All distinct custom tags with usage counts, most-used first.
pub async fn list_tags(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let mut stmt = conn.prepare(
        "SELECT tag, COUNT(*) FROM track_tags
         GROUP BY tag COLLATE NOCASE
         ORDER BY COUNT(*) DESC, tag COLLATE NOCASE ASC",
    )?;
    let tags = stmt
        .query_map([], |r| Ok(json!({ "tag": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)? })))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "tags": tags })))
}

/// Replace all custom tags on one track. Does not touch metadata locks, recognition status or
/// audio files, so it also works with a read-only library.
pub async fn put_track_tags(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Expected a JSON object"))?;
    let tags = tags_field(obj.get("tags"), true)?.unwrap_or_default();
    let conn = app.db.lock().unwrap();
    if !crate::models::track_exists(&conn, id)? {
        return Err(ApiError::not_found("Track not found"));
    }
    replace_track_tags(&conn, id, &tags)?;
    Ok(Json(json!({ "track": get_track(&conn, id)?, "tags": tags })))
}

/// Add and/or remove tags for many tracks in one transaction.
pub async fn batch_track_tags(State(app): State<AppState>, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Expected a JSON object"))?;
    let ids_value = obj
        .get("trackIds")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ApiError::bad_request("trackIds must be an array of track ids"))?;
    if ids_value.is_empty() {
        return Err(ApiError::bad_request("Provide at least one trackId"));
    }
    if ids_value.len() > 500 {
        return Err(ApiError::bad_request("A batch can update at most 500 tracks"));
    }
    let mut ids: Vec<i64> = Vec::with_capacity(ids_value.len());
    for v in ids_value {
        let id = v
            .as_i64()
            .ok_or_else(|| ApiError::bad_request("trackIds must be an array of track ids"))?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let add = optional_tag_list(obj.get("add"), "add")?;
    let remove = optional_tag_list(obj.get("remove"), "remove")?;
    if add.is_empty() && remove.is_empty() {
        return Err(ApiError::bad_request("Provide at least one tag to add or remove"));
    }
    let remove_set: HashSet<String> = remove.iter().map(|t| t.to_lowercase()).collect();

    let conn = app.db.lock().unwrap();
    let tx = conn.unchecked_transaction()?;
    let mut updated = 0usize;
    for id in ids {
        if !crate::models::track_exists(&tx, id)? {
            continue;
        }
        let existing: Vec<String> = {
            let mut stmt = tx.prepare("SELECT tag FROM track_tags WHERE track_id = ?1 ORDER BY tag COLLATE NOCASE")?;
            let rows = stmt.query_map(params![id], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
            rows
        };
        let mut next: Vec<String> = existing
            .iter()
            .filter(|t| !remove_set.contains(&t.to_lowercase()))
            .cloned()
            .collect();
        for tag in &add {
            if !next.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                next.push(tag.clone());
            }
        }
        if next.len() > MAX_TAGS_PER_TRACK {
            return Err(ApiError::bad_request(format!(
                "Track {id} would have more than {MAX_TAGS_PER_TRACK} tags"
            )));
        }
        if next != existing {
            write_track_tags(&tx, id, &next)?;
            updated += 1;
        }
    }
    tx.commit()?;
    let tags = library_tags(&conn)?;
    Ok(Json(json!({ "updatedTracks": updated, "tags": tags })))
}

/// Sibling `.lrc` path for a library-relative audio path (folder dots are ignored).
fn sibling_lrc_rel(rel_path: &str) -> Option<String> {
    let (dir, name) = match rel_path.rsplit_once('/') {
        Some((dir, name)) => (Some(dir), name),
        None => (None, rel_path),
    };
    let stem = name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(name);
    if stem.is_empty() {
        return None;
    }
    let file = format!("{stem}.lrc");
    Some(match dir {
        Some(dir) => format!("{dir}/{file}"),
        None => file,
    })
}

struct DeletedTrack {
    rel_path: String,
    file_deleted: bool,
}

/// Delete one track's storage file (and best-effort sidecar) and then its DB row.
///
/// The DB mutex is only held inside short synchronous scopes; it is never held across an await.
async fn delete_track_by_id(app: &AppState, id: i64) -> ApiResult<Option<DeletedTrack>> {
    let rel_path: String = {
        let conn = app.db.lock().unwrap();
        match conn.query_row("SELECT path FROM tracks WHERE id = ?1", params![id], |r| r.get(0)) {
            Ok(path) => path,
            Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    };

    let file_deleted = match app.storage.remove_file(app, &rel_path).await {
        Ok(()) => true,
        Err(e) if crate::storage::is_not_found(&e) => false,
        Err(e) => return Err(crate::storage::api_err(e)),
    };

    if let Some(lrc_rel) = sibling_lrc_rel(&rel_path) {
        let _ = app.storage.remove_file(app, &lrc_rel).await;
    }
    app.storage.prune_empty_parents(app, &rel_path).await;

    {
        let conn = app.db.lock().unwrap();
        conn.execute("DELETE FROM tracks WHERE id = ?1", params![id])?;
    }
    Ok(Some(DeletedTrack { rel_path, file_deleted }))
}

pub async fn delete_track(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    if !app.storage.is_writable(&app).await {
        return Err(ApiError::conflict(
            "Library storage is read-only; tracks cannot be deleted",
        ));
    }
    match delete_track_by_id(&app, id).await? {
        None => Err(ApiError::not_found("Track not found")),
        Some(deleted) => Ok(Json(json!({
            "deleted": true,
            "id": id,
            "fileDeleted": deleted.file_deleted,
            "path": deleted.rel_path,
        }))),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchDeleteTracksBody {
    pub track_ids: Vec<i64>,
}

pub async fn batch_delete_tracks(
    State(app): State<AppState>,
    Json(body): Json<BatchDeleteTracksBody>,
) -> ApiResult<Json<Value>> {
    if body.track_ids.is_empty() {
        return Err(ApiError::bad_request("Provide at least one trackId"));
    }
    let mut seen = HashSet::new();
    let mut ids = Vec::with_capacity(body.track_ids.len());
    for id in body.track_ids {
        if seen.insert(id) {
            ids.push(id);
        }
    }
    if ids.len() > 1000 {
        return Err(ApiError::bad_request("A batch can delete at most 1000 tracks"));
    }
    if !app.storage.is_writable(&app).await {
        return Err(ApiError::conflict(
            "Library storage is read-only; tracks cannot be deleted",
        ));
    }

    let mut deleted_ids = Vec::new();
    let mut not_found_ids = Vec::new();
    let mut failed = Vec::new();
    for id in ids {
        match delete_track_by_id(&app, id).await {
            Ok(Some(_)) => deleted_ids.push(id),
            Ok(None) => not_found_ids.push(id),
            Err(e) => failed.push(json!({ "id": id, "error": e.message })),
        }
    }
    Ok(Json(json!({
        "deletedIds": deleted_ids,
        "deletedCount": deleted_ids.len(),
        "notFoundIds": not_found_ids,
        "failed": failed,
    })))
}

pub async fn track_detail(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    Ok(Json(get_track(&conn, id)?))
}

// ───────────────────────────── duplicate detection ─────────────────────────────

pub fn dup_norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x30FF | 0x4E00..=0x9FFF | 0xFF65..=0xFF9F
    )
}

pub fn stem_norm(rel_path: &str) -> String {
    let name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let stem = match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    };
    let mut value = stem.trim();
    for _ in 0..2 {
        let digits = value.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            break;
        }
        let rest = &value[digits..];
        let trimmed = rest.trim_start_matches(|c: char| c == '-' || c == '.' || c == '_' || c == ' ');
        if trimmed.is_empty() || trimmed.len() == rest.len() {
            break;
        }
        value = trimmed;
    }
    let norm = dup_norm(value);
    if norm.is_empty() || norm == "unknown" || norm == "track" {
        return String::new();
    }
    let chars = norm.chars().count();
    let cjk = norm.chars().filter(|c| is_cjk_char(*c)).count();
    if chars < 4 && cjk < 2 {
        return String::new();
    }
    norm
}

struct UnionFind {
    parent: Vec<usize>,
    rank: Vec<u8>,
    known_artist: Vec<Option<String>>,
}

impl UnionFind {
    fn new(known_artist: Vec<Option<String>>) -> Self {
        let n = known_artist.len();
        Self { parent: (0..n).collect(), rank: vec![0; n], known_artist }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union_checked(&mut self, a: usize, b: usize) -> bool {
        let (mut a, mut b) = (self.find(a), self.find(b));
        if a == b {
            return true;
        }
        if let (Some(ka), Some(kb)) = (&self.known_artist[a], &self.known_artist[b]) {
            if ka != kb {
                return false;
            }
        }
        if self.rank[a] < self.rank[b] {
            std::mem::swap(&mut a, &mut b);
        }
        self.parent[b] = a;
        if self.known_artist[a].is_none() {
            self.known_artist[a] = self.known_artist[b].take();
        }
        if self.rank[a] == self.rank[b] {
            self.rank[a] += 1;
        }
        true
    }
}

fn is_garbled(s: &str) -> bool {
    s.contains("???") || s.contains('\u{FFFD}')
}

fn is_generic_or_garbled_artist(raw: &str, norm: &str) -> bool {
    norm.is_empty()
        || matches!(
            norm,
            "unknownartist" | "unknown" | "variousartists" | "various" | "va"
        )
        || is_garbled(raw)
}

fn is_generic_album(raw: &str, norm: &str) -> bool {
    norm.is_empty() || matches!(norm, "unknownalbum" | "unknown") || is_garbled(raw)
}

fn is_instrumental_title(raw: &str, norm: &str) -> bool {
    norm.contains("karaoke")
        || norm.contains("offvocal")
        || norm.contains("instrumental")
        || norm.contains("novocal")
        || norm.contains("withoutvocal")
        || norm.contains("backingtrack")
        || norm.contains("カラオケ")
        || norm.contains("オフボーカル")
        || norm.contains("インスト")
        || raw
            .to_ascii_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|tok| tok == "inst")
}

fn is_generic_title(norm: &str) -> bool {
    matches!(
        norm,
        "opening"
            | "ending"
            | "intro"
            | "outro"
            | "prologue"
            | "epilogue"
            | "interlude"
            | "overture"
            | "theme"
            | "maintheme"
            | "bonustrack"
            | "bonus"
            | "talk"
            | "freetalk"
            | "aftertalk"
            | "cm"
            | "preview"
            | "title"
            | "untitled"
            | "noname"
            | "オープニング"
            | "エンディング"
            | "イントロ"
            | "アウトロ"
            | "プロローグ"
            | "エピローグ"
            | "インタールード"
            | "フリートーク"
            | "アフタートーク"
            | "ボーナストラック"
            | "予告"
            | "次回予告"
    )
}

struct DupTrack {
    id: i64,
    title: String,
    artist: String,
    album: String,
    format: String,
    duration: f64,
    bitrate: Option<i64>,
    size: i64,
    artwork_id: Option<i64>,
    has_lyrics: bool,
    play_count: i64,
    locked: bool,
    norm_title: String,
    norm_artist: String,
    norm_album: String,
    norm_stem: String,
    artist_generic: bool,
    album_generic: bool,
    is_instrumental: bool,
    json: Value,
}

fn artists_compatible(a: &DupTrack, b: &DupTrack) -> bool {
    a.artist_generic || b.artist_generic || a.norm_artist == b.norm_artist
}

fn albums_compatible(a: &DupTrack, b: &DupTrack) -> bool {
    a.album_generic || b.album_generic || a.norm_album == b.norm_album
}

fn dup_quality(track: &DupTrack) -> (i64, Vec<String>) {
    let mut score = 0i64;
    let mut notes: Vec<String> = Vec::new();
    match track.format.to_ascii_lowercase().as_str() {
        "flac" | "wav" => {
            score += 40;
            notes.push("Lossless".to_string());
        }
        "alac" | "aiff" | "ape" => {
            score += 35;
            notes.push("Lossless".to_string());
        }
        "opus" | "m4a" | "ogg" | "aac" => score += 15,
        "mp3" => score += 10,
        _ => {}
    }
    if let Some(bitrate) = track.bitrate {
        score += bitrate.max(0).min(1600) / 32;
        if bitrate > 0 {
            notes.push(format!("{bitrate} kbps"));
        }
    }
    if is_garbled(&track.title) || is_garbled(&track.artist) {
        score -= 30;
        notes.push("Garbled tags".to_string());
    }
    if !track.album.trim().is_empty() && track.album != "Unknown Album" {
        score += 10;
    }
    if track.artwork_id.is_some() {
        score += 8;
    }
    if track.has_lyrics {
        score += 5;
    }
    if track.locked {
        score += 4;
    }
    if track.play_count > 0 {
        score += track.play_count.min(20);
        notes.push(format!("Played {}×", track.play_count));
    }
    (score, notes)
}

fn union_bucket_smart(
    uf: &mut UnionFind,
    tracks: &[DupTrack],
    buckets: impl Iterator<Item = Vec<usize>>,
    mut pair_ok: impl FnMut(&DupTrack, &DupTrack) -> bool,
) {
    for bucket in buckets {
        if bucket.len() < 2 {
            continue;
        }
        // Pass 1: union same-kind pairs (known+known or generic+generic).
        for i in 0..bucket.len() {
            for j in (i + 1)..bucket.len() {
                let (ia, ib) = (bucket[i], bucket[j]);
                let (a, b) = (&tracks[ia], &tracks[ib]);
                if a.artist_generic == b.artist_generic && pair_ok(a, b) {
                    uf.union_checked(ia, ib);
                }
            }
        }
        // Pass 2: only link a generic-artist track to known-artist tracks in this bucket
        // if all compatible known-artist tracks share a SINGLE distinct known artist.
        for &ig in &bucket {
            if !tracks[ig].artist_generic {
                continue;
            }
            let g = &tracks[ig];
            let mut matched_known: Vec<usize> = Vec::new();
            let mut distinct_artists: HashSet<&str> = HashSet::new();
            for &ik in &bucket {
                if tracks[ik].artist_generic {
                    continue;
                }
                let k = &tracks[ik];
                if pair_ok(g, k) {
                    distinct_artists.insert(k.norm_artist.as_str());
                    matched_known.push(ik);
                }
            }
            if distinct_artists.len() == 1 {
                for ik in matched_known {
                    uf.union_checked(ig, ik);
                }
            }
        }
    }
}

pub fn find_duplicate_groups(conn: &rusqlite::Connection) -> ApiResult<Value> {
    let sql = format!(
        "SELECT {}, t.artwork_id, t.lyrics_plain, t.lyrics_synced
         FROM tracks t LEFT JOIN artworks a ON a.id = t.artwork_id",
        crate::models::TRACK_COLUMNS
    );
    let mut stmt = conn.prepare(&sql)?;
    let tracks: Vec<DupTrack> = stmt
        .query_map([], |r| {
            let json = track_from_row(r)?;
            let lyrics_plain: Option<String> = r.get(30)?;
            let lyrics_synced: Option<String> = r.get(31)?;
            let has_lyrics = lyrics_plain.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false)
                || lyrics_synced.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false);
            let path = json.get("relPath").and_then(Value::as_str).unwrap_or("");
            let title = json.get("title").and_then(Value::as_str).unwrap_or("").to_string();
            let artist = json.get("artist").and_then(Value::as_str).unwrap_or("").to_string();
            let album = json.get("album").and_then(Value::as_str).unwrap_or("").to_string();
            let norm_title = dup_norm(&title);
            let norm_artist = dup_norm(&artist);
            let norm_album = dup_norm(&album);
            let norm_stem = stem_norm(path);
            let artist_generic = is_generic_or_garbled_artist(&artist, &norm_artist);
            let album_generic = is_generic_album(&album, &norm_album);
            let is_instrumental = is_instrumental_title(&title, &norm_title);
            Ok(DupTrack {
                id: json.get("id").and_then(Value::as_i64).unwrap_or(0),
                title,
                artist,
                album,
                format: json.get("format").and_then(Value::as_str).unwrap_or("").to_string(),
                duration: json.get("durationSecs").and_then(Value::as_f64).unwrap_or(0.0),
                bitrate: json.get("bitrate").and_then(Value::as_i64),
                size: json.get("sizeBytes").and_then(Value::as_i64).unwrap_or(0),
                artwork_id: r.get::<_, Option<i64>>(29)?,
                has_lyrics,
                play_count: json.get("playCount").and_then(Value::as_i64).unwrap_or(0),
                locked: json.get("metadataLocked").and_then(Value::as_bool).unwrap_or(false),
                norm_title,
                norm_artist,
                norm_album,
                norm_stem,
                artist_generic,
                album_generic,
                is_instrumental,
                json,
            })
        })?
        .collect::<Result<_, _>>()?;

    let mut uf = UnionFind::new(
        tracks
            .iter()
            .map(|t| {
                if t.artist_generic {
                    None
                } else {
                    Some(t.norm_artist.clone())
                }
            })
            .collect(),
    );

    // 1. Same normalized title with compatible artist, album (for generic titles), and duration.
    let mut title_buckets: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, track) in tracks.iter().enumerate() {
        if track.norm_title.chars().count() >= 2 {
            title_buckets.entry(track.norm_title.clone()).or_default().push(i);
        }
    }
    union_bucket_smart(&mut uf, &tracks, title_buckets.into_values(), |a, b| {
        if a.is_instrumental != b.is_instrumental || !artists_compatible(a, b) {
            return false;
        }
        let generic_title = is_generic_title(&a.norm_title);
        if generic_title && !albums_compatible(a, b) {
            return false;
        }
        let both_known_artist = !a.artist_generic && !b.artist_generic;
        if both_known_artist && !generic_title {
            a.duration <= 0.0 || b.duration <= 0.0 || (a.duration - b.duration).abs() <= 5.0
        } else {
            a.duration > 0.0 && b.duration > 0.0 && (a.duration - b.duration).abs() <= 2.5
        }
    });

    // 2. Same filename stem with compatible artist, album (for generic stems), and near-identical durations.
    let mut stems: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, track) in tracks.iter().enumerate() {
        if !track.norm_stem.is_empty() {
            stems.entry(track.norm_stem.clone()).or_default().push(i);
        }
    }
    union_bucket_smart(&mut uf, &tracks, stems.into_values(), |a, b| {
        if a.is_instrumental != b.is_instrumental || !artists_compatible(a, b) {
            return false;
        }
        if is_generic_title(&a.norm_stem) && !albums_compatible(a, b) {
            return false;
        }
        a.duration > 0.0 && b.duration > 0.0 && (a.duration - b.duration).abs() <= 2.5
    });

    // 3. Identical non-zero file size with compatible artist and near-identical durations.
    let mut sizes: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, track) in tracks.iter().enumerate() {
        if track.size > 0 {
            sizes.entry(track.size).or_default().push(i);
        }
    }
    union_bucket_smart(&mut uf, &tracks, sizes.into_values(), |a, b| {
        a.is_instrumental == b.is_instrumental
            && artists_compatible(a, b)
            && (a.duration <= 0.0 || b.duration <= 0.0 || (a.duration - b.duration).abs() <= 1.0)
    });

    let mut components: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..tracks.len() {
        let root = uf.find(i);
        components.entry(root).or_default().push(i);
    }

    let mut groups: Vec<(i64, String, Value)> = Vec::new();
    for mut indices in components.into_values() {
        if indices.len() < 2 {
            continue;
        }
        let mut scored: Vec<(i64, Vec<String>, usize)> = indices
            .iter()
            .map(|&i| {
                let (score, notes) = dup_quality(&tracks[i]);
                (score, notes, i)
            })
            .collect();
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| tracks[b.2].size.cmp(&tracks[a.2].size))
                .then_with(|| tracks[a.2].id.cmp(&tracks[b.2].id))
        });
        let keep = scored[0].2;
        let keep_id = tracks[keep].id;
        indices.sort_unstable();

        let titles: HashSet<&str> = indices
            .iter()
            .map(|&i| tracks[i].norm_title.as_str())
            .filter(|s| !s.is_empty())
            .collect();
        let stems: HashSet<&str> = indices
            .iter()
            .map(|&i| tracks[i].norm_stem.as_str())
            .filter(|s| !s.is_empty())
            .collect();
        let artists: HashSet<&str> = indices
            .iter()
            .map(|&i| tracks[i].norm_artist.as_str())
            .filter(|s| !s.is_empty())
            .collect();
        let mut seen_sizes: HashSet<i64> = HashSet::new();
        let has_same_size = indices
            .iter()
            .any(|&i| tracks[i].size > 0 && !seen_sizes.insert(tracks[i].size));

        let (key, reason) = if titles.len() == 1 {
            let title = *titles.iter().next().unwrap_or(&"");
            if artists.len() == 1 && !indices.iter().all(|&i| tracks[i].artist_generic) {
                (format!("title:{title}:{keep_id}"), "Same title and artist".to_string())
            } else {
                (format!("title:{title}:{keep_id}"), "Same title and duration".to_string())
            }
        } else if stems.len() == 1 {
            let stem = *stems.iter().next().unwrap_or(&"");
            (format!("stem:{stem}:{keep_id}"), "Same filename and duration".to_string())
        } else if has_same_size {
            (format!("group:{keep_id}"), "Identical file size and duration".to_string())
        } else {
            (format!("group:{keep_id}"), "Matching metadata and duration".to_string())
        };

        let mut group_tracks = Vec::with_capacity(scored.len());
        let mut suggested = Vec::new();
        let mut reclaimable = 0i64;
        for (_, notes, i) in &scored {
            let mut json = tracks[*i].json.clone();
            json["recommendedKeep"] = json!(*i == keep);
            json["qualityNotes"] = json!(notes);
            group_tracks.push(json);
            if *i != keep {
                suggested.push(tracks[*i].id);
                reclaimable += tracks[*i].size.max(0);
            }
        }
        groups.push((
            reclaimable,
            key.clone(),
            json!({
                "key": key,
                "reason": reason,
                "keepTrackId": tracks[keep].id,
                "suggestedDeleteIds": suggested,
                "reclaimableBytes": reclaimable,
                "tracks": group_tracks,
            }),
        ));
    }

    groups.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let group_count = groups.len();
    let duplicate_track_count: usize = groups
        .iter()
        .map(|(_, _, group)| {
            group
                .get("suggestedDeleteIds")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0)
        })
        .sum();
    let reclaimable_bytes: i64 = groups.iter().map(|(bytes, _, _)| *bytes).sum();
    Ok(json!({
        "groupCount": group_count,
        "duplicateTrackCount": duplicate_track_count,
        "reclaimableBytes": reclaimable_bytes,
        "groups": groups.into_iter().map(|(_, _, group)| group).collect::<Vec<_>>(),
    }))
}

pub async fn find_duplicates(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    Ok(Json(find_duplicate_groups(&conn)?))
}

fn like_arg(q: &HashMap<String, String>) -> Option<String> {
    q.get("q")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", escape_like(s)))
}

/// Space/punctuation-collapsed lowercase LIKE pattern (only when at least 2 chars remain).
fn collapsed_like_arg(q: &HashMap<String, String>) -> Option<String> {
    q.get("q")
        .map(|s| collapse_alnum(s))
        .filter(|s| s.chars().count() >= 2)
        .map(|s| format!("%{}%", escape_like(&s)))
}

pub async fn albums(
    State(app): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    // Albums are identified by name only: an album whose tracks credit several album artists is
    // a single "Various Artists" album rather than one album per artist.
    let album_artist_expr = "CASE WHEN COUNT(DISTINCT t.album_artist) = 1 \
         THEN COALESCE(MAX(NULLIF(TRIM(t.album_artist), '')), 'Unknown Artist') \
         ELSE 'Various Artists' END";
    let order = match q.get("sort").map(String::as_str) {
        None | Some("") | Some("title_asc") => "t.album COLLATE NOCASE ASC".to_string(),
        Some("title_desc") => "t.album COLLATE NOCASE DESC".to_string(),
        Some("artist_asc") => {
            format!("{album_artist_expr} COLLATE NOCASE ASC, t.album COLLATE NOCASE ASC")
        }
        Some("year_desc") => "(MAX(t.year) IS NULL), MAX(t.year) DESC, t.album COLLATE NOCASE".to_string(),
        Some("year_asc") => "(MAX(t.year) IS NULL), MAX(t.year) ASC, t.album COLLATE NOCASE".to_string(),
        Some("added_desc") => "MAX(t.added_at) DESC, t.album COLLATE NOCASE".to_string(),
        Some("plays_desc") => "SUM(t.play_count) DESC, t.album COLLATE NOCASE".to_string(),
        Some("tracks_desc") => "COUNT(*) DESC, t.album COLLATE NOCASE".to_string(),
        Some(o) => return Err(ApiError::bad_request(format!("Unknown sort: {o}"))),
    };
    let like = like_arg(&q);
    let collapsed = collapsed_like_arg(&q);
    let mut bind: Vec<String> = Vec::new();
    let filter = if let Some(l) = &like {
        bind.extend([l.clone(), l.clone(), l.clone(), l.clone()]);
        let mut filter = " WHERE (t.album LIKE ? ESCAPE '\\' OR t.album_artist LIKE ? ESCAPE '\\' \
             OR EXISTS (SELECT 1 FROM track_tags tt WHERE tt.track_id = t.id AND tt.tag LIKE ? ESCAPE '\\') \
             OR t.search_romaji LIKE ? ESCAPE '\\'"
            .to_string();
        if let Some(c) = &collapsed {
            bind.push(c.clone());
            filter.push_str(" OR t.search_romaji LIKE ? ESCAPE '\\'");
        }
        filter.push(')');
        filter
    } else {
        String::new()
    };
    let conn = app.db.lock().unwrap();
    let mut stmt = conn.prepare(&format!(
        "SELECT t.album, {album_artist_expr}, COUNT(*), SUM(t.duration_secs), MAX(t.year), MIN(t.id),
                MAX(a.sha256), MAX(a.ext), MAX(t.added_at), SUM(t.play_count)
         FROM tracks t LEFT JOIN artworks a ON a.id = t.artwork_id{filter}
         GROUP BY t.album ORDER BY {order}"
    ))?;
    let map = |r: &rusqlite::Row| {
        Ok(json!({
            "album": r.get::<_, String>(0)?,
            "albumArtist": r.get::<_, String>(1)?,
            "trackCount": r.get::<_, i64>(2)?,
            "durationSecs": r.get::<_, f64>(3)?,
            "year": r.get::<_, Option<i64>>(4)?,
            "firstTrackId": r.get::<_, i64>(5)?,
            "artworkUrl": crate::models::artwork_url(r.get(6)?, r.get(7)?),
            "addedAt": r.get::<_, i64>(8)?,
            "playCount": r.get::<_, i64>(9)?,
        }))
    };
    let rows = stmt
        .query_map(params_from_iter(bind.iter()), map)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "albums": rows })))
}

pub async fn artists(
    State(app): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let order = match q.get("sort").map(String::as_str) {
        None | Some("") | Some("name_asc") => "t.album_artist COLLATE NOCASE ASC",
        Some("name_desc") => "t.album_artist COLLATE NOCASE DESC",
        Some("tracks_desc") => "COUNT(*) DESC, t.album_artist COLLATE NOCASE",
        Some("albums_desc") => "COUNT(DISTINCT t.album) DESC, t.album_artist COLLATE NOCASE",
        Some("plays_desc") => "SUM(t.play_count) DESC, t.album_artist COLLATE NOCASE",
        Some(o) => return Err(ApiError::bad_request(format!("Unknown sort: {o}"))),
    };
    let like = like_arg(&q);
    let collapsed = collapsed_like_arg(&q);
    let mut bind: Vec<String> = Vec::new();
    let filter = if let Some(l) = &like {
        bind.extend([l.clone(), l.clone()]);
        let mut filter =
            " WHERE (t.album_artist LIKE ? ESCAPE '\\' OR t.search_romaji LIKE ? ESCAPE '\\'"
                .to_string();
        if let Some(c) = &collapsed {
            bind.push(c.clone());
            filter.push_str(" OR t.search_romaji LIKE ? ESCAPE '\\'");
        }
        filter.push(')');
        filter
    } else {
        String::new()
    };
    let conn = app.db.lock().unwrap();
    let mut stmt = conn.prepare(&format!(
        "SELECT t.album_artist, COUNT(*), COUNT(DISTINCT t.album), MAX(a.sha256), MAX(a.ext),
                SUM(t.play_count), SUM(t.duration_secs)
         FROM tracks t LEFT JOIN artworks a ON a.id = t.artwork_id{filter}
         GROUP BY t.album_artist ORDER BY {order}"
    ))?;
    let map = |r: &rusqlite::Row| {
        Ok(json!({
            "artist": r.get::<_, String>(0)?,
            "trackCount": r.get::<_, i64>(1)?,
            "albumCount": r.get::<_, i64>(2)?,
            "artworkUrl": crate::models::artwork_url(r.get(3)?, r.get(4)?),
            "playCount": r.get::<_, i64>(5)?,
            "durationSecs": r.get::<_, f64>(6)?,
        }))
    };
    let rows = stmt
        .query_map(params_from_iter(bind.iter()), map)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "artists": rows })))
}

pub async fn folders(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let mut stmt = conn.prepare("SELECT path, duration_secs FROM tracks")?;
    let mut map: std::collections::BTreeMap<String, (i64, f64)> = Default::default();
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))? {
        let (p, d) = row?;
        let e = map.entry(crate::models::folder_of(&p)).or_default();
        e.0 += 1;
        e.1 += d;
    }
    let folders: Vec<Value> = map
        .into_iter()
        .map(|(path, (n, d))| {
            let name = path.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("Library root").to_string();
            json!({ "path": path, "name": name, "trackCount": n, "durationSecs": d })
        })
        .collect();
    Ok(Json(json!({ "folders": folders })))
}

pub async fn library_status(State(app): State<AppState>) -> Json<Value> {
    let st = app.storage.status(&app).await;
    let conn = app.db.lock().unwrap();
    let n = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
    let strings = |sql: &str| -> Vec<String> {
        conn.prepare(sql)
            .and_then(|mut s| s.query_map([], |r| r.get(0)).and_then(|rows| rows.collect()))
            .unwrap_or_default()
    };
    let enabled_art = db::get_bool(&conn, "autoFetchArtwork", true);
    let enabled_lyr = db::get_bool(&conn, "autoFetchLyrics", true);
    let pending_art = if enabled_art {
        n("SELECT COUNT(*) FROM (SELECT 1 FROM tracks WHERE artwork_id IS NULL AND artwork_checked_at IS NULL AND album <> 'Unknown Album' GROUP BY album)")
    } else {
        0
    };
    let pending_lyr = if enabled_lyr {
        n("SELECT COUNT(*) FROM tracks WHERE lyrics_source IS NULL AND lyrics_checked_at IS NULL AND lyrics_synced IS NULL AND lyrics_plain IS NULL")
    } else {
        0
    };
    Json(json!({
        "libraryPath": st.display_path,
        "libraryMode": st.mode,
        "libraryError": st.last_error,
        "libraryAvailable": st.available,
        "libraryWritable": st.writable,
        "scanning": app.scan.running.load(Ordering::SeqCst),
        "lastScan": app.scan.last.lock().unwrap().clone(),
        "tracks": n("SELECT COUNT(*) FROM tracks"),
        "unmatchedTracks": n("SELECT COUNT(*) FROM tracks WHERE metadata_locked = 0 AND recognition_status IN ('unmatched', 'needs_review')"),
        "albums": n("SELECT COUNT(*) FROM (SELECT 1 FROM tracks GROUP BY album)"),
        "artists": n("SELECT COUNT(DISTINCT album_artist) FROM tracks"),
        "playlists": n("SELECT COUNT(*) FROM playlists"),
        "totalDurationSecs": conn.query_row("SELECT COALESCE(SUM(duration_secs),0) FROM tracks", [], |r| r.get::<_, f64>(0)).unwrap_or(0.0),
        "totalSizeBytes": n("SELECT COALESCE(SUM(size_bytes),0) FROM tracks"),
        "pendingArtwork": pending_art,
        "pendingLyrics": pending_lyr,
        "genres": strings("SELECT DISTINCT genre FROM tracks WHERE genre IS NOT NULL AND genre <> '' ORDER BY genre COLLATE NOCASE"),
        "tags": strings("SELECT tag FROM track_tags GROUP BY tag COLLATE NOCASE ORDER BY tag COLLATE NOCASE"),
        "formats": strings("SELECT DISTINCT format FROM tracks ORDER BY format"),
    }))
}

pub async fn start_enrich(State(app): State<AppState>) -> (StatusCode, Json<Value>) {
    tokio::spawn(async move {
        crate::metadata::enrichment_pass(&app).await;
    });
    (StatusCode::ACCEPTED, Json(json!({ "started": true })))
}
pub async fn start_scan(
    State(app): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if q.get("wait").map(|v| v == "true" || v == "1").unwrap_or(false) {
        let st = app.clone();
        let report = scanner::run_scan(&st).await?;
        return Ok((StatusCode::OK, Json(report.to_json())));
    }
    if app.scan.running.load(Ordering::SeqCst) {
        return Ok((StatusCode::ACCEPTED, Json(json!({ "started": false, "scanning": true }))));
    }
    let st = app.clone();
    tokio::spawn(async move {
        if let Err(e) = scanner::run_scan(&st).await {
            tracing::warn!("scan failed: {e}");
        }
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "started": true, "scanning": true }))))
}

pub async fn get_lyrics(State(app): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let v = conn.query_row(
        "SELECT lyrics_synced, lyrics_plain, lyrics_source FROM tracks WHERE id = ?1",
        [id],
        |r| {
            Ok(json!({
                "trackId": id,
                "synced": r.get::<_, Option<String>>(0)?,
                "plain": r.get::<_, Option<String>>(1)?,
                "source": r.get::<_, Option<String>>(2)?,
            }))
        },
    )?;
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct LyricsBody {
    pub text: Option<String>,
    pub synced: Option<String>,
    pub plain: Option<String>,
    pub source: Option<String>,
}

/// Manually set (or clear, with empty text) lyrics. Defaults to source "manual" unless an explicit provider is passed.
pub async fn put_lyrics(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<LyricsBody>,
) -> ApiResult<Json<Value>> {
    let (mut synced, mut plain) = match &b.text {
        Some(t) => scanner::classify_lyrics(t),
        None => (
            b.synced.clone().filter(|s| !s.trim().is_empty()),
            b.plain.clone().filter(|s| !s.trim().is_empty()),
        ),
    };
    if synced.is_some() && plain.is_none() {
        plain = synced.as_deref().map(scanner::strip_timestamps);
    }
    let source: Option<&str> = if synced.is_none() && plain.is_none() {
        None
    } else {
        match b.source.as_deref().map(str::trim).unwrap_or("manual").to_ascii_lowercase().as_str() {
            "lrclib" => Some("lrclib"),
            "netease" => Some("netease"),
            "lyricsify" => Some("lyricsify"),
            "spotify" => Some("spotify"),
            _ => Some("manual"),
        }
    };
    if source.is_none() {
        synced = None;
        plain = None;
    }
    let conn = app.db.lock().unwrap();
    let n = conn.execute(
        "UPDATE tracks SET lyrics_synced=?1, lyrics_plain=?2, lyrics_source=?3, lyrics_checked_at=?4 WHERE id=?5",
        rusqlite::params![synced, plain, source, now_secs(), id],
    )?;
    if n == 0 {
        return Err(ApiError::not_found("Track not found"));
    }
    Ok(Json(json!({ "trackId": id, "synced": synced, "plain": plain, "source": source })))
}

pub async fn get_settings(State(app): State<AppState>) -> Json<Value> {
    let conn = app.db.lock().unwrap();
    Json(settings_json(&conn))
}

pub fn settings_json(conn: &rusqlite::Connection) -> Value {
    let thr = db::get_setting(conn, "scrobbleThresholdSecs").and_then(|v| v.parse::<i64>().ok()).unwrap_or(30);
    let tpl = db::get_setting(conn, "organizeTemplate")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| file_ops::DEFAULT_ORGANIZE_TEMPLATE.to_string());
    let dl_fmt = db::get_setting(conn, "downloadFormat")
        .filter(|s| crate::downloads::is_allowed_format(s))
        .unwrap_or_else(|| "mp3".to_string());
    let spotify_id = db::get_setting(conn, "spotifyClientId").unwrap_or_default();
    let has_spotify_secret = db::get_setting(conn, "spotifyClientSecret")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    json!({
        "autoFetchArtwork": db::get_bool(conn, "autoFetchArtwork", true),
        "autoFetchLyrics": db::get_bool(conn, "autoFetchLyrics", true),
        "scrobbleThresholdSecs": thr,
        "autoRecognize": db::get_bool(conn, "autoRecognize", false),
        "writeTagsToFiles": db::get_bool(conn, "writeTagsToFiles", false),
        "organizeTemplate": tpl,
        "pruneEmptyDirs": db::get_bool(conn, "pruneEmptyDirs", true),
        "downloadFormat": dl_fmt,
        "autoMatchDownloads": db::get_bool(conn, "autoMatchDownloads", true),
        "organizeDownloads": db::get_bool(conn, "organizeDownloads", true),
        "spotifyClientId": spotify_id,
        "hasSpotifyClientSecret": has_spotify_secret,
    })
}

pub async fn put_settings(State(app): State<AppState>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let obj = b.as_object().ok_or_else(|| ApiError::bad_request("Expected a JSON object"))?;
    let mut validated: Vec<(&str, String)> = Vec::with_capacity(obj.len());
    // Validate everything first so a bad field changes nothing.
    for (k, v) in obj {
        match k.as_str() {
            "autoFetchArtwork"
            | "autoFetchLyrics"
            | "autoRecognize"
            | "writeTagsToFiles"
            | "pruneEmptyDirs"
            | "autoMatchDownloads"
            | "organizeDownloads" => {
                let b = v.as_bool().ok_or_else(|| ApiError::bad_request(format!("{k} must be a boolean")))?;
                validated.push((k.as_str(), b.to_string()));
            }
            "scrobbleThresholdSecs" => {
                let n = v
                    .as_i64()
                    .filter(|n| (5..=300).contains(n))
                    .ok_or_else(|| ApiError::bad_request("scrobbleThresholdSecs must be an integer 5-300"))?;
                validated.push((k.as_str(), n.to_string()));
            }
            "organizeTemplate" => {
                let s = v
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request("organizeTemplate must be a string"))?;
                validated.push((k.as_str(), file_ops::validate_template_setting(s)?));
            }
            "downloadFormat" => {
                let s = v
                    .as_str()
                    .map(|x| x.trim().to_ascii_lowercase())
                    .filter(|x| crate::downloads::is_allowed_format(x))
                    .ok_or_else(|| ApiError::bad_request("downloadFormat must be one of mp3, flac, opus, m4a, ogg, wav"))?;
                validated.push((k.as_str(), s));
            }
            "spotifyClientId" | "spotifyClientSecret" => {
                let s = v
                    .as_str()
                    .ok_or_else(|| ApiError::bad_request(format!("{k} must be a string")))?
                    .trim();
                if s.chars().count() > 200 || s.chars().any(char::is_control) {
                    return Err(ApiError::bad_request(format!("{k} is invalid")));
                }
                validated.push((k.as_str(), s.to_string()));
            }
            other => return Err(ApiError::bad_request(format!("Unknown setting: {other}"))),
        }
    }
    let conn = app.db.lock().unwrap();
    for (k, s) in validated {
        db::set_setting(&conn, k, &s)?;
    }
    Ok(Json(settings_json(&conn)))
}

fn opt_nullable_str(obj: &serde_json::Map<String, Value>, key: &str, max_len: usize) -> ApiResult<Option<Option<String>>> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(Some(None));
    }
    let s = v.as_str().ok_or_else(|| ApiError::bad_request(format!("{key} must be a string or null")))?;
    let t = s.trim();
    if t.chars().count() > max_len {
        return Err(ApiError::bad_request(format!("{key} is too long")));
    }
    if t.is_empty() {
        Ok(Some(None))
    } else {
        Ok(Some(Some(t.to_string())))
    }
}

fn opt_nullable_int(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
) -> ApiResult<Option<Option<i64>>> {
    let Some(v) = obj.get(key) else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(Some(None));
    }
    let n = v
        .as_i64()
        .filter(|&x| x >= min && x <= max)
        .ok_or_else(|| ApiError::bad_request(format!("{key} must be an integer between {min} and {max}")))?;
    Ok(Some(Some(n)))
}

pub async fn patch_track(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Expected a JSON object"))?;

    let write_file_tags = match obj.get("writeFileTags") {
        Some(v) => v.as_bool().ok_or_else(|| ApiError::bad_request("writeFileTags must be a boolean"))?,
        None => false,
    };
    if write_file_tags && !app.storage.is_writable(&app).await {
        return Err(ApiError::conflict(
            "Music library is mounted read-only; cannot write tags to files",
        ));
    }

    let metadata_locked = match obj.get("metadataLocked") {
        Some(v) => v.as_bool().ok_or_else(|| ApiError::bad_request("metadataLocked must be a boolean"))?,
        None => true,
    };

    let p_title = match obj.get("title") {
        Some(v) => {
            let s = v.as_str().map(str::trim).unwrap_or("");
            if s.is_empty() || s.chars().count() > 300 {
                return Err(ApiError::bad_request("title must be a non-empty string"));
            }
            Some(s.to_string())
        }
        None => None,
    };
    let p_artist = match obj.get("artist") {
        Some(v) => {
            let s = v.as_str().map(str::trim).unwrap_or("");
            if s.is_empty() || s.chars().count() > 300 {
                return Err(ApiError::bad_request("artist must be a non-empty string"));
            }
            Some(s.to_string())
        }
        None => None,
    };
    let p_album_artist = match obj.get("albumArtist") {
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| ApiError::bad_request("albumArtist must be a string"))?
                .trim();
            Some(s.to_string())
        }
        None => None,
    };
    let p_album = match obj.get("album") {
        Some(v) => {
            let s = v
                .as_str()
                .ok_or_else(|| ApiError::bad_request("album must be a string"))?
                .trim();
            Some(if s.is_empty() { "Unknown Album".to_string() } else { s.to_string() })
        }
        None => None,
    };
    let p_release_date = opt_nullable_str(obj, "releaseDate", 32)?;
    if let Some(Some(rd)) = &p_release_date {
        if rd.chars().any(char::is_control) {
            return Err(ApiError::bad_request("releaseDate contains control characters"));
        }
    }
    let mut p_year = opt_nullable_int(obj, "year", 1000, 2999)?;
    if p_year.is_none() {
        if let Some(Some(rd)) = &p_release_date {
            if let Some(parsed_y) = file_ops::parse_year_from_date(rd) {
                p_year = Some(Some(parsed_y));
            }
        }
    }
    let p_track_no = opt_nullable_int(obj, "trackNo", 1, 9999)?;
    let p_disc_no = opt_nullable_int(obj, "discNo", 1, 999)?;
    let p_genre = opt_nullable_str(obj, "genre", 120)?;
    let p_lyrics_synced = opt_nullable_str(obj, "lyricsSynced", 200_000)?;
    let p_lyrics_plain = opt_nullable_str(obj, "lyricsPlain", 200_000)?;
    let p_tags = tags_field(obj.get("tags"), false)?;

    // Scoped so the std MutexGuard is released before the async tag write below (not `Send`).
    {
    let conn = app.db.lock().unwrap();
    type CurTrack = (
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
    );
    let cur: CurTrack = conn
        .query_row(
            "SELECT title, artist, album_artist, album, release_date, year, track_no, disc_no, genre,
                    lyrics_synced, lyrics_plain, lyrics_source
             FROM tracks WHERE id = ?1",
            params![id],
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
                ))
            },
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Track not found"),
            other => other.into(),
        })?;

    let title = p_title.unwrap_or(cur.0);
    let artist = p_artist.unwrap_or(cur.1);
    let album_artist = match p_album_artist {
        Some(aa) if aa.is_empty() => artist.clone(),
        Some(aa) => aa,
        None => cur.2,
    };
    let album = p_album.unwrap_or(cur.3);
    let release_date = p_release_date.unwrap_or(cur.4);
    let year = p_year.unwrap_or(cur.5);
    let track_no = p_track_no.unwrap_or(cur.6);
    let disc_no = p_disc_no.unwrap_or(cur.7);
    let genre = p_genre.unwrap_or(cur.8);

    let lyrics_touched = p_lyrics_synced.is_some() || p_lyrics_plain.is_some();
    let lyrics_synced = p_lyrics_synced.unwrap_or(cur.9);
    let mut lyrics_plain = p_lyrics_plain.unwrap_or(cur.10);
    let mut lyrics_source = cur.11;
    let mut lyrics_checked = None;
    if lyrics_touched {
        if let (Some(synced), None) = (&lyrics_synced, &lyrics_plain) {
            let stripped = scanner::strip_timestamps(synced);
            if !stripped.is_empty() {
                lyrics_plain = Some(stripped);
            }
        }
        lyrics_source = if lyrics_synced.is_some() || lyrics_plain.is_some() {
            Some("manual".to_string())
        } else {
            None
        };
        lyrics_checked = Some(now_secs());
    }

    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "UPDATE tracks SET
            title = ?1,
            artist = ?2,
            album_artist = ?3,
            album = ?4,
            release_date = ?5,
            year = ?6,
            track_no = ?7,
            disc_no = ?8,
            genre = ?9,
            lyrics_synced = ?10,
            lyrics_plain = ?11,
            lyrics_source = ?12,
            lyrics_checked_at = COALESCE(?13, lyrics_checked_at),
            provider_source = 'manual',
            recognition_status = 'manual',
            metadata_locked = ?14
         WHERE id = ?15",
        params![
            title,
            artist,
            album_artist,
            album,
            release_date,
            year,
            track_no,
            disc_no,
            genre,
            lyrics_synced,
            lyrics_plain,
            lyrics_source,
            lyrics_checked,
            i64::from(metadata_locked),
            id
        ],
    )?;
    if let Some(tags) = &p_tags {
        write_track_tags(&tx, id, tags)?;
    }
    tx.commit()?;
    }

    let mut file_tags_written = false;
    let mut warning: Option<String> = None;
    if write_file_tags {
        match file_ops::write_track_tags_from_db(&app, id).await {
            Ok(()) => file_tags_written = true,
            Err(e) => warning = Some(e.message),
        }
    }
    crate::romaji::refresh_track_romaji(&app, id).await;
    let conn = app.db.lock().unwrap();

    let mut resp = json!({
        "track": get_track(&conn, id)?,
        "fileTagsWritten": file_tags_written,
    });
    if let Some(w) = warning {
        resp["warning"] = json!(w);
    }
    Ok(Json(resp))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtworkQuery {
    pub scope: Option<String>,
    pub write_file_tags: Option<bool>,
}

fn resolve_scope_track_ids(conn: &rusqlite::Connection, id: i64, scope: &str) -> ApiResult<Vec<i64>> {
    let album: String = conn
        .query_row(
            "SELECT album FROM tracks WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Track not found"),
            other => other.into(),
        })?;
    match scope {
        "track" => Ok(vec![id]),
        "album" => {
            if album.trim().is_empty() || album == "Unknown Album" {
                Ok(vec![id])
            } else {
                // Album identity is the album name only, so multi-artist albums keep one cover.
                let ids: Vec<i64> = conn
                    .prepare("SELECT id FROM tracks WHERE album = ?1")?
                    .query_map(params![album], |r| r.get(0))?
                    .collect::<Result<_, _>>()?;
                Ok(if ids.is_empty() { vec![id] } else { ids })
            }
        }
        other => Err(ApiError::bad_request(format!(
            "Invalid artwork scope '{other}' (expected 'track' or 'album')"
        ))),
    }
}

pub async fn upload_track_artwork(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<ArtworkQuery>,
    req: Request,
) -> ApiResult<Json<Value>> {
    let scope = q.scope.as_deref().unwrap_or("track");
    let write_file_tags = q.write_file_tags.unwrap_or(false);
    if write_file_tags && !app.storage.is_writable(&app).await {
        return Err(ApiError::conflict(
            "Music library is mounted read-only; cannot write cover art to files",
        ));
    }

    let target_ids = {
        let conn = app.db.lock().unwrap();
        resolve_scope_track_ids(&conn, id, scope)?
    };

    let content_type = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let raw_bytes: Vec<u8> = if content_type.starts_with("multipart/form-data") {
        let mut mp = Multipart::from_request(req, &())
            .await
            .map_err(|e| ApiError::bad_request(e.body_text()))?;
        let mut found = None;
        while let Some(field) = mp.next_field().await.map_err(|e| ApiError::bad_request(e.body_text()))? {
            if field.file_name().is_some() || field.name() == Some("file") {
                found = Some(
                    field
                        .bytes()
                        .await
                        .map_err(|e| ApiError::bad_request(e.body_text()))?
                        .to_vec(),
                );
                break;
            }
        }
        found.ok_or_else(|| ApiError::bad_request("Multipart body has no file field"))?
    } else if content_type.starts_with("application/json") {
        let b = Bytes::from_request(req, &())
            .await
            .map_err(|e| ApiError::bad_request(e.body_text()))?;
        let body: Value = serde_json::from_slice(&b)?;
        let url = body
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .ok_or_else(|| ApiError::bad_request("Provide JSON { \"url\": \"https://...\" }"))?;
        let resp = app
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| ApiError::bad_request(format!("Failed to download image: {e}")))?;
        if !resp.status().is_success() {
            return Err(ApiError::bad_request(format!(
                "Image URL returned HTTP {}",
                resp.status()
            )));
        }
        resp.bytes()
            .await
            .map_err(|e| ApiError::bad_request(format!("Failed reading image response: {e}")))?
            .to_vec()
    } else {
        Bytes::from_request(req, &())
            .await
            .map_err(|e| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, e.body_text()))?
            .to_vec()
    };

    if raw_bytes.is_empty() {
        return Err(ApiError::bad_request("Empty artwork payload"));
    }
    if raw_bytes.len() > MAX_UPLOAD {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Artwork image must be 10 MiB or smaller",
        ));
    }
    if image_ext(&raw_bytes).filter(|e| *e != "ico").is_none() {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Upload a PNG, JPEG, WebP, or GIF image",
        ));
    }

    // Scoped so the std MutexGuard is released before the async tag write below (not `Send`).
    {
    let conn = app.db.lock().unwrap();
    let art_id = scanner::store_artwork(&conn, &app.cfg, &raw_bytes)?;
    let now = now_secs();
    for tid in &target_ids {
        conn.execute(
            "UPDATE tracks SET artwork_id = ?1, artwork_source = 'custom', artwork_checked_at = ?2, metadata_locked = 1 WHERE id = ?3",
            params![art_id, now, tid],
        )?;
    }
    }

    let mut file_tags_written = false;
    if write_file_tags {
        for tid in &target_ids {
            file_ops::write_track_tags_from_db(&app, *tid).await?;
        }
        file_tags_written = true;
    }
    let conn = app.db.lock().unwrap();

    let track = get_track(&conn, id)?;
    let artwork_url = track["artworkUrl"].clone();
    Ok(Json(json!({
        "track": track,
        "updatedTracks": target_ids.len(),
        "artworkUrl": artwork_url,
        "fileTagsWritten": file_tags_written,
    })))
}

pub async fn delete_track_artwork(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<ArtworkQuery>,
) -> ApiResult<Json<Value>> {
    let scope = q.scope.as_deref().unwrap_or("track");
    let conn = app.db.lock().unwrap();
    let target_ids = resolve_scope_track_ids(&conn, id, scope)?;
    let now = now_secs();
    for tid in &target_ids {
        conn.execute(
            "UPDATE tracks SET artwork_id = NULL, artwork_source = NULL, artwork_checked_at = ?1, metadata_locked = 1 WHERE id = ?2",
            params![now, tid],
        )?;
    }
    Ok(Json(json!({
        "track": get_track(&conn, id)?,
        "updatedTracks": target_ids.len(),
    })))
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[tokio::test]
    async fn track_search_matches_unicode_punctuation_and_spaced_romaji() {
        let directory = tempfile::tempdir().unwrap();
        let cfg = crate::config::Config::for_paths(
            directory.path().join("data"),
            directory.path().join("music"),
        );
        let conn = db::open_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO tracks
                (id, path, title, artist, album_artist, album, genre, format,
                 size_bytes, mtime_secs, added_at, search_romaji, lyrics_plain, lyrics_synced)
             VALUES
                (1, 'first.flac', 'Blue-Bird', 'BEYONC\u{00c9}', 'BEYONC\u{00c9}', 'Album', 'Pop',
                 'flac', 0, 0, 0, 'a o i to ri', 'different words', '[00:02]rare refrain'),
                (2, 'second.mp3', 'Blue-Bird', 'BEYONC\u{00c9}', 'BEYONC\u{00c9}', 'Album', 'Pop',
                 'mp3', 0, 0, 0, 'a o i to ri', NULL, NULL),
                (3, 'third.flac', 'Other', 'Someone', 'Someone', 'Album', 'Rock',
                 'flac', 0, 0, 0, '', 'bluebird #favorite beyonc\u{00e9}', NULL);
             INSERT INTO track_tags (track_id, tag) VALUES (1, 'favorite'), (2, 'favorite');",
        )
        .unwrap();
        let app = AppState::new(Arc::new(Mutex::new(conn)), cfg);
        for (query, filters, expected, matched_in) in [
            ("bluebird beyonc\u{00e9}", "format", 1, "title"),
            ("Beyonc\u{00e9} \u{2014} Blue-Bird #favorite", "tag", 2, "artist"),
            ("aoitori", "format", 1, "romaji"),
            ("rare refrain", "format", 1, "lyrics"),
            ("bluebird #favorite beyonc\u{00e9}", "format", 1, "tag"),
        ] {
            let value = if filters == "format" { "flac" } else { "favorite" };
            let mut params = HashMap::from([
                ("q".into(), query.into()),
                (filters.into(), value.into()),
                ("genre".into(), "pop".into()),
                ("sort".into(), "title_asc".into()),
                ("limit".into(), "1".into()),
            ]);
            let Json(result) = list_tracks(State(app.clone()), Query(params.clone())).await.unwrap();
            assert_eq!(result["total"], expected, "{query}");
            assert_eq!(result["tracks"][0]["id"], 1, "{query}");
            assert!(result["tracks"][0]["matchedIn"]
                .as_array()
                .unwrap()
                .contains(&json!(matched_in)), "{query}");
            if matched_in == "lyrics" {
                assert_eq!(result["tracks"][0]["lyricSnippet"], "rare refrain");
            }
            if expected == 2 {
                params.insert("offset".into(), "1".into());
                let Json(next) = list_tracks(State(app.clone()), Query(params)).await.unwrap();
                assert_eq!(next["total"], 2);
                assert_eq!(next["tracks"][0]["id"], 2);
            }
        }
        let Json(result) = list_tracks(
            State(app),
            Query(HashMap::from([("q".into(), "bluebird #favorite beyonc\u{00e9}".into())])),
        ).await.unwrap();
        assert_eq!(result["total"], 2);
    }
}
