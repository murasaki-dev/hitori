//! Temporary automatic mixes. Upstream contracts: NeptuneHub/AudioMuse-AI
//! app_ivf.py (similar_tracks), app_clap_search.py, app_server_context.py.
use crate::{
    db::now_secs,
    error::{ApiError, ApiResult},
    models,
    state::AppState,
};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use reqwest::{Client, Url};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

const SEEDS: usize = 5;
const CANDIDATES: usize = 200;
const MAX_BYTES: usize = 2 * 1024 * 1024;
const SIMILAR_TIMEOUT: Duration = Duration::from_secs(10);
// CLAP may need to load its model on the first request; retain a finite bound.
const CLAP_TIMEOUT: Duration = Duration::from_secs(90);
const REFRESH_INTERVAL: Duration = Duration::from_secs(30 * 60);
const PLAYLIST_TRACK_LIMIT: usize = 25;
const RECOMMENDED_TRACK_LIMIT: usize = 16;

const MOOD_PROBES: &[(&str, &str, &str, &str)] = &[
    (
        "mood-late-night",
        "Late Night & Chill",
        "Mellow, atmospheric tracks picked by AudioMuse sonic analysis",
        "chill late night ambient mellow relaxed",
    ),
    (
        "mood-energetic",
        "Upbeat & Energetic",
        "High-energy rhythms and driving grooves from your library",
        "upbeat energetic dance driving rhythm",
    ),
    (
        "mood-focus",
        "Focus & Deep Work",
        "Calm, steady soundscapes for uninterrupted listening",
        "calm focus atmospheric instrumental study",
    ),
];

struct AudioMuse {
    base: Url,
    token: Option<String>,
    server: Option<String>,
    client: Client,
}

impl AudioMuse {
    fn from_env() -> ApiResult<Self> {
        let raw = std::env::var("HITORI_AUDIOMUSE_URL").unwrap_or_default();
        if raw.trim().is_empty() {
            return Err(ApiError::unavailable("AudioMuse is not configured. Set HITORI_AUDIOMUSE_URL; genre/year-only mixes remain available."));
        }
        Self::new(
            raw.trim(),
            std::env::var("HITORI_AUDIOMUSE_API_TOKEN").ok(),
            std::env::var("HITORI_AUDIOMUSE_SERVER").ok(),
        )
    }

    fn new(raw: &str, token: Option<String>, server: Option<String>) -> ApiResult<Self> {
        let invalid = || {
            ApiError::unavailable("Invalid AudioMuse configuration; use an HTTP(S) URL without credentials, query or fragment.")
        };
        let mut base = Url::parse(raw).map_err(|_| invalid())?;
        if !matches!(base.scheme(), "http" | "https")
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(invalid());
        }
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(SIMILAR_TIMEOUT)
            .build()
            .map_err(|_| ApiError::unavailable("Could not initialize AudioMuse connection"))?;
        Ok(Self {
            base,
            token: token.filter(|s| !s.trim().is_empty()),
            server: server.filter(|s| !s.trim().is_empty()),
            client,
        })
    }

    async fn search(&self, seed: Option<i64>, mood: Option<&str>) -> ApiResult<Vec<i64>> {
        let path = if seed.is_some() {
            "api/similar_tracks"
        } else {
            "api/clap/search"
        };
        let url = self
            .base
            .join(path)
            .map_err(|_| ApiError::unavailable("Invalid AudioMuse configuration"))?;
        let mut req = if let Some(id) = seed {
            self.client.get(url).query(&[
                ("item_id", format!("hitori-{id}")),
                ("n", CANDIDATES.to_string()),
                ("radius_similarity", "false".into()),
            ])
        } else {
            self.client
                .post(url)
                .json(&json!({"query":mood.unwrap_or_default(),"limit":CANDIDATES}))
        };
        req = req.timeout(if seed.is_some() {
            SIMILAR_TIMEOUT
        } else {
            CLAP_TIMEOUT
        });
        if let Some(server) = &self.server {
            req = req.query(&[("server", server)]);
        }
        if let Some(token) = &self.token {
            req = req.bearer_auth(token);
        }
        let mut response = req
            .send()
            .await
            .map_err(|_| ApiError::unavailable("AudioMuse is offline or timed out"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(ApiError::unavailable(match status.as_u16() {
                401 | 403 => "AudioMuse authentication failed; check its server-side API token",
                400 => "AudioMuse rejected the search; check server selection and that CLAP is enabled for mood searches",
                404 | 503 => "AudioMuse analysis is unavailable for this search; analyze the Hitori library first",
                _ => "AudioMuse search failed or returned a redirect",
            }));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| ApiError::unavailable("AudioMuse response interrupted"))?
        {
            if bytes.len() + chunk.len() > MAX_BYTES {
                return Err(ApiError::unavailable(
                    "AudioMuse response exceeded size limit",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| ApiError::unavailable("AudioMuse returned invalid JSON"))?;
        parse_results(&value, seed.is_some())
    }

    async fn check_health(&self) -> bool {
        let Ok(url) = self.base.join("api/health") else {
            return false;
        };
        let mut req = self.client.get(url).timeout(Duration::from_secs(4));
        if let Some(token) = &self.token {
            req = req.bearer_auth(token);
        }
        req.send().await.is_ok_and(|r| r.status().is_success())
    }

    async fn has_active_analysis(&self) -> bool {
        let Ok(url) = self.base.join("api/active_tasks") else {
            return false;
        };
        let mut req = self.client.get(url).timeout(Duration::from_secs(5));
        if let Some(token) = &self.token {
            req = req.bearer_auth(token);
        }
        let Ok(resp) = req.send().await else {
            return false;
        };
        if !resp.status().is_success() {
            return false;
        }
        let Ok(value) = resp.json::<Value>().await else {
            return false;
        };
        if let Some(arr) = value.as_array() {
            return !arr.is_empty();
        }
        if let Some(arr) = value.get("tasks").and_then(Value::as_array) {
            return !arr.is_empty();
        }
        false
    }

    async fn trigger_analysis(&self, album_count: i64) -> bool {
        let Ok(url) = self.base.join("api/analysis/start") else {
            return false;
        };
        let mut req = self
            .client
            .post(url)
            .timeout(Duration::from_secs(10))
            .json(&json!({
                "num_recent_albums": album_count.max(100),
                "top_n_moods": 5
            }));
        if let Some(server) = &self.server {
            req = req.query(&[("server", server)]);
        }
        if let Some(token) = &self.token {
            req = req.bearer_auth(token);
        }
        match req.send().await {
            Ok(resp) => resp.status().is_success(),
            Err(_) => false,
        }
    }
}

// Only exact provider IDs are accepted: never match titles, artists or canonical fp_ IDs.
fn provider_id(raw: &str) -> Option<i64> {
    let n = raw.strip_prefix("hitori-")?;
    if n.is_empty() || !n.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let id: i64 = n.parse().ok()?;
    (id > 0 && raw == format!("hitori-{id}")).then_some(id)
}

fn parse_results(value: &Value, similar: bool) -> ApiResult<Vec<i64>> {
    let rows = if similar {
        value.as_array()
    } else {
        value.get("results").and_then(Value::as_array)
    }
    .ok_or_else(|| ApiError::unavailable("AudioMuse returned an unexpected search response"))?;
    let mut seen = HashSet::new();
    Ok(rows
        .iter()
        .take(CANDIDATES)
        .filter_map(|r| {
            r.get("item_id")
                .and_then(Value::as_str)
                .and_then(provider_id)
        })
        .filter(|id| seen.insert(*id))
        .collect())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GenerateBody {
    mode: Mode,
    genre: Option<String>,
    mood: Option<String>,
    year_from: Option<i64>,
    year_to: Option<i64>,
    limit: Option<usize>,
}
#[derive(Deserialize, PartialEq)]
pub enum Mode {
    #[serde(rename = "mostPlayed")]
    MostPlayed,
    #[serde(rename = "criteria")]
    Criteria,
}

impl GenerateBody {
    fn validate(&mut self) -> ApiResult<usize> {
        for (name, field) in [("genre", &mut self.genre), ("mood", &mut self.mood)] {
            *field = field
                .take()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            if field.as_ref().is_some_and(|s| s.chars().count() > 200) {
                return Err(ApiError::bad_request(format!(
                    "{name} must be at most 200 characters"
                )));
            }
        }
        if self
            .year_from
            .into_iter()
            .chain(self.year_to)
            .any(|y| !(1..=9999).contains(&y))
            || matches!((self.year_from,self.year_to),(Some(a),Some(b)) if a>b)
        {
            return Err(ApiError::bad_request(
                "Years must be 1-9999 and yearFrom must not exceed yearTo",
            ));
        }
        let has_criteria = self.genre.is_some()
            || self.mood.is_some()
            || self.year_from.is_some()
            || self.year_to.is_some();
        if self.mode == Mode::MostPlayed && has_criteria {
            return Err(ApiError::bad_request(
                "Criteria are only accepted in criteria mode",
            ));
        }
        if self.mode == Mode::Criteria && !has_criteria {
            return Err(ApiError::bad_request("Choose a genre, mood or year range"));
        }
        let limit = self.limit.unwrap_or(30);
        if !(1..=100).contains(&limit) {
            return Err(ApiError::bad_request("limit must be 1-100"));
        }
        Ok(limit)
    }
}

pub async fn status() -> Json<Value> {
    Json(match AudioMuse::from_env() {
        Ok(_) => json!({"configured":true}),
        Err(e) => json!({"configured":false,"message":e.message}),
    })
}

fn eligible(conn: &Connection, b: &GenerateBody) -> ApiResult<HashSet<i64>> {
    let mut stmt = conn.prepare("SELECT id FROM tracks WHERE (?1 IS NULL OR genre = ?1 COLLATE NOCASE) AND (?2 IS NULL OR year >= ?2) AND (?3 IS NULL OR year <= ?3)")?;
    let rows = stmt
        .query_map(params![b.genre, b.year_from, b.year_to], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}
fn seeds(conn: &Connection) -> ApiResult<Vec<(i64, i64)>> {
    // Same single-admin all-time play_events model as stats; stable strongest seeds.
    let mut stmt = conn.prepare("SELECT e.track_id, COUNT(*) AS plays FROM play_events e JOIN tracks t ON t.id=e.track_id GROUP BY e.track_id ORDER BY plays DESC, e.track_id ASC LIMIT ?1")?;
    let rows = stmt
        .query_map([SEEDS as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}
fn rank(matches: &[(i64, Vec<i64>)], seeds: &[(i64, i64)], plays: &HashMap<i64, i64>) -> Vec<i64> {
    let excluded: HashSet<i64> = seeds.iter().map(|s| s.0).collect();
    let weights: HashMap<i64, i64> = seeds.iter().copied().collect();
    let mut scores: HashMap<i64, f64> = HashMap::new();
    for (seed, ids) in matches {
        for (rank, id) in ids.iter().enumerate() {
            if excluded.contains(id) || !plays.contains_key(id) {
                continue;
            }
            // Weighted reciprocal ranks plus a novelty penalty for already-played tracks.
            *scores.entry(*id).or_default() +=
                (1.0 + weights.get(seed).copied().unwrap_or(0) as f64).ln()
                    / (10.0 + rank as f64)
                    / (1.0 + plays[id].max(0) as f64).sqrt();
        }
    }
    let mut rows: Vec<_> = scores.into_iter().collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    rows.into_iter().map(|r| r.0).collect()
}

pub async fn generate(
    State(app): State<AppState>,
    Json(body): Json<GenerateBody>,
) -> ApiResult<Json<Value>> {
    generate_with(app, body, AudioMuse::from_env()).await
}

async fn generate_with(
    app: AppState,
    mut body: GenerateBody,
    upstream: ApiResult<AudioMuse>,
) -> ApiResult<Json<Value>> {
    let limit = body.validate()?;
    let (ids, name, message) = if body.mode == Mode::MostPlayed {
        let upstream = upstream?;
        let (seeds, plays) = {
            let conn = app.db.lock().unwrap();
            let seeds = seeds(&conn)?;
            let mut stmt = conn.prepare("SELECT id, play_count FROM tracks")?;
            let plays = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<HashMap<i64, i64>, _>>()?;
            (seeds, plays)
        };
        if seeds.is_empty() {
            return Err(ApiError::conflict(
                "No listening history yet; play some Hitori tracks first",
            ));
        }
        let mut matches = Vec::new();
        let mut missing = 0;
        // At most five bounded requests run together; consume in seed order so
        // ranking and floating-point accumulation stay deterministic.
        let search = |index: usize| {
            let seeds = &seeds;
            let upstream = &upstream;
            async move {
                match seeds.get(index) {
                    Some((id, _)) => Some((*id, upstream.search(Some(*id), None).await)),
                    None => None,
                }
            }
        };
        let (a, b, c, d, e) = tokio::join!(search(0), search(1), search(2), search(3), search(4));
        for (id, result) in [a, b, c, d, e].into_iter().flatten() {
            match result {
                Ok(ids) => matches.push((id, ids)),
                Err(e) if e.message.contains("analysis is unavailable") => missing += 1,
                Err(e) => return Err(e),
            }
        }
        if matches.is_empty() {
            return Err(ApiError::unavailable("AudioMuse has no analyzed listening-history seeds; analyze the Hitori library first"));
        }
        (
            rank(&matches, &seeds, &plays),
            "Based on your most played".to_owned(),
            (missing > 0)
                .then_some("Some history tracks have no AudioMuse analysis and were skipped"),
        )
    } else {
        let allowed = {
            let conn = app.db.lock().unwrap();
            eligible(&conn, &body)?
        };
        let ids = if let Some(mood) = &body.mood {
            upstream?
                .search(None, Some(mood))
                .await?
                .into_iter()
                .filter(|id| allowed.contains(id))
                .collect()
        } else {
            let mut ids: Vec<_> = allowed.into_iter().collect();
            ids.sort_unstable();
            ids
        };
        let mut labels = Vec::new();
        if let Some(genre) = &body.genre {
            labels.push(genre.clone());
        }
        if let Some(mood) = &body.mood {
            labels.push(mood.clone());
        }
        match (body.year_from, body.year_to) {
            (Some(from), Some(to)) if from == to => labels.push(from.to_string()),
            (Some(from), Some(to)) => labels.push(format!("{from}-{to}")),
            (Some(from), None) => labels.push(format!("From {from}")),
            (None, Some(to)) => labels.push(format!("Through {to}")),
            (None, None) => {}
        }
        (ids, format!("Mix: {}", labels.join(" / ")), None)
    };
    // Reverify against the current local catalogue after network I/O. Never write playlists.
    let conn = app.db.lock().unwrap();
    let current_allowed = if body.mode == Mode::Criteria {
        Some(eligible(&conn, &body)?)
    } else {
        None
    };
    let mut tracks = Vec::new();
    for id in ids {
        if current_allowed.as_ref().is_none_or(|set| set.contains(&id))
            && models::track_exists(&conn, id)?
        {
            tracks.push(models::get_track(&conn, id)?);
        }
        if tracks.len() == limit {
            break;
        }
    }
    if tracks.is_empty() {
        return Err(ApiError::not_found(
            "No matching Hitori tracks found; check criteria and AudioMuse analysis",
        ));
    }
    Ok(Json(
        json!({"automatic":true,"name":name.chars().take(200).collect::<String>(),"tracks":tracks,"message":message}),
    ))
}

// ---------------------------------------------------------------------------
// Background analysis & Netflix-style automatic playlist / recommendation engine
// ---------------------------------------------------------------------------

struct GeneratedPlaylist {
    id: String,
    kind: String,
    title: String,
    subtitle: String,
    reason: String,
    source: String,
    tracks: Vec<(i64, f64)>,
}

/// Wake the background recommendation worker (e.g. after a library scan finishes).
pub fn notify_library_changed(state: &AppState) {
    state.recommendations.wake.notify_one();
}

/// Spawn the background worker that triggers AudioMuse analysis and keeps
/// recommended tracks and automatic playlists fresh in SQLite.
pub fn spawn_worker(state: AppState) {
    tokio::spawn(async move {
        // Give the initial library scan a moment to populate tracks.
        tokio::time::sleep(Duration::from_secs(10)).await;
        loop {
            refresh_recommendations(&state).await;
            tokio::select! {
                _ = state.recommendations.wake.notified() => {
                    // Debounce rapid scan/play notifications slightly.
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                _ = tokio::time::sleep(REFRESH_INTERVAL) => {}
            }
        }
    });
}

fn library_signature(conn: &Connection) -> (i64, i64, String) {
    let (track_count, max_added): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(MAX(added_at), 0) FROM tracks",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0, 0));
    let album_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM (SELECT 1 FROM tracks GROUP BY album_artist, album)",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    (
        track_count,
        album_count,
        format!("{track_count}:{max_added}"),
    )
}

pub async fn refresh_recommendations(state: &AppState) {
    let Ok(_guard) = state.recommendations.guard.try_lock() else {
        return;
    };
    let configured = AudioMuse::from_env().ok();
    {
        let mut st = state.recommendations.status.lock().unwrap();
        st.configured = configured.is_some();
        st.refreshing = true;
        st.last_error = None;
    }

    let (track_count, album_count, sig) = {
        let conn = state.db.lock().unwrap();
        library_signature(&conn)
    };

    if track_count == 0 {
        let conn = state.db.lock().unwrap();
        let _ = conn.execute("DELETE FROM automatic_playlists", []);
        let mut st = state.recommendations.status.lock().unwrap();
        st.refreshing = false;
        st.reachable = false;
        st.analyzing = false;
        st.last_refreshed_at = Some(now_secs());
        return;
    }

    let mut reachable = false;
    let mut analyzing = false;
    if let Some(ref upstream) = configured {
        reachable = upstream.check_health().await;
        if reachable {
            analyzing = upstream.has_active_analysis().await;
            let last_sig = state
                .recommendations
                .status
                .lock()
                .unwrap()
                .last_analysis_signature
                .clone();
            if !analyzing && last_sig.as_deref() != Some(sig.as_str()) {
                if upstream.trigger_analysis(album_count).await {
                    analyzing = true;
                    state
                        .recommendations
                        .status
                        .lock()
                        .unwrap()
                        .last_analysis_signature = Some(sig);
                    tracing::info!("AudioMuse-AI library analysis started automatically");
                }
            }
        }
    }

    let result = refresh_recommendations_with(
        state,
        if reachable { configured.as_ref() } else { None },
    )
    .await;

    let mut st = state.recommendations.status.lock().unwrap();
    st.reachable = reachable;
    st.analyzing = analyzing;
    st.refreshing = false;
    st.last_refreshed_at = Some(now_secs());
    if let Err(err) = result {
        tracing::warn!("background recommendation refresh failed: {}", err.message);
        st.last_error = Some(err.message);
    }
}

fn upsert_track_moods(conn: &Connection, track_ids: &[i64], mood_label: &str, now: i64) {
    for &track_id in track_ids {
        let existing: Option<String> = conn
            .query_row(
                "SELECT moods FROM track_audio_features WHERE track_id = ?1",
                params![track_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let mut moods: Vec<String> = existing
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        if !moods.iter().any(|m| m.eq_ignore_ascii_case(mood_label)) {
            moods.push(mood_label.to_string());
            if let Ok(encoded) = serde_json::to_string(&moods) {
                let _ = conn.execute(
                    "INSERT INTO track_audio_features(track_id, moods, analyzed_at)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(track_id) DO UPDATE SET moods = excluded.moods, analyzed_at = excluded.analyzed_at",
                    params![track_id, encoded, now],
                );
            }
        }
    }
}

fn local_affinity_tracks(
    conn: &Connection,
    exclude: &HashSet<i64>,
    limit: usize,
) -> ApiResult<Vec<(i64, f64)>> {
    // Score tracks by genre & artist affinity from play history + freshness/novelty.
    let mut genre_weights: HashMap<String, f64> = HashMap::new();
    let mut artist_weights: HashMap<String, f64> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT t.genre, t.artist, COUNT(*) AS plays
             FROM play_events e JOIN tracks t ON t.id = e.track_id
             GROUP BY t.genre, t.artist",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows.flatten() {
            let w = (1.0 + row.2 as f64).ln();
            if let Some(g) = row.0.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()) {
                *genre_weights.entry(g).or_default() += w;
            }
            let a = row.1.trim().to_lowercase();
            if !a.is_empty() {
                *artist_weights.entry(a).or_default() += w;
            }
        }
    }

    let mut stmt = conn.prepare(
        "SELECT id, artist, genre, play_count, COALESCE(last_played_at, 0), added_at FROM tracks",
    )?;
    let now = now_secs();
    let mut scored: Vec<(i64, f64)> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?
        .flatten()
        .filter(|(id, ..)| !exclude.contains(id))
        .map(|(id, artist, genre, play_count, last_played, added_at)| {
            let g_score = genre
                .as_deref()
                .map(|g| g.trim().to_lowercase())
                .and_then(|g| genre_weights.get(&g).copied())
                .unwrap_or(0.0);
            let a_score = artist_weights
                .get(&artist.trim().to_lowercase())
                .copied()
                .unwrap_or(0.0);
            let novelty = 1.0 / (1.0 + play_count.max(0) as f64).sqrt();
            let recency_penalty = if last_played > 0 && now - last_played < 3 * 86400 {
                0.35
            } else {
                1.0
            };
            let freshness = if now - added_at < 30 * 86400 { 0.3 } else { 0.0 };
            // Deterministic tie-breaker spread by track id so different sessions aren't stuck on id 1..N.
            let spread = ((id.wrapping_mul(2654435761) ^ (now / 3600)) & 0xFFFF) as f64 / 655350.0;
            let score = (a_score * 1.4 + g_score * 1.0 + 0.5 + freshness) * novelty * recency_penalty + spread;
            (id, score)
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    scored.truncate(limit);
    Ok(scored)
}

async fn refresh_recommendations_with(
    state: &AppState,
    upstream: Option<&AudioMuse>,
) -> ApiResult<()> {
    let now = now_secs();
    let (seed_rows, plays, valid_ids, top_artist) = {
        let conn = state.db.lock().unwrap();
        let seed_rows = seeds(&conn)?;
        let mut stmt = conn.prepare("SELECT id, play_count FROM tracks")?;
        let plays: HashMap<i64, i64> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let valid_ids: HashSet<i64> = plays.keys().copied().collect();
        let top_artist: Option<(String, Vec<i64>)> = conn
            .query_row(
                "SELECT t.artist, COUNT(*) AS plays
                 FROM play_events e JOIN tracks t ON t.id = e.track_id
                 WHERE trim(t.artist) != ''
                 GROUP BY t.artist
                 ORDER BY plays DESC, t.artist ASC
                 LIMIT 1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(|artist| {
                let mut s = conn
                    .prepare(
                        "SELECT id FROM tracks WHERE artist = ?1 COLLATE NOCASE
                         ORDER BY play_count DESC, id ASC LIMIT 3",
                    )
                    .unwrap();
                let ids: Vec<i64> = s
                    .query_map([&artist], |r| r.get(0))
                    .unwrap()
                    .flatten()
                    .collect();
                (artist, ids)
            });
        (seed_rows, plays, valid_ids, top_artist)
    };

    if valid_ids.is_empty() {
        return Ok(());
    }

    // 1. AudioMuse similarity ranking from top played seeds (when reachable).
    let mut am_for_you: Vec<i64> = Vec::new();
    if let Some(am) = upstream {
        if !seed_rows.is_empty() {
            let mut matches = Vec::new();
            for &(seed_id, _) in &seed_rows {
                if let Ok(ids) = am.search(Some(seed_id), None).await {
                    matches.push((seed_id, ids));
                }
            }
            if !matches.is_empty() {
                am_for_you = rank(&matches, &seed_rows, &plays);
            }
        }
    }

    let mut generated: Vec<GeneratedPlaylist> = Vec::new();

    // 1a. Recommended Tracks (served as the Netflix-style "Picked for you" songs row + hero).
    let mut rec_tracks: Vec<(i64, f64)> = am_for_you
        .iter()
        .take(RECOMMENDED_TRACK_LIMIT)
        .enumerate()
        .map(|(i, &id)| (id, 100.0 - i as f64))
        .collect();
    let rec_source = if !rec_tracks.is_empty() {
        "audiomuse"
    } else {
        "local"
    };
    if rec_tracks.len() < RECOMMENDED_TRACK_LIMIT {
        let mut exclude: HashSet<i64> = rec_tracks.iter().map(|t| t.0).collect();
        for &(seed_id, _) in seed_rows.iter().take(3) {
            exclude.insert(seed_id);
        }
        let conn = state.db.lock().unwrap();
        let fallback = local_affinity_tracks(&conn, &exclude, RECOMMENDED_TRACK_LIMIT - rec_tracks.len())?;
        rec_tracks.extend(fallback);
    }
    if !rec_tracks.is_empty() {
        generated.push(GeneratedPlaylist {
            id: "recommended-tracks".into(),
            kind: "recommended_tracks".into(),
            title: "Picked For You".into(),
            subtitle: if rec_source == "audiomuse" {
                "Sonically matched to your listening history by AudioMuse-AI".into()
            } else {
                "Selected from your library based on your listening habits".into()
            },
            reason: if rec_source == "audiomuse" {
                "AUDIO ANALYSIS".into()
            } else {
                "FOR YOU".into()
            },
            source: rec_source.into(),
            tracks: rec_tracks,
        });
    }

    // 1b. "Made For You" automatic playlist.
    let mut for_you_tracks: Vec<(i64, f64)> = am_for_you
        .iter()
        .take(PLAYLIST_TRACK_LIMIT)
        .enumerate()
        .map(|(i, &id)| (id, 100.0 - i as f64))
        .collect();
    let fy_source = if !for_you_tracks.is_empty() {
        "audiomuse"
    } else {
        "local"
    };
    if for_you_tracks.len() < PLAYLIST_TRACK_LIMIT {
        let exclude: HashSet<i64> = for_you_tracks.iter().map(|t| t.0).collect();
        let conn = state.db.lock().unwrap();
        let fallback = local_affinity_tracks(&conn, &exclude, PLAYLIST_TRACK_LIMIT - for_you_tracks.len())?;
        for_you_tracks.extend(fallback);
    }
    if !for_you_tracks.is_empty() {
        generated.push(GeneratedPlaylist {
            id: "for-you".into(),
            kind: "for_you".into(),
            title: "Made For You".into(),
            subtitle: if fy_source == "audiomuse" {
                "Sonic recommendations built in the background from your top plays".into()
            } else {
                "A personalized mix tailored to your library and recent listening".into()
            },
            reason: if fy_source == "audiomuse" {
                "AUDIO ANALYSIS".into()
            } else {
                "PERSONALIZED".into()
            },
            source: fy_source.into(),
            tracks: for_you_tracks,
        });
    }

    // 2. "Because you listen to {TopArtist}" playlist.
    if let Some((artist, artist_seeds)) = top_artist {
        let mut artist_recs: Vec<(i64, f64)> = Vec::new();
        let mut used_am = false;
        if let Some(am) = upstream {
            let mut matches = Vec::new();
            for &sid in &artist_seeds {
                if let Ok(ids) = am.search(Some(sid), None).await {
                    matches.push((sid, ids));
                }
            }
            if !matches.is_empty() {
                let weighted_seeds: Vec<(i64, i64)> = artist_seeds.iter().map(|&id| (id, 5)).collect();
                let ranked = rank(&matches, &weighted_seeds, &plays);
                if !ranked.is_empty() {
                    used_am = true;
                    artist_recs = ranked
                        .into_iter()
                        .take(PLAYLIST_TRACK_LIMIT)
                        .enumerate()
                        .map(|(i, id)| (id, 100.0 - i as f64))
                        .collect();
                }
            }
        }
        if artist_recs.len() < 6 {
            let conn = state.db.lock().unwrap();
            let mut seen: HashSet<i64> = artist_recs.iter().map(|t| t.0).collect();
            // Fill with tracks from the same genres as this artist + top tracks by the artist.
            let mut stmt = conn.prepare(
                "SELECT id FROM tracks
                 WHERE genre IN (SELECT DISTINCT genre FROM tracks WHERE artist = ?1 COLLATE NOCASE AND genre IS NOT NULL AND trim(genre) != '')
                    OR artist = ?1 COLLATE NOCASE
                 ORDER BY CASE WHEN artist = ?1 COLLATE NOCASE THEN 1 ELSE 0 END, play_count DESC, id ASC
                 LIMIT ?2",
            )?;
            let ids: Vec<i64> = stmt
                .query_map(params![&artist, PLAYLIST_TRACK_LIMIT as i64], |r| r.get(0))?
                .flatten()
                .collect();
            for (i, id) in ids.into_iter().enumerate() {
                if seen.insert(id) && artist_recs.len() < PLAYLIST_TRACK_LIMIT {
                    artist_recs.push((id, 50.0 - i as f64));
                }
            }
        }
        if artist_recs.len() >= 3 {
            generated.push(GeneratedPlaylist {
                id: "because-artist".into(),
                kind: "artist_radio".into(),
                title: format!("Because you listen to {artist}"),
                subtitle: if used_am {
                    format!("Tracks with a similar sonic signature to {artist}")
                } else {
                    format!("Artists and tracks from the same world as {artist}")
                },
                reason: "BECAUSE YOU PLAYED".into(),
                source: if used_am { "audiomuse" } else { "local" }.into(),
                tracks: artist_recs,
            });
        }
    }

    // 3. Mood / Vibe mixes via AudioMuse CLAP search (also enriches track_audio_features for Stats!).
    if let Some(am) = upstream {
        for &(slug, title, subtitle, query) in MOOD_PROBES {
            if let Ok(ids) = am.search(None, Some(query)).await {
                let filtered: Vec<i64> = ids
                    .into_iter()
                    .filter(|id| valid_ids.contains(id))
                    .take(PLAYLIST_TRACK_LIMIT)
                    .collect();
                if filtered.len() >= 3 {
                    let mood_tag = match slug {
                        "mood-late-night" => "Chill",
                        "mood-energetic" => "Energetic",
                        "mood-focus" => "Focus",
                        _ => title,
                    };
                    {
                        let conn = state.db.lock().unwrap();
                        upsert_track_moods(&conn, &filtered, mood_tag, now);
                    }
                    generated.push(GeneratedPlaylist {
                        id: slug.into(),
                        kind: "mood".into(),
                        title: title.into(),
                        subtitle: subtitle.into(),
                        reason: "MOOD MIX".into(),
                        source: "audiomuse".into(),
                        tracks: filtered
                            .into_iter()
                            .enumerate()
                            .map(|(i, id)| (id, 100.0 - i as f64))
                            .collect(),
                    });
                }
            }
        }
    }

    // 4. Top Genre Mixes (up to 2).
    {
        let conn = state.db.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT trim(t.genre) AS g, COUNT(DISTINCT t.id) AS tracks, COALESCE(SUM(t.play_count), 0) AS plays
             FROM tracks t
             WHERE t.genre IS NOT NULL AND trim(t.genre) != ''
             GROUP BY lower(trim(t.genre))
             HAVING tracks >= 3
             ORDER BY plays DESC, tracks DESC, g ASC
             LIMIT 2",
        )?;
        let genres: Vec<(String, i64, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .flatten()
            .collect();
        for (idx, (genre, _count, plays_in_genre)) in genres.into_iter().enumerate() {
            let mut ts = conn.prepare(
                "SELECT id FROM tracks
                 WHERE genre = ?1 COLLATE NOCASE
                 ORDER BY play_count DESC, added_at DESC, id ASC
                 LIMIT ?2",
            )?;
            let ids: Vec<(i64, f64)> = ts
                .query_map(params![&genre, PLAYLIST_TRACK_LIMIT as i64], |r| r.get::<_, i64>(0))?
                .flatten()
                .enumerate()
                .map(|(i, id)| (id, 80.0 - i as f64))
                .collect();
            if ids.len() >= 3 {
                generated.push(GeneratedPlaylist {
                    id: format!("genre-{}", idx + 1),
                    kind: "genre".into(),
                    title: format!("{genre} Mix"),
                    subtitle: if plays_in_genre > 0 {
                        format!("Favorites and deeper cuts from your top {genre} tracks")
                    } else {
                        format!("Essential {genre} tracks from your library")
                    },
                    reason: "TOP GENRE".into(),
                    source: "local".into(),
                    tracks: ids,
                });
            }
        }

        // 5. Decade / Era Mix.
        let top_decade: Option<(i64, i64)> = conn
            .query_row(
                "SELECT (year / 10) * 10 AS decade, COUNT(*) AS cnt
                 FROM tracks
                 WHERE year BETWEEN 1920 AND 2099
                 GROUP BY decade
                 HAVING cnt >= 3
                 ORDER BY SUM(play_count) DESC, cnt DESC, decade DESC
                 LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((decade, _cnt)) = top_decade {
            let mut ds = conn.prepare(
                "SELECT id FROM tracks
                 WHERE year >= ?1 AND year < ?2
                 ORDER BY play_count DESC, year ASC, id ASC
                 LIMIT ?3",
            )?;
            let ids: Vec<(i64, f64)> = ds
                .query_map(params![decade, decade + 10, PLAYLIST_TRACK_LIMIT as i64], |r| {
                    r.get::<_, i64>(0)
                })?
                .flatten()
                .enumerate()
                .map(|(i, id)| (id, 70.0 - i as f64))
                .collect();
            if ids.len() >= 3 {
                generated.push(GeneratedPlaylist {
                    id: "decade-top".into(),
                    kind: "decade".into(),
                    title: format!("{decade}s Essentials"),
                    subtitle: format!("Standout tracks from the {decade}s in your collection"),
                    reason: "YOUR ERA".into(),
                    source: "local".into(),
                    tracks: ids,
                });
            }
        }

        // 6. Rediscover / Hidden Gems.
        let cutoff = now - 14 * 86400;
        let mut rs = conn.prepare(
            "SELECT id FROM tracks
             WHERE (play_count > 0 AND COALESCE(last_played_at, 0) < ?1) OR play_count = 0
             ORDER BY CASE WHEN play_count > 0 THEN 0 ELSE 1 END, play_count DESC, added_at DESC, id ASC
             LIMIT ?2",
        )?;
        let rediscover_ids: Vec<(i64, f64)> = rs
            .query_map(params![cutoff, PLAYLIST_TRACK_LIMIT as i64], |r| r.get::<_, i64>(0))?
            .flatten()
            .enumerate()
            .map(|(i, id)| (id, 60.0 - i as f64))
            .collect();
        if rediscover_ids.len() >= 3 {
            generated.push(GeneratedPlaylist {
                id: "rediscover".into(),
                kind: "rediscover".into(),
                title: "Rediscover".into(),
                subtitle: "Past favorites and unplayed gems waiting in your library".into(),
                reason: "HIDDEN GEMS".into(),
                source: "local".into(),
                tracks: rediscover_ids,
            });
        }
    }

    // Atomically replace cached automatic playlists in SQLite.
    let mut conn = state.db.lock().unwrap();
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM automatic_playlists", [])?;
    for (pos, pl) in generated.iter().enumerate() {
        tx.execute(
            "INSERT INTO automatic_playlists(id, kind, title, subtitle, reason, source, position, generated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                pl.id,
                pl.kind,
                pl.title,
                pl.subtitle,
                pl.reason,
                pl.source,
                pos as i64,
                now
            ],
        )?;
        for (tpos, &(track_id, score)) in pl.tracks.iter().enumerate() {
            if models::track_exists(&tx, track_id)? {
                tx.execute(
                    "INSERT OR IGNORE INTO automatic_playlist_tracks(playlist_id, track_id, position, score)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![pl.id, track_id, tpos as i64, score],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

fn load_automatic_playlist_tracks(conn: &Connection, playlist_id: &str) -> ApiResult<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT track_id FROM automatic_playlist_tracks
         WHERE playlist_id = ?1
         ORDER BY position ASC",
    )?;
    let ids: Vec<i64> = stmt
        .query_map([playlist_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut tracks = Vec::with_capacity(ids.len());
    for id in ids {
        if models::track_exists(conn, id)? {
            tracks.push(models::get_track(conn, id)?);
        }
    }
    Ok(tracks)
}

fn load_automatic_playlist_summary(
    conn: &Connection,
    row: &(String, String, String, String, String, String, i64),
) -> ApiResult<Value> {
    let (id, kind, title, subtitle, reason, source, generated_at) = row;
    let (track_count, duration_secs): (i64, f64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(t.duration_secs), 0)
         FROM automatic_playlist_tracks apt
         JOIN tracks t ON t.id = apt.track_id
         WHERE apt.playlist_id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut art_stmt = conn.prepare(
        "SELECT DISTINCT a.sha256, a.ext
         FROM automatic_playlist_tracks apt
         JOIN tracks t ON t.id = apt.track_id
         JOIN artworks a ON a.id = t.artwork_id
         WHERE apt.playlist_id = ?1
         ORDER BY apt.position ASC
         LIMIT 4",
    )?;
    let preview_artworks: Vec<String> = art_stmt
        .query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .flatten()
        .filter_map(|(sha, ext)| models::artwork_url(Some(sha), Some(ext)))
        .collect();
    Ok(json!({
        "id": id,
        "kind": kind,
        "title": title,
        "subtitle": subtitle,
        "reason": reason,
        "source": source,
        "generatedAt": generated_at,
        "trackCount": track_count,
        "durationSecs": duration_secs,
        "previewArtworks": preview_artworks,
    }))
}

/// GET /api/recommendations — returns background-generated recommended tracks & automatic playlists.
pub async fn get_recommendations(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    // If nothing is cached yet but the library has tracks, populate local mixes synchronously
    // on the first read and also wake the background worker for full AudioMuse enrichment.
    let needs_seed = {
        let conn = app.db.lock().unwrap();
        let cached: i64 = conn
            .query_row("SELECT COUNT(*) FROM automatic_playlists", [], |r| r.get(0))
            .unwrap_or(0);
        let tracks: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
            .unwrap_or(0);
        cached == 0 && tracks > 0
    };
    if needs_seed {
        let _ = refresh_recommendations_with(&app, None).await;
        app.recommendations.wake.notify_one();
    }

    let (recommended_tracks, playlists, analyzed_tracks) = {
        let conn = app.db.lock().unwrap();
        let recommended_tracks = load_automatic_playlist_tracks(&conn, "recommended-tracks")?;
        let mut stmt = conn.prepare(
            "SELECT id, kind, title, subtitle, reason, source, generated_at
             FROM automatic_playlists
             WHERE kind != 'recommended_tracks'
             ORDER BY position ASC, id ASC",
        )?;
        let rows: Vec<(String, String, String, String, String, String, i64)> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut playlists = Vec::with_capacity(rows.len());
        for row in &rows {
            let summary = load_automatic_playlist_summary(&conn, row)?;
            if summary["trackCount"].as_i64().unwrap_or(0) > 0 {
                playlists.push(summary);
            }
        }
        let analyzed_tracks: i64 = conn
            .query_row("SELECT COUNT(*) FROM track_audio_features", [], |r| r.get(0))
            .unwrap_or(0);
        (recommended_tracks, playlists, analyzed_tracks)
    };

    let mut status = app.recommendations.status.lock().unwrap().clone();
    status.configured = AudioMuse::from_env().is_ok();

    Ok(Json(json!({
        "status": {
            "configured": status.configured,
            "reachable": status.reachable,
            "analyzing": status.analyzing,
            "refreshing": status.refreshing,
            "lastRefreshedAt": status.last_refreshed_at,
            "analyzedTracks": analyzed_tracks,
            "lastError": status.last_error,
        },
        "recommendedTracks": recommended_tracks,
        "playlists": playlists,
    })))
}

/// GET /api/recommendations/playlists/{id} — full tracklist for one background-generated playlist.
pub async fn get_recommendation_playlist(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let row: (String, String, String, String, String, String, i64) = conn
        .query_row(
            "SELECT id, kind, title, subtitle, reason, source, generated_at
             FROM automatic_playlists WHERE id = ?1",
            [&id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| ApiError::not_found("Automatic playlist not found"))?;
    let mut summary = load_automatic_playlist_summary(&conn, &row)?;
    let tracks = load_automatic_playlist_tracks(&conn, &id)?;
    summary["tracks"] = json!(tracks);
    Ok(Json(summary))
}

/// POST /api/recommendations/playlists/{id}/save — save a generated automatic playlist as a regular playlist.
pub async fn save_recommendation_playlist(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let conn = app.db.lock().unwrap();
    let (title, subtitle): (String, String) = conn
        .query_row(
            "SELECT title, subtitle FROM automatic_playlists WHERE id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| ApiError::not_found("Automatic playlist not found"))?;
    let mut stmt = conn.prepare(
        "SELECT track_id FROM automatic_playlist_tracks WHERE playlist_id = ?1 ORDER BY position ASC",
    )?;
    let track_ids: Vec<i64> = stmt
        .query_map([&id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if track_ids.is_empty() {
        return Err(ApiError::not_found("Automatic playlist has no tracks"));
    }
    let now = now_secs();
    conn.execute(
        "INSERT INTO playlists(name, description, cover_url, created_at, updated_at)
         VALUES (?1, ?2, NULL, ?3, ?3)",
        params![title, subtitle, now],
    )?;
    let playlist_id = conn.last_insert_rowid();
    for (pos, track_id) in track_ids.into_iter().enumerate() {
        if models::track_exists(&conn, track_id)? {
            conn.execute(
                "INSERT INTO playlist_tracks(playlist_id, track_id, position, added_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![playlist_id, track_id, pos as i64, now],
            )?;
        }
    }
    Ok((
        StatusCode::CREATED,
        Json(crate::playlists::detail(&conn, playlist_id)?),
    ))
}

/// POST /api/recommendations/refresh — trigger an asynchronous background refresh.
pub async fn trigger_refresh(State(app): State<AppState>) -> (StatusCode, Json<Value>) {
    app.recommendations.wake.notify_one();
    let st = app.recommendations.status.lock().unwrap().clone();
    (
        StatusCode::ACCEPTED,
        Json(json!({
            "ok": true,
            "refreshing": true,
            "configured": AudioMuse::from_env().is_ok(),
            "reachable": st.reachable,
            "analyzing": st.analyzing,
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        extract::Query,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::{get, post},
        Router,
    };
    use std::sync::{Arc, Mutex};

    fn body(v: Value) -> GenerateBody {
        serde_json::from_value(v).unwrap()
    }
    fn app() -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open_memory().unwrap();
        for (id, genre, year) in [
            (1, "Rock", 2000),
            (2, "Rock", 2001),
            (3, "Jazz", 2001),
            (4, "Rock", 1990),
            (5, "Rock", 2001),
            (6, "Rock", 2001),
            (7, "Rock", 2001),
        ] {
            conn.execute("INSERT INTO tracks(id,path,title,artist,album_artist,album,format,size_bytes,mtime_secs,added_at,genre,year) VALUES (?1,?2,'Song','Artist','Artist','Album','mp3',0,0,0,?3,?4)", params![id, format!("{id}.mp3"),genre,year]).unwrap();
        }
        let mut cfg = crate::config::Config::for_paths(dir.path().into(), dir.path().into());
        cfg.auth_setup_code = Some("automatic-test".into());
        (dir, AppState::new(Arc::new(Mutex::new(conn)), cfg))
    }
    async fn mock(router: Router) -> (AudioMuse, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        (
            AudioMuse::new(
                &url,
                Some("test-secret".into()),
                Some("Hitori server".into()),
            )
            .unwrap(),
            task,
        )
    }
    fn ids(result: &Value) -> Vec<i64> {
        result["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_i64().unwrap())
            .collect()
    }
    fn assert_no_writes(app: &AppState) {
        let conn = app.db.lock().unwrap();
        for table in ["playlists", "playlist_tracks"] {
            assert_eq!(
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
    }
    #[tokio::test]
    async fn local_criteria_work_without_configuration_and_never_save() {
        let (_dir, app) = app();
        let result = generate_with(
            app.clone(),
            body(json!({"mode":"criteria","genre":"rock","yearFrom":2000,"yearTo":2001,"limit":2})),
            Err(ApiError::unavailable("missing config")),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(ids(&result), vec![1, 2]);
        assert_eq!(result["automatic"], true);
        assert_no_writes(&app);
        assert_eq!(
            generate_with(
                app,
                body(json!({"mode":"criteria","yearFrom":2020})),
                Err(ApiError::unavailable("missing"))
            )
            .await
            .unwrap_err()
            .status,
            StatusCode::NOT_FOUND
        );
    }
    #[tokio::test]
    async fn clap_uses_exact_ids_rank_and_local_criteria() {
        let router = Router::new().route("/api/clap/search",post(|Query(q): Query<HashMap<String,String>>, headers: HeaderMap, Json(b): Json<Value>| async move {
            assert_eq!(q["server"],"Hitori server");
            assert_eq!(headers["authorization"],"Bearer test-secret");
            assert_eq!(b["query"],"relaxed"); assert_eq!(b["limit"],200);
            Json(json!({"results":[{"item_id":"hitori-3"},{"item_id":"hitori-4"},{"item_id":"hitori-5"},{"item_id":"fp_2"},{"item_id":"2"},{"item_id":"hitori-999"},{"item_id":"hitori-2"},{"item_id":"hitori-5"}]}))
        }));
        let (upstream, task) = mock(router).await;
        let (_dir, app) = app();
        let result = generate_with(app.clone(),body(json!({"mode":"criteria","genre":"Rock","mood":"relaxed","yearFrom":2000,"yearTo":2001})),Ok(upstream)).await.unwrap().0;
        assert_eq!(ids(&result), vec![5, 2]);
        assert_no_writes(&app);
        task.abort();
    }
    #[tokio::test]
    async fn most_played_combines_strongest_seeds_and_novelty() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let logged = calls.clone();
        let router = Router::new().route("/api/similar_tracks",get(move |Query(q): Query<HashMap<String,String>>,headers: HeaderMap| {
            let calls = logged.clone(); async move {
                assert_eq!(q["server"],"Hitori server"); assert_eq!(q["n"],"200");
                assert_eq!(q["radius_similarity"],"false"); assert_eq!(headers["authorization"],"Bearer test-secret");
                calls.lock().unwrap().push(q["item_id"].clone());
                Json(json!([{"item_id":"hitori-1"},{"item_id":"hitori-2"},{"item_id":"hitori-6"},{"item_id":"hitori-7"},{"item_id":"hitori-3"},{"item_id":"hitori-999"},{"item_id":"other-5"}]))
            }
        }));
        let (upstream, task) = mock(router).await;
        let (_dir, app) = app();
        {
            let conn = app.db.lock().unwrap();
            for id in 1..=5 {
                for _ in 0..(7 - id) {
                    crate::stats::record_play(&conn, id, "web", 30.0, true, 1000, None).unwrap();
                }
            }
        }
        let result = generate_with(
            app.clone(),
            body(json!({"mode":"mostPlayed"})),
            Ok(upstream),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(ids(&result), vec![6, 7]);
        assert_eq!(
            {
                let mut calls = calls.lock().unwrap().clone();
                calls.sort();
                calls
            },
            vec!["hitori-1", "hitori-2", "hitori-3", "hitori-4", "hitori-5"]
        );
        assert_no_writes(&app);
        task.abort();
        let ranked = rank(
            &[(1, vec![2, 3, 4])],
            &[(1, 10)],
            &HashMap::from([(2, 100), (3, 0), (4, 0)]),
        );
        assert_eq!(ranked, vec![3, 4, 2]);
        assert_eq!(
            rank(
                &[(1, vec![3]), (2, vec![4])],
                &[(1, 1), (2, 1)],
                &HashMap::from([(3, 0), (4, 0)])
            ),
            vec![3, 4]
        );
    }
    #[tokio::test]
    async fn errors_do_not_expose_secrets_or_follow_redirects() {
        for status in [
            StatusCode::TEMPORARY_REDIRECT,
            StatusCode::UNAUTHORIZED,
            StatusCode::NOT_FOUND,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            let router = Router::new().route(
                "/api/clap/search",
                post(move || async move {
                    (
                        status,
                        [("location", "http://127.0.0.1:1/secret")],
                        "test-secret server internals",
                    )
                        .into_response()
                }),
            );
            let (upstream, task) = mock(router).await;
            let err = upstream.search(None, Some("mood")).await.unwrap_err();
            assert_eq!(err.status, StatusCode::SERVICE_UNAVAILABLE);
            assert!(!err.message.contains("test-secret"));
            assert!(!err.message.contains("server internals"));
            if status == StatusCode::TEMPORARY_REDIRECT {
                assert!(err.message.contains("redirect"));
            }
            task.abort();
        }
        let upstream = AudioMuse::new("http://127.0.0.1:1", None, None).unwrap();
        assert!(upstream
            .search(Some(1), None)
            .await
            .unwrap_err()
            .message
            .contains("offline"));
    }
    #[tokio::test]
    async fn malformed_and_oversized_responses_are_rejected() {
        for payload in ["{broken".to_string(), "x".repeat(MAX_BYTES + 1)] {
            let router = Router::new().route(
                "/api/clap/search",
                post(move || {
                    let p = payload.clone();
                    async move { p }
                }),
            );
            let (upstream, task) = mock(router).await;
            assert!(upstream.search(None, Some("mood")).await.is_err());
            task.abort();
        }
        assert!(parse_results(&json!({"results":[]}), true).is_err());
        assert!(parse_results(&json!([]), false).is_err());
    }
    #[tokio::test]
    async fn empty_analysis_and_missing_history_have_clear_errors() {
        let router = Router::new().route(
            "/api/similar_tracks",
            get(|| async { StatusCode::NOT_FOUND }),
        );
        let (upstream, task) = mock(router).await;
        let (_dir, app) = app();
        let err = generate_with(
            app.clone(),
            body(json!({"mode":"mostPlayed"})),
            Ok(upstream),
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("history"));
        let router = Router::new().route(
            "/api/similar_tracks",
            get(|| async { StatusCode::NOT_FOUND }),
        );
        let (missing, missing_task) = mock(router).await;
        crate::stats::record_play(&app.db.lock().unwrap(), 1, "web", 30.0, true, 1000, None)
            .unwrap();
        let upstream = AudioMuse::new("http://127.0.0.1:1", None, None).unwrap();
        let missing_error =
            generate_with(app.clone(), body(json!({"mode":"mostPlayed"})), Ok(missing))
                .await
                .unwrap_err();
        assert!(missing_error.message.contains("no analyzed"));
        missing_task.abort();
        let err = generate_with(app, body(json!({"mode":"mostPlayed"})), Ok(upstream))
            .await
            .unwrap_err();
        assert!(err.message.contains("offline"));
        task.abort();
    }
    #[test]
    fn validation_and_mapping_are_strict() {
        for raw in [
            "1",
            "fp_1",
            "hitori-01",
            "hitori--1",
            "hitori-0",
            "hitori-9223372036854775808",
            "other-1",
        ] {
            assert_eq!(provider_id(raw), None);
        }
        assert_eq!(provider_id("hitori-42"), Some(42));
        for v in [
            json!({"mode":"criteria"}),
            json!({"mode":"criteria","genre":"Rock","limit":0}),
            json!({"mode":"criteria","yearFrom":2020,"yearTo":2000}),
            json!({"mode":"mostPlayed","mood":"sad"}),
        ] {
            assert!(body(v).validate().is_err());
        }
        for url in [
            "file:///secret",
            "http://user:secret@localhost",
            "http://localhost?token=secret",
            "http://localhost/#secret",
        ] {
            assert!(AudioMuse::new(url, None, None).is_err());
        }
    }
    #[tokio::test]
    async fn routes_require_session_and_save_is_explicit_and_ordered() {
        use axum::{
            body::{to_bytes, Body},
            http::{header, Request},
        };
        use tower::ServiceExt;
        let (_dir, app) = app();

        let router = crate::api::router(app.clone());
        let request = |method: &str, path: &str, payload: Value, cookie: Option<&str>| {
            let mut r = Request::builder()
                .method(method)
                .uri(path)
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(cookie) = cookie {
                r = r
                    .header(header::COOKIE, cookie)
                    .header("x-hitori-csrf", "1");
            }
            r.body(Body::from(payload.to_string())).unwrap()
        };
        let setup = router
            .clone()
            .oneshot(request(
                "POST",
                "/api/auth/setup",
                json!({"setupCode":"automatic-test","username":"admin","password":"test-password"}),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(setup.status(), StatusCode::CREATED);
        let cookie = setup.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        for (method, path, payload) in [
            ("GET", "/api/automatic-playlists/status", json!(null)),
            (
                "POST",
                "/api/automatic-playlists/generate",
                json!({"mode":"criteria","genre":"Rock"}),
            ),
        ] {
            let response = router
                .clone()
                .oneshot(request(method, path, payload, None))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
        let generated = router
            .clone()
            .oneshot(request(
                "POST",
                "/api/automatic-playlists/generate",
                json!({"mode":"criteria","genre":"Rock","limit":2}),
                Some(&cookie),
            ))
            .await
            .unwrap();
        assert_eq!(generated.status(), StatusCode::OK);
        assert_eq!(
            generated.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert_no_writes(&app);
        let saved = router
            .clone()
            .oneshot(request(
                "POST",
                "/api/playlists",
                json!({"name":"Saved mix","trackIds":[5,2,1]}),
                Some(&cookie),
            ))
            .await
            .unwrap();
        assert_eq!(saved.status(), StatusCode::CREATED);
        let result: Value =
            serde_json::from_slice(&to_bytes(saved.into_body(), 100_000).await.unwrap()).unwrap();
        let ids: Vec<_> = result["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["track"]["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, vec![5, 2, 1]);
        let response = router
            .oneshot(request(
                "GET",
                "/audiomuse/catalog/rest/ping.view",
                json!(null),
                None,
            ))
            .await
            .unwrap();
        assert!(matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED
        ));
        let result: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 100_000).await.unwrap())
                .unwrap();
        assert!(
            result.get("subsonic-response").is_some(),
            "catalog must use its own authorization outside session guard"
        );
    }
    #[tokio::test]
    async fn criteria_names_use_clear_year_bounds() {
        let (_dir, app) = app();
        for (criteria, expected) in [
            (
                json!({"mode":"criteria","genre":"Rock","yearFrom":2000}),
                "Mix: Rock / From 2000",
            ),
            (
                json!({"mode":"criteria","yearTo":2000}),
                "Mix: Through 2000",
            ),
            (
                json!({"mode":"criteria","yearFrom":2000,"yearTo":2001}),
                "Mix: 2000-2001",
            ),
            (
                json!({"mode":"criteria","yearFrom":2001,"yearTo":2001}),
                "Mix: 2001",
            ),
        ] {
            let result = generate_with(
                app.clone(),
                body(criteria),
                Err(ApiError::unavailable("unused")),
            )
            .await
            .unwrap()
            .0;
            assert_eq!(result["name"], expected);
        }
        assert_no_writes(&app);
        assert!(CLAP_TIMEOUT > SIMILAR_TIMEOUT);
        assert!(CLAP_TIMEOUT <= Duration::from_secs(90));
    }

    #[tokio::test]
    async fn five_seed_requests_run_concurrently_without_saving() {
        let barrier = Arc::new(tokio::sync::Barrier::new(SEEDS));
        let router = Router::new().route(
            "/api/similar_tracks",
            get(move || {
                let barrier = barrier.clone();
                async move {
                    // A serial implementation cannot complete this barrier.
                    barrier.wait().await;
                    Json(json!([{"item_id":"hitori-6"},{"item_id":"hitori-7"}]))
                }
            }),
        );
        let (upstream, task) = mock(router).await;
        let (_dir, app) = app();
        for id in 1..=5 {
            crate::stats::record_play(&app.db.lock().unwrap(), id, "web", 30.0, true, 1000, None)
                .unwrap();
        }
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            generate_with(
                app.clone(),
                body(json!({"mode":"mostPlayed"})),
                Ok(upstream),
            ),
        )
        .await;
        task.abort();
        let result = result.expect("all five seed calls must overlap").unwrap().0;
        assert_eq!(ids(&result), vec![6, 7]);
        assert_no_writes(&app);
    }

    #[tokio::test]
    async fn background_recommendations_generate_cache_moods_and_save() {
        let router = Router::new()
            .route(
                "/api/similar_tracks",
                get(|| async {
                    Json(json!([
                        {"item_id": "hitori-6"},
                        {"item_id": "hitori-7"},
                        {"item_id": "hitori-5"},
                        {"item_id": "hitori-3"}
                    ]))
                }),
            )
            .route(
                "/api/clap/search",
                post(|| async {
                    Json(json!({
                        "results": [
                            {"item_id": "hitori-1"},
                            {"item_id": "hitori-2"},
                            {"item_id": "hitori-3"},
                            {"item_id": "hitori-4"}
                        ]
                    }))
                }),
            );
        let (upstream, task) = mock(router).await;
        let (_dir, app) = app();
        {
            let conn = app.db.lock().unwrap();
            crate::stats::record_play(&conn, 1, "web", 120.0, true, 1_700_000_000, Some(0)).unwrap();
            crate::stats::record_play(&conn, 1, "web", 120.0, true, 1_700_086_400, Some(0)).unwrap();
        }
        refresh_recommendations_with(&app, Some(&upstream))
            .await
            .unwrap();
        task.abort();

        let rec = get_recommendations(State(app.clone())).await.unwrap().0;
        let playlists = rec["playlists"].as_array().unwrap();
        assert!(playlists.iter().any(|p| p["id"] == "for-you" && p["source"] == "audiomuse"));
        assert!(playlists.iter().any(|p| p["id"] == "mood-late-night"));
        assert!(playlists.iter().any(|p| p["id"] == "genre-1"));
        assert!(!rec["recommendedTracks"].as_array().unwrap().is_empty());

        let mood_count: i64 = app
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM track_audio_features", [], |r| r.get(0))
            .unwrap();
        assert!(mood_count >= 3, "CLAP mood mixes should populate track_audio_features");

        let detail = get_recommendation_playlist(State(app.clone()), Path("for-you".into()))
            .await
            .unwrap()
            .0;
        assert!(!detail["tracks"].as_array().unwrap().is_empty());

        let (status, saved) =
            save_recommendation_playlist(State(app.clone()), Path("for-you".into()))
                .await
                .unwrap();
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(saved.0["name"], "Made For You");
        assert!(!saved.0["tracks"].as_array().unwrap().is_empty());

        // Wrapped stats should also see genres, decades, moods, and streaks.
        let stats = crate::stats::compute_stats(
            &app.db.lock().unwrap(),
            "all",
            1_700_100_000,
            Some(0),
        )
        .unwrap();
        assert_eq!(stats["topGenres"][0]["genre"], "Rock");
        assert_eq!(stats["topDecades"][0]["decade"], 2000);
        assert!(!stats["topMoods"].as_array().unwrap().is_empty());
        assert_eq!(stats["wrapped"]["longestStreakDays"], 2);
        assert!(stats["wrapped"]["personality"]["title"].as_str().is_some());
    }
}
