use crate::{
    db::now_secs,
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{
    extract::{Query, State},
    http::StatusCode,
    Json,
};
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

#[derive(Deserialize)]
pub struct PlayBody {
    #[serde(rename = "trackId")]
    track_id: i64,
    source: Option<String>,
    #[serde(rename = "listenedSecs", default)]
    listened_secs: f64,
    #[serde(default)]
    completed: bool,
    #[serde(rename = "playedAt")]
    played_at: Option<i64>,
    /// JS `Date.getTimezoneOffset()` of the client (minutes, UTC minus local).
    #[serde(rename = "tzOffsetMinutes")]
    tz_offset_minutes: Option<i64>,
}

/// (hour 0-23, weekday 0=Mon..6=Sun, YYYY-MM-DD) of `ts` in the client's zone (or server-local).
pub fn local_parts(ts: i64, tz_offset_minutes: Option<i64>) -> Option<(i64, i64, String)> {
    let fmt = |h: u32, wd: u32, d: String| Some((h as i64, wd as i64, d));
    match tz_offset_minutes {
        Some(off) if (-1440..=1440).contains(&off) => {
            let dt: NaiveDateTime = Utc.timestamp_opt(ts - off * 60, 0).single()?.naive_utc();
            fmt(dt.hour(), dt.weekday().num_days_from_monday(), dt.format("%Y-%m-%d").to_string())
        }
        _ => {
            let dt = Local.timestamp_opt(ts, 0).single()?;
            fmt(dt.hour(), dt.weekday().num_days_from_monday(), dt.format("%Y-%m-%d").to_string())
        }
    }
}

/// Record a play event, bumping the track's play_count / last_played_at.
pub fn record_play(
    conn: &Connection,
    track_id: i64,
    source: &str,
    listened: f64,
    completed: bool,
    played_at: i64,
    tz_offset_minutes: Option<i64>,
) -> ApiResult<i64> {
    if !crate::models::track_exists(conn, track_id)? {
        return Err(ApiError::not_found("Track not found"));
    }
    let (hour, dow, _) =
        local_parts(played_at, tz_offset_minutes).ok_or_else(|| ApiError::bad_request("Invalid playedAt"))?;
    conn.execute(
        "INSERT INTO play_events(track_id, user_id, played_at, hour_of_day, day_of_week, source, listened_secs, completed)
         VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![track_id, played_at, hour, dow, source, listened.max(0.0), completed as i64],
    )?;
    let id = conn.last_insert_rowid();
    conn.execute(
        "UPDATE tracks SET play_count = play_count + 1, last_played_at = ?1 WHERE id = ?2",
        params![played_at, track_id],
    )?;
    Ok(id)
}

pub async fn post_play(
    State(app): State<AppState>,
    Json(b): Json<PlayBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let source = b.source.unwrap_or_else(|| "web".into());
    if source.len() > 32 || source.is_empty() {
        return Err(ApiError::bad_request("source must be 1-32 characters"));
    }
    let now = now_secs();
    let at = b.played_at.filter(|t| *t > 0 && *t <= now + 60).unwrap_or(now);
    let conn = app.db.lock().unwrap();
    let id = record_play(&conn, b.track_id, &source, b.listened_secs, b.completed, at, b.tz_offset_minutes)?;
    Ok((StatusCode::CREATED, Json(json!({ "ok": true, "eventId": id }))))
}

pub fn range_cutoff(range: &str, now: i64) -> Option<Option<i64>> {
    match range {
        "7d" => Some(Some(now - 7 * 86400)),
        "30d" => Some(Some(now - 30 * 86400)),
        "90d" => Some(Some(now - 90 * 86400)),
        "year" => Some(Some(now - 365 * 86400)),
        "all" => Some(None),
        _ => None,
    }
}

/// Filters accepted by `GET /api/stats`.
#[derive(Debug, Clone)]
pub struct StatsFilter {
    pub range: String,
    pub year: Option<i32>,
    pub from: Option<String>,
    pub to: Option<String>,
}

impl Default for StatsFilter {
    fn default() -> Self {
        Self { range: "30d".to_string(), year: None, from: None, to: None }
    }
}

pub fn parse_stats_filter(q: &HashMap<String, String>) -> ApiResult<StatsFilter> {
    let range = q
        .get("range")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("30d")
        .to_string();

    let year = match q.get("year").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let value: i64 = raw
                .parse()
                .map_err(|_| ApiError::bad_request("year must be an integer between 1970 and 2100"))?;
            if !(1970..=2100).contains(&value) {
                return Err(ApiError::bad_request(
                    "year must be an integer between 1970 and 2100",
                ));
            }
            Some(value as i32)
        }
        None => None,
    };

    let parse_date = |key: &str| -> ApiResult<Option<String>> {
        match q.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(raw) => {
                NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                    .map_err(|_| ApiError::bad_request(format!("{key} must be a YYYY-MM-DD date")))?;
                Ok(Some(raw.to_string()))
            }
            None => Ok(None),
        }
    };
    let from = parse_date("from")?;
    let to = parse_date("to")?;

    if year.is_some() && (from.is_some() || to.is_some()) {
        return Err(ApiError::bad_request("year cannot be combined with from or to"));
    }
    if let (Some(from), Some(to)) = (&from, &to) {
        let f = NaiveDate::parse_from_str(from, "%Y-%m-%d")
            .map_err(|_| ApiError::bad_request("from must be a YYYY-MM-DD date"))?;
        let t = NaiveDate::parse_from_str(to, "%Y-%m-%d")
            .map_err(|_| ApiError::bad_request("to must be a YYYY-MM-DD date"))?;
        if f > t {
            return Err(ApiError::bad_request("from must be on or before to"));
        }
    }
    if year.is_none() && from.is_none() && to.is_none() && range_cutoff(&range, 0).is_none() {
        return Err(ApiError::bad_request(
            "range must be one of 7d, 30d, 90d, year, all",
        ));
    }

    Ok(StatsFilter { range, year, from, to })
}

/// Timestamp for a local wall-clock `naive` value (client offset in JS `getTimezoneOffset` form,
/// or the server `Local` zone when no valid offset is supplied).
fn local_wall_clock_ts(naive: NaiveDateTime, tz: Option<i64>) -> i64 {
    if let Some(off) = tz.filter(|off| (-1440..=1440).contains(off)) {
        naive.and_utc().timestamp() + off * 60
    } else {
        Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|dt| dt.timestamp())
            .unwrap_or_else(|| naive.and_utc().timestamp())
    }
}

fn local_date_bounds(date: NaiveDate, tz: Option<i64>) -> (i64, i64) {
    let start = date.and_hms_opt(0, 0, 0).expect("valid midnight");
    let end = date.and_hms_opt(23, 59, 59).expect("valid end of day");
    (local_wall_clock_ts(start, tz), local_wall_clock_ts(end, tz))
}

fn available_play_years(conn: &Connection, tz: Option<i64>) -> rusqlite::Result<Vec<i32>> {
    let mut stmt = conn.prepare("SELECT played_at FROM play_events")?;
    let mut years: Vec<i32> = stmt
        .query_map([], |r| r.get::<_, i64>(0))?
        .filter_map(Result::ok)
        .filter_map(|ts| local_parts(ts, tz))
        .filter_map(|(_, _, date)| date.get(..4).and_then(|y| y.parse::<i32>().ok()))
        .collect();
    years.sort_unstable_by(|a, b| b.cmp(a));
    years.dedup();
    Ok(years)
}

#[derive(Default)]
struct Agg {
    plays: i64,
    secs: f64,
}

impl Agg {
    fn add(&mut self, secs: f64) {
        self.plays += 1;
        self.secs += secs;
    }
}

pub fn compute_stats(conn: &Connection, range: &str, now: i64, tz: Option<i64>) -> ApiResult<Value> {
    let filter = StatsFilter { range: range.to_string(), ..Default::default() };
    compute_stats_filtered(conn, &filter, now, tz)
}

pub fn compute_stats_filtered(
    conn: &Connection,
    filter: &StatsFilter,
    now: i64,
    tz: Option<i64>,
) -> ApiResult<Value> {
    let parse_date = |raw: &str| {
        NaiveDate::parse_from_str(raw, "%Y-%m-%d")
            .map_err(|_| ApiError::bad_request("Invalid date filter"))
    };
    let (lower, upper, range_label): (i64, i64, &str) = if let Some(year) = filter.year {
        let start = NaiveDate::from_ymd_opt(year, 1, 1)
            .ok_or_else(|| ApiError::bad_request("year must be between 1970 and 2100"))?;
        let end = NaiveDate::from_ymd_opt(year, 12, 31)
            .ok_or_else(|| ApiError::bad_request("year must be between 1970 and 2100"))?;
        (local_date_bounds(start, tz).0, local_date_bounds(end, tz).1, "year")
    } else if filter.from.is_some() || filter.to.is_some() {
        let lower = match &filter.from {
            Some(from) => local_date_bounds(parse_date(from)?, tz).0,
            None => 0,
        };
        let upper = match &filter.to {
            Some(to) => local_date_bounds(parse_date(to)?, tz).1,
            None => i64::MAX,
        };
        (lower, upper, "custom")
    } else {
        let cutoff = range_cutoff(&filter.range, now)
            .ok_or_else(|| ApiError::bad_request("range must be one of 7d, 30d, 90d, year, all"))?;
        (cutoff.unwrap_or(0), i64::MAX, filter.range.as_str())
    };
    let available_years = available_play_years(conn, tz)?;

    let mut stmt = conn.prepare(
        "SELECT e.id, e.track_id, e.played_at, e.hour_of_day, e.day_of_week, e.source, e.listened_secs, e.completed,
                t.title, t.artist, t.album_artist, t.album, a.sha256, a.ext
         FROM play_events e JOIN tracks t ON t.id = e.track_id LEFT JOIN artworks a ON a.id = t.artwork_id
         WHERE e.played_at >= ?1 AND e.played_at <= ?2 ORDER BY e.played_at DESC, e.id DESC",
    )?;
    struct Row {
        id: i64,
        track_id: i64,
        played_at: i64,
        hour: usize,
        dow: usize,
        source: String,
        secs: f64,
        completed: bool,
        title: String,
        artist: String,
        album_artist: String,
        album: String,
        art: Option<String>,
    }
    let rows: Vec<Row> = stmt
        .query_map(params![lower, upper], |r| {
            Ok(Row {
                id: r.get(0)?,
                track_id: r.get(1)?,
                played_at: r.get(2)?,
                hour: r.get::<_, i64>(3)? as usize,
                dow: r.get::<_, i64>(4)? as usize,
                source: r.get(5)?,
                secs: r.get(6)?,
                completed: r.get(7)?,
                title: r.get(8)?,
                artist: r.get(9)?,
                album_artist: r.get(10)?,
                album: r.get(11)?,
                art: crate::models::artwork_url(r.get(12)?, r.get(13)?),
            })
        })?
        .collect::<Result<_, _>>()?;

    let mut by_hour: Vec<Agg> = (0..24).map(|_| Agg::default()).collect();
    let mut by_wd: Vec<Agg> = (0..7).map(|_| Agg::default()).collect();
    let mut by_date: BTreeMap<String, Agg> = BTreeMap::new();
    let mut by_month: BTreeMap<String, Agg> = BTreeMap::new();
    let mut tracks: HashMap<i64, (Agg, &Row)> = HashMap::new();
    let mut artists: HashMap<&str, Agg> = HashMap::new();
    let mut albums: HashMap<(&str, &str), (Agg, Option<&str>)> = HashMap::new();
    let (mut total, mut completed, mut secs) = (0i64, 0i64, 0f64);
    for r in &rows {
        total += 1;
        secs += r.secs;
        if r.completed {
            completed += 1;
        }
        by_hour[r.hour.min(23)].add(r.secs);
        by_wd[r.dow.min(6)].add(r.secs);
        if let Some((_, _, d)) = local_parts(r.played_at, tz) {
            if let Some(month) = d.get(..7) {
                by_month.entry(month.to_string()).or_default().add(r.secs);
            }
            by_date.entry(d).or_default().add(r.secs);
        }
        tracks.entry(r.track_id).or_insert_with(|| (Agg::default(), r)).0.add(r.secs);
        artists.entry(r.artist.as_str()).or_default().add(r.secs);
        albums
            .entry((r.album_artist.as_str(), r.album.as_str()))
            .or_insert_with(|| (Agg::default(), r.art.as_deref()))
            .0
            .add(r.secs);
    }

    let mut top_tracks: Vec<_> = tracks.into_iter().collect();
    top_tracks.sort_by(|a, b| b.1 .0.plays.cmp(&a.1 .0.plays).then(a.0.cmp(&b.0)));
    let mut top_artists: Vec<_> = artists.into_iter().collect();
    top_artists.sort_by(|a, b| b.1.plays.cmp(&a.1.plays).then(a.0.cmp(b.0)));
    let mut top_albums: Vec<_> = albums.into_iter().collect();
    top_albums.sort_by(|a, b| b.1 .0.plays.cmp(&a.1 .0.plays).then(a.0.cmp(&b.0)));

    Ok(json!({
        "range": range_label,
        "availableYears": available_years,
        "year": filter.year,
        "from": filter.from,
        "to": filter.to,
        "totals": {
            "plays": total,
            "completedPlays": completed,
            "listenedSecs": secs,
            "uniqueTracks": top_tracks.len(),
            "uniqueArtists": top_artists.len(),
            "uniqueAlbums": top_albums.len(),
        },
        "topTracks": top_tracks.iter().take(10).map(|(id, (a, r))| json!({
            "trackId": id, "title": r.title, "artist": r.artist, "album": r.album,
            "artworkUrl": r.art, "plays": a.plays, "listenedSecs": a.secs,
        })).collect::<Vec<_>>(),
        "topArtists": top_artists.iter().take(10).map(|(n, a)| json!({
            "artist": n, "plays": a.plays, "listenedSecs": a.secs,
        })).collect::<Vec<_>>(),
        "topAlbums": top_albums.iter().take(10).map(|((aa, al), (a, art))| json!({
            "album": al, "albumArtist": aa, "artworkUrl": art, "plays": a.plays, "listenedSecs": a.secs,
        })).collect::<Vec<_>>(),
        "byHour": by_hour.iter().enumerate().map(|(h, a)| json!({
            "hour": h, "plays": a.plays, "listenedSecs": a.secs,
        })).collect::<Vec<_>>(),
        "byWeekday": by_wd.iter().enumerate().map(|(d, a)| json!({
            "weekday": d, "plays": a.plays, "listenedSecs": a.secs,
        })).collect::<Vec<_>>(),
        "byDate": by_date.iter().map(|(d, a)| json!({
            "date": d, "plays": a.plays, "listenedSecs": a.secs,
        })).collect::<Vec<_>>(),
        "byMonth": by_month.iter().map(|(m, a)| json!({
            "month": m, "plays": a.plays, "listenedSecs": a.secs,
        })).collect::<Vec<_>>(),
        "recentPlays": rows.iter().take(20).map(|r| json!({
            "eventId": r.id, "trackId": r.track_id, "title": r.title, "artist": r.artist,
            "album": r.album, "artworkUrl": r.art, "playedAt": r.played_at, "source": r.source,
            "listenedSecs": r.secs, "completed": r.completed,
        })).collect::<Vec<_>>(),
    }))
}

pub async fn get_stats(
    State(app): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let filter = parse_stats_filter(&q)?;
    let tz = q.get("tzOffsetMinutes").and_then(|v| v.parse::<i64>().ok());
    let conn = app.db.lock().unwrap();
    Ok(Json(compute_stats_filtered(&conn, &filter, now_secs(), tz)?))
}
