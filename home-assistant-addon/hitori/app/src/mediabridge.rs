use crate::{
    auth::Auth,
    cast,
    config::Config,
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Extension, Json,
};
use reqwest::{Client, Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, MutexGuard};

const TIMEOUT: Duration = Duration::from_secs(5);
const STATUS_LIMIT: usize = 1024 * 1024;

#[derive(Clone)]
pub(crate) struct MediaBridge {
    peers: Arc<StdMutex<HashMap<String, MediaBridge>>>,
    endpoint: Option<String>,
    name: String,
    client: Client,
    playback: Arc<Mutex<Option<Playback>>>,
}

struct Playback {
    id: String,
    detached: bool,
    track_id: i64,
    identity: Url,
    epoch: Option<u64>,
    last_near_end: Option<Instant>,
    finished: bool,
    position: f64,
    duration: f64,
}

#[derive(Deserialize)]
struct ReceiverStatus {
    current: Option<String>,
    playback_epoch: u64,
    playback_state: String,
    playback_error: Option<String>,
    position_seconds: Option<f64>,
    duration_seconds: Option<f64>,
    #[serde(default)]
    history_items: Vec<HistoryItem>,
    #[serde(default)]
    mirroring: bool,
    #[serde(default)]
    steam: Value,
}

#[derive(Deserialize)]
struct HistoryItem {
    url: String,
}

fn receiver_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

impl MediaBridge {
    pub(crate) fn new(cfg: &Config) -> Self {
        Self {
            peers: Arc::new(StdMutex::new(HashMap::new())),
            endpoint: cfg
                .mediabridge_url
                .clone()
                .filter(|url| !url.trim().is_empty()),
            name: cfg.mediabridge_name.clone(),
            client: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(2))
                .timeout(TIMEOUT)
                .build()
                .expect("MediaBridge HTTP client"),
            playback: Arc::new(Mutex::new(None)),
        }
    }

    async fn lock(&self) -> ApiResult<MutexGuard<'_, Option<Playback>>> {
        tokio::time::timeout(TIMEOUT, self.playback.lock())
            .await
            .map_err(|_| ApiError::unavailable("MediaBridge is busy"))
    }

    async fn request(
        &self,
        method: Method,
        route: &'static str,
        body: Option<Value>,
    ) -> ApiResult<reqwest::Response> {
        let base = self
            .endpoint
            .as_deref()
            .ok_or_else(|| ApiError::unavailable("MediaBridge is not configured"))?;
        let mut url = receiver_url(base)
            .ok_or_else(|| ApiError::unavailable("Use a full MediaBridge HTTP(S) origin, for example http://192.168.1.50:8765 (native HTTP default). Use the actual receiver port if different; omit the path, credentials, query, and fragment"))?;
        url.set_path(route);
        let mut request = self.client.request(method, url);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|_| ApiError::unavailable("Cannot connect to MediaBridge from Hitori. Check the receiver address, actual listening port, Docker network routing, and firewall; localhost inside Docker refers to the Hitori container"))?;
        match response.status() {
            code if code.is_success() => Ok(response),
            StatusCode::CONFLICT => Err(ApiError::conflict(
                "MediaBridge could not apply the operation",
            )),
            _ => Err(ApiError::new(
                StatusCode::BAD_GATEWAY,
                format!("MediaBridge returned HTTP {} for {}. Verify the receiver origin and endpoint compatibility", response.status().as_u16(), route),
            )),
        }
    }

    async fn get_status(&self) -> ApiResult<ReceiverStatus> {
        let mut response = self.request(Method::GET, "/status", None).await?;
        let invalid = || {
            ApiError::new(StatusCode::BAD_GATEWAY, "Incompatible MediaBridge /status response: expected receiver JSON with playback_epoch and playback_state")
        };
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| invalid())? {
            if chunk.len() > STATUS_LIMIT - bytes.len() {
                return Err(invalid());
            }
            bytes.extend_from_slice(&chunk);
        }
        let status: ReceiverStatus = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if !matches!(
            status.playback_state.as_str(),
            "idle" | "playing" | "paused" | "loading" | "error"
        ) {
            return Err(invalid());
        }
        Ok(status)
    }

    async fn post(&self, path: &'static str, body: Option<Value>) -> ApiResult<()> {
        self.request(Method::POST, path, body).await?;
        Ok(())
    }
}

fn nonnegative(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

impl Playback {
    fn matches_url(&self, candidate: &str) -> bool {
        let Ok(mut url) = Url::parse(candidate) else {
            return false;
        };
        let pairs: Vec<_> = url
            .query_pairs()
            .into_owned()
            .filter(|(key, _)| key != "castToken")
            .collect();
        url.query_pairs_mut().clear().extend_pairs(pairs);
        url == self.identity
    }

    fn owns(&self, status: &ReceiverStatus) -> bool {
        !self.detached
            && self
                .epoch
                .is_none_or(|epoch| epoch == status.playback_epoch)
            && status
                .current
                .as_deref()
                .is_some_and(|url| self.matches_url(url))
    }

    fn json(&self, state: &str) -> Value {
        json!({"playbackId": self.id, "trackId": self.track_id, "state": state, "position": self.position, "duration": self.duration})
    }

    fn observe(&mut self, status: &ReceiverStatus) -> Value {
        if self.owns(status) {
            self.epoch = Some(status.playback_epoch);
            if let Some(position) = status.position_seconds.filter(|value| nonnegative(*value)) {
                self.position = position;
            }
            if let Some(duration) = status
                .duration_seconds
                .filter(|value| nonnegative(*value) && *value > 0.0)
            {
                self.duration = duration;
            }
            let state = if status.playback_error.is_some() {
                "error"
            } else {
                match status.playback_state.as_str() {
                    "playing" => "playing",
                    "paused" => "paused",
                    "loading" => "loading",
                    _ => "error",
                }
            };
            self.last_near_end = match (state, status.position_seconds, status.duration_seconds) {
                ("playing", Some(position), Some(duration))
                    if nonnegative(position)
                        && duration > 0.0
                        && position <= duration
                        && duration - position <= 3.0_f64.min(duration / 4.0) =>
                {
                    Some(Instant::now())
                }
                _ => None,
            };
            return self.json(state);
        }
        if self.detached
            || status.current.is_some()
            || status.playback_state != "idle"
            || self.epoch != Some(status.playback_epoch)
        {
            self.detached = true;
            self.last_near_end = None;
            self.finished = false;
            self.position = 0.0;
            self.duration = 0.0;
            return self.json(if status.current.is_some() || status.mirroring {
                "unrelated"
            } else {
                "idle"
            });
        }
        if status.playback_error.is_some() {
            self.last_near_end = None;
            self.finished = false;
            return self.json("error");
        }
        // The receiver keeps the epoch when mpv exits, and archives the item at the
        // head of history. Its API does not expose EOF separately from a clean quit.
        if status
            .history_items
            .first()
            .is_some_and(|item| self.matches_url(&item.url))
            && (self.finished
                || self
                    .last_near_end
                    .is_some_and(|at| at.elapsed() <= Duration::from_secs(8)))
        {
            self.finished = true;
            self.position = self.duration;
            return self.json("finished");
        }
        self.last_near_end = None;
        self.json("idle")
    }
}

pub(crate) async fn status(Extension(bridge): Extension<MediaBridge>) -> ApiResult<Json<Value>> {
    let mut session = bridge.lock().await?;
    let (available, playback, error) = match bridge.get_status().await {
        Ok(receiver) => {
            let playback = session.as_mut().map(|playback| playback.observe(&receiver));
            (true, playback, None)
        }
        Err(error) => {
            let playback = session.as_mut().map(|playback| {
                playback.last_near_end = None;
                playback.finished = false;
                playback.json("error")
            });
            (
                false,
                playback,
                bridge.endpoint.as_ref().map(|_| error.message),
            )
        }
    };
    Ok(Json(json!({
        "configured": bridge.endpoint.is_some(), "available": available,
        "name": bridge.name, "playback": playback, "error": error
    })))
}

#[derive(Deserialize)]
pub(crate) struct Play {
    #[serde(rename = "trackId")]
    track_id: i64,
    position: Option<f64>,
    autoplay: Option<bool>,
}

pub(crate) async fn play(
    State(app): State<AppState>,
    Extension(auth): Extension<Auth>,
    Extension(bridge): Extension<MediaBridge>,
    Json(body): Json<Play>,
) -> ApiResult<Json<Value>> {
    let position = body.position.unwrap_or(0.0);
    if !nonnegative(position) {
        return Err(ApiError::bad_request(
            "position must be finite and non-negative",
        ));
    }
    let track = crate::models::get_track(&app.db.lock().unwrap(), body.track_id)?;
    let title = track["title"].as_str();
    let duration = track["durationSecs"].as_f64().unwrap_or_default();
    // Only operator-configured public URLs are eligible for a remote fetch.
    let base = cast::resolve_base_url(&app, &HeaderMap::new())?;
    let mut identity = receiver_url(&base).ok_or_else(|| {
        ApiError::bad_request("Configure a public Hitori HTTP(S) origin for MediaBridge")
    })?;
    let path = format!("/api/tracks/{}/stream", body.track_id);
    let playback_id = uuid::Uuid::new_v4().to_string();
    identity.set_path(&path);
    identity
        .query_pairs_mut()
        .append_pair("hitoriPlayback", &playback_id);
    let mut signed = identity.clone();
    signed
        .query_pairs_mut()
        .append_pair("castToken", &auth.cast_token(&path));

    let mut session = bridge.lock().await?;
    if let Some(playback) = session.as_mut() {
        playback.last_near_end = None;
    }
    bridge
        .post(
            "/play",
            Some(json!({
                "url": signed.as_str(), "local": true, "title": title, "autoplay": false,
                "start_position_seconds": position, "duration_seconds": duration
            })),
        )
        .await?;
    *session = Some(Playback {
        id: playback_id.clone(),
        detached: false,
        track_id: body.track_id,
        identity,
        epoch: None,
        last_near_end: None,
        finished: false,
        position,
        duration,
    });

    if body.autoplay == Some(false) {
        let playback = session.as_mut().expect("playback was assigned");
        tokio::time::timeout(TIMEOUT, async {
            loop {
                let receiver = bridge.get_status().await?;
                if !playback.owns(&receiver) || receiver.playback_error.is_some() {
                    return Err(ApiError::conflict(
                        "MediaBridge did not confirm the current Hitori track",
                    ));
                }
                playback.epoch = Some(receiver.playback_epoch);
                match receiver.playback_state.as_str() {
                    "paused" => return Ok(()),
                    "playing" => return bridge.post("/pause", None).await,
                    "loading" => tokio::time::sleep(Duration::from_millis(150)).await,
                    _ => {
                        return Err(ApiError::conflict(
                            "MediaBridge playback could not be paused",
                        ))
                    }
                }
            }
        })
        .await
        .map_err(|_| ApiError::unavailable("MediaBridge did not become controllable in time"))??;
    }
    Ok(Json(json!({"playbackId": playback_id})))
}

#[derive(Deserialize)]
pub(crate) struct Command {
    command: String,
    value: Option<f64>,
    #[serde(rename = "playbackId")]
    playback_id: Option<String>,
}

pub(crate) async fn command(
    Extension(bridge): Extension<MediaBridge>,
    Json(body): Json<Command>,
) -> ApiResult<Json<Value>> {
    let (path, payload) = match (body.command.as_str(), body.value) {
        ("pause", None) => ("/pause", None),
        ("resume", None) => ("/resume", None),
        ("stop", None) => ("/close", None),
        ("seek", Some(position)) if nonnegative(position) => {
            ("/seek", Some(json!({"position": position})))
        }
        ("volume", Some(volume)) if (0.0..=1.0).contains(&volume) => {
            ("/volume", Some(json!({"volume": volume})))
        }
        _ => {
            return Err(ApiError::bad_request(
                "Invalid MediaBridge command or value",
            ))
        }
    };
    let mut session = bridge.lock().await?;
    let playback = session
        .as_mut()
        .ok_or_else(|| ApiError::conflict("No active Hitori playback on MediaBridge"))?;
    if body
        .playback_id
        .as_deref()
        .is_some_and(|id| id != playback.id)
    {
        return Err(ApiError::conflict("MediaBridge playback ID is stale"));
    }
    let receiver = bridge.get_status().await?;
    if !playback.owns(&receiver) || playback.finished {
        playback.observe(&receiver);
        return Err(ApiError::conflict(
            "MediaBridge is no longer playing the current Hitori track",
        ));
    }
    if path == "/close" && (receiver.mirroring || receiver.steam["active"].as_bool() == Some(true))
    {
        return Err(ApiError::conflict(
            "MediaBridge is also running another session",
        ));
    }
    playback.epoch = Some(receiver.playback_epoch);
    if matches!(path, "/seek" | "/pause" | "/close") {
        playback.last_near_end = None;
    }
    bridge.post(path, payload).await?;
    if path == "/close" {
        *session = None;
    }
    Ok(Json(json!({"accepted": true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{response::IntoResponse, Router};
    use std::sync::Mutex as StdMutex;

    #[derive(Default)]
    struct Mock {
        status: Value,
        status_failure: Option<StatusCode>,
        requests: Vec<(String, Value)>,
    }

    #[tokio::test]
    async fn mediabridge_mock_playback_and_controls() {
        let mock = Arc::new(StdMutex::new(Mock::default()));
        let receiver = Router::new().fallback({
            let mock = Arc::clone(&mock);
            move |method: axum::http::Method, uri: axum::http::Uri, bytes: axum::body::Bytes| {
                let mock = Arc::clone(&mock);
                async move {
                    let mut mock = mock.lock().unwrap();
                    let path = uri.path();
                    if path == "/status" {
                        if let Some(raw) = mock.status.as_str() {
                            return (StatusCode::OK, raw.to_owned()).into_response();
                        }
                        return (
                            mock.status_failure.unwrap_or(StatusCode::OK),
                            Json(mock.status.clone()),
                        )
                            .into_response();
                    }
                    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                    let Mock {
                        status, requests, ..
                    } = &mut *mock;
                    requests.push((path.to_string(), body));
                    assert_eq!(method, axum::http::Method::POST);
                    if path == "/play" {
                        *status = json!({
                            "current": requests.last().unwrap().1["url"],
                            "playback_epoch": requests.len(), "playback_state": "playing",
                            "position_seconds": 2, "duration_seconds": 30
                        });
                    }
                    if path == "/pause" {
                        status["playback_state"] = json!("paused");
                    }
                    if path == "/close" {
                        status["current"] = Value::Null;
                        status["playback_state"] = json!("idle");
                        status["playback_epoch"] = json!(requests.len());
                    }
                    (StatusCode::OK, Json(json!({"ok": true}))).into_response()
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, receiver).await.unwrap() });
        let root = tempfile::tempdir().unwrap();
        let mut cfg = Config::for_paths(root.path().join("data"), root.path().join("music"));
        cfg.mediabridge_url = Some(endpoint);
        cfg.public_url = Some("http://hitori.example:8100".into());
        let conn = crate::db::open_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO tracks (id, path, title, artist, album_artist, album, format,
                size_bytes, mtime_secs, added_at, duration_secs)
             VALUES (12, 'song.flac', 'Title', 'Artist', 'Artist', 'Album', 'flac', 0, 0, 0, 30);",
        )
        .unwrap();
        let app = AppState::new(Arc::new(StdMutex::new(conn)), cfg);
        let bridge = MediaBridge::new(&app.cfg);
        let auth = Auth::new(app.clone());
        let load = |autoplay| {
            play(
                State(app.clone()),
                Extension(auth.clone()),
                Extension(bridge.clone()),
                Json(Play {
                    track_id: 12,
                    position: Some(2.0),
                    autoplay: Some(autoplay),
                }),
            )
        };
        let read = || status(Extension(bridge.clone()));
        let control = |name: &str, value, playback_id: Option<String>| {
            command(
                Extension(bridge.clone()),
                Json(Command {
                    command: name.into(),
                    value,
                    playback_id,
                }),
            )
        };
        let first = load(false).await.unwrap().0;
        let first_id = first["playbackId"].as_str().unwrap().to_owned();
        assert_eq!(read().await.unwrap().0["playback"]["playbackId"], first_id);
        assert_eq!(read().await.unwrap().0["playback"]["state"], "paused");
        let _ = control("seek", Some(10.0), Some(first_id.clone()))
            .await
            .unwrap();
        let _ = control("volume", Some(0.25), None).await.unwrap();
        {
            let mock = mock.lock().unwrap();
            let body = &mock.requests[0].1;
            let url = Url::parse(body["url"].as_str().unwrap()).unwrap();
            assert_eq!(url.host_str(), Some("hitori.example"));
            assert_eq!(url.path(), "/api/tracks/12/stream");
            assert!(url.query_pairs().any(|(key, _)| key == "castToken"));
            assert_eq!(body["autoplay"], false);
            assert_eq!(body["local"], true);
            assert_eq!(body["start_position_seconds"], 2.0);
            assert_eq!(mock.requests[2], ("/seek".into(), json!({"position":10.0})));
            assert_eq!(mock.requests[3], ("/volume".into(), json!({"volume":0.25})));
        }

        // External replacement cannot inherit this track or accept Hitori commands.
        mock.lock().unwrap().status["current"] = json!("http://other.example/video");
        assert_eq!(
            control("stop", None, None).await.unwrap_err().status,
            StatusCode::CONFLICT
        );
        let unrelated = read().await.unwrap().0;
        assert_eq!(unrelated["playback"]["state"], "unrelated");
        assert_eq!(unrelated["playback"]["playbackId"], first_id);
        assert_eq!(unrelated["playback"]["position"], 0.0);
        assert_eq!(mock.lock().unwrap().requests.len(), 4);

        let second = load(true).await.unwrap().0;
        let second_id = second["playbackId"].as_str().unwrap();
        assert_ne!(first_id, second_id);
        assert_eq!(
            control("seek", Some(10.0), Some(first_id))
                .await
                .unwrap_err()
                .status,
            StatusCode::CONFLICT
        );
        {
            let mut mock = mock.lock().unwrap();
            let mut redacted = Url::parse(mock.status["current"].as_str().unwrap()).unwrap();
            let pairs: Vec<_> = redacted
                .query_pairs()
                .into_owned()
                .filter(|(key, _)| key != "castToken")
                .collect();
            redacted.query_pairs_mut().clear().extend_pairs(pairs);
            mock.status["current"] = json!(redacted.as_str());
            mock.status["position_seconds"] = json!(28.0);
        }
        assert_eq!(read().await.unwrap().0["playback"]["trackId"], 12);
        {
            let mut mock = mock.lock().unwrap();
            let current = mock.status["current"].take();
            mock.status["playback_state"] = json!("idle");
            mock.status["history_items"] = json!([{"url": current}]);
        }
        let finished = read().await.unwrap().0;
        assert_eq!(finished["playback"]["state"], "finished");
        assert_eq!(finished["playback"]["playbackId"], second_id);

        let _ = load(true).await.unwrap();
        assert_eq!(read().await.unwrap().0["playback"]["state"], "playing");
        {
            let mut mock = mock.lock().unwrap();
            let current = mock.status["current"].take();
            mock.status["playback_state"] = json!("idle");
            mock.status["history_items"] = json!([{"url": current}]);
        }
        assert_eq!(read().await.unwrap().0["playback"]["state"], "idle");
        mock.lock().unwrap().status["playback_error"] = json!("Decoder failed");
        let error = read().await.unwrap().0;
        assert_eq!(error["available"], true);
        assert_eq!(error["playback"]["state"], "error");

        let _ = load(true).await.unwrap();
        mock.lock().unwrap().status["position_seconds"] = json!(28.0);
        assert_eq!(read().await.unwrap().0["playback"]["state"], "playing");
        {
            let mut mock = mock.lock().unwrap();
            mock.status_failure = Some(StatusCode::BAD_GATEWAY);
        }
        let failure = read().await.unwrap().0;
        assert_eq!(failure["available"], false);
        assert_eq!(failure["playback"]["state"], "error");
        {
            let mut mock = mock.lock().unwrap();
            mock.status_failure = None;
            let current = mock.status["current"].take();
            mock.status["playback_state"] = json!("idle");
            mock.status["history_items"] = json!([{"url": current}]);
        }
        assert_eq!(read().await.unwrap().0["playback"]["state"], "idle");

        let _ = load(true).await.unwrap();
        let valid = mock.lock().unwrap().status.clone();
        mock.lock().unwrap().status = json!({"message": "non-receiver JSON"});
        let invalid = read().await.unwrap().0;
        assert_eq!(invalid["available"], false);
        assert_eq!(invalid["playback"]["state"], "error");
        mock.lock().unwrap().status = json!("<html>not a receiver</html>");
        assert_eq!(read().await.unwrap().0["available"], false);
        mock.lock().unwrap().status = valid;

        mock.lock().unwrap().status["mirroring"] = json!(true);
        assert_eq!(
            control("stop", None, None).await.unwrap_err().status,
            StatusCode::CONFLICT
        );
        assert_ne!(mock.lock().unwrap().requests.last().unwrap().0, "/close");
        mock.lock().unwrap().status["mirroring"] = json!(false);
        let _ = control("stop", None, None).await.unwrap();
        assert_eq!(mock.lock().unwrap().requests.last().unwrap().0, "/close");
        assert!(read().await.unwrap().0["playback"].is_null());

        let _ = load(true).await.unwrap();
        server.abort();
        let value = read().await.unwrap().0;
        assert_eq!(value["available"], false);
        assert_eq!(value["playback"]["state"], "error");
    }

    #[tokio::test]
    async fn mediabridge_mock_rejects_redirects() {
        let router = Router::new()
            .route(
                "/status",
                axum::routing::get(|| async {
                    axum::response::Redirect::temporary("/redirect-target")
                }),
            )
            .route(
                "/redirect-target",
                axum::routing::get(|| async {
                    panic!("receiver redirect was followed");
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut cfg = Config::for_paths("data".into(), "music".into());
        cfg.mediabridge_url = Some(endpoint);
        let bridge = MediaBridge::new(&cfg);
        assert_eq!(
            bridge.get_status().await.err().unwrap().status,
            StatusCode::BAD_GATEWAY
        );
        let response = status(Extension(bridge)).await.unwrap().0;
        assert_eq!(response["configured"], true);
        assert_eq!(response["available"], false);
        assert!(response["playback"].is_null());
        server.abort();
    }
}

const CLIENTS_KEY: &str = "mediabridge_clients";

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ClientEntry {
    id: String,
    name: String,
    url: String,
    source: String,
}

#[derive(Deserialize)]
pub(crate) struct ClientInput {
    name: String,
    url: String,
}

#[derive(Default, Deserialize)]
pub(crate) struct Selection {
    #[serde(rename = "clientId")]
    client_id: Option<String>,
}

fn saved(conn: &rusqlite::Connection) -> ApiResult<Vec<ClientEntry>> {
    use rusqlite::OptionalExtension;
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [CLIENTS_KEY],
            |row| row.get(0),
        )
        .optional()?;
    raw.map(|raw| {
        serde_json::from_str(&raw)
            .map_err(|_| ApiError::internal("Invalid saved MediaBridge clients"))
    })
    .unwrap_or_else(|| Ok(Vec::new()))
}

fn entries(app: &AppState) -> ApiResult<Vec<ClientEntry>> {
    entries_locked(app, &app.db.lock().unwrap())
}

// Invalid environment values must never disclose credentials or URL tokens in settings.
fn display_environment_url(raw: &str) -> String {
    if let Some(url) = receiver_url(raw) {
        url.to_string()
    } else if raw.trim().parse::<std::net::IpAddr>().is_ok() {
        raw.trim().to_owned()
    } else {
        "[invalid MediaBridge origin]".into()
    }
}

fn entries_locked(app: &AppState, conn: &rusqlite::Connection) -> ApiResult<Vec<ClientEntry>> {
    let mut clients = saved(conn)?;
    if let Some(url) = app
        .cfg
        .mediabridge_url
        .as_ref()
        .filter(|url| !url.trim().is_empty())
    {
        clients.push(ClientEntry {
            id: "environment".into(),
            name: app.cfg.mediabridge_name.clone(),
            url: display_environment_url(url),
            source: "environment".into(),
        });
    }
    Ok(clients)
}

pub(crate) async fn clients(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"clients": entries(&app)?})))
}

fn store_client(app: &AppState, id: Option<&str>, input: ClientInput) -> ApiResult<ClientEntry> {
    if id == Some("environment") {
        return Err(ApiError::bad_request(
            "Environment MediaBridge client is read-only",
        ));
    }
    let name = input.name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(ApiError::bad_request(
            "MediaBridge name must contain 1 to 120 bytes",
        ));
    }
    let url = receiver_url(input.url.trim()).ok_or_else(|| ApiError::bad_request(
        "Use a full MediaBridge HTTP(S) origin, for example http://192.168.1.50:8765 (native HTTP default). Use the actual receiver port if different; omit the path, credentials, query, and fragment. A bare IP is not a full origin",
    ))?.to_string();
    let conn = app.db.lock().unwrap();
    let mut clients = saved(&conn)?;
    if id.is_some_and(|id| !clients.iter().any(|client| client.id == id)) {
        return Err(ApiError::not_found("MediaBridge client not found"));
    }
    let duplicate_env = app
        .cfg
        .mediabridge_url
        .as_deref()
        .and_then(receiver_url)
        .is_some_and(|env| env.as_str() == url);
    if duplicate_env
        || clients
            .iter()
            .any(|client| Some(client.id.as_str()) != id && client.url == url)
    {
        return Err(ApiError::conflict(
            "A MediaBridge client with this origin already exists",
        ));
    }
    let entry = ClientEntry {
        id: id
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        name: name.into(),
        url,
        source: "settings".into(),
    };
    if let Some(existing) = clients.iter_mut().find(|client| client.id == entry.id) {
        *existing = entry.clone();
    } else {
        clients.push(entry.clone());
    }
    crate::db::set_setting(
        &conn,
        CLIENTS_KEY,
        &serde_json::to_string(&clients)
            .map_err(|_| ApiError::internal("Cannot encode MediaBridge clients"))?,
    )?;
    Ok(entry)
}

pub(crate) async fn create_client(
    State(app): State<AppState>,
    Json(input): Json<ClientInput>,
) -> ApiResult<(StatusCode, Json<ClientEntry>)> {
    Ok((StatusCode::CREATED, Json(store_client(&app, None, input)?)))
}
pub(crate) async fn update_client(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<ClientInput>,
) -> ApiResult<Json<ClientEntry>> {
    Ok(Json(store_client(&app, Some(&id), input)?))
}
pub(crate) async fn delete_client(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Extension(bridge): Extension<MediaBridge>,
) -> ApiResult<StatusCode> {
    if id == "environment" {
        return Err(ApiError::bad_request(
            "Environment MediaBridge client is read-only",
        ));
    }
    let conn = app.db.lock().unwrap();
    let mut clients = saved(&conn)?;
    let count = clients.len();
    clients.retain(|client| client.id != id);
    if count == clients.len() {
        return Err(ApiError::not_found("MediaBridge client not found"));
    }
    crate::db::set_setting(
        &conn,
        CLIENTS_KEY,
        &serde_json::to_string(&clients)
            .map_err(|_| ApiError::internal("Cannot encode MediaBridge clients"))?,
    )?;
    bridge.peers.lock().unwrap().remove(&id);
    Ok(StatusCode::NO_CONTENT)
}

impl MediaBridge {
    fn select(&self, app: &AppState, selection: Selection) -> ApiResult<Self> {
        // Keep DB -> peers ordering through cache lookup/update. A settings edit or
        // deletion cannot invalidate this snapshot while we wait for the cache lock.
        let conn = app.db.lock().unwrap();
        let clients = entries_locked(app, &conn)?;
        // Preserve the environment default for legacy callers. Without it, use the first saved client.
        let entry = match selection.client_id.as_deref() {
            Some(id) => Some(
                clients
                    .iter()
                    .find(|client| client.id == id)
                    .ok_or_else(|| ApiError::not_found("MediaBridge client not found"))?,
            ),
            None => clients
                .iter()
                .find(|client| client.id == "environment")
                .or_else(|| clients.first()),
        };
        let Some(entry) = entry else {
            return Ok(self.clone());
        };
        if entry.id == "environment" {
            return Ok(self.clone());
        }
        let mut peers = self.peers.lock().unwrap();
        let new_peer = || Self {
            peers: Arc::new(StdMutex::new(HashMap::new())),
            endpoint: Some(entry.url.clone()),
            name: entry.name.clone(),
            client: self.client.clone(),
            playback: Arc::new(Mutex::new(None)),
        };
        let peer = peers.entry(entry.id.clone()).or_insert_with(new_peer);
        if peer.endpoint.as_deref() != Some(entry.url.as_str()) {
            *peer = new_peer();
        }
        peer.name = entry.name.clone();
        Ok(peer.clone())
    }
}

pub(crate) async fn client_status(
    State(app): State<AppState>,
    Extension(bridge): Extension<MediaBridge>,
    Query(selection): Query<Selection>,
) -> ApiResult<Json<Value>> {
    status(Extension(bridge.select(&app, selection)?)).await
}
pub(crate) async fn client_play(
    State(app): State<AppState>,
    Extension(auth): Extension<Auth>,
    Extension(bridge): Extension<MediaBridge>,
    Query(selection): Query<Selection>,
    body: Json<Play>,
) -> ApiResult<Json<Value>> {
    let selected = bridge.select(&app, selection)?;
    play(State(app), Extension(auth), Extension(selected), body).await
}
pub(crate) async fn client_command(
    State(app): State<AppState>,
    Extension(bridge): Extension<MediaBridge>,
    Query(selection): Query<Selection>,
    body: Json<Command>,
) -> ApiResult<Json<Value>> {
    command(Extension(bridge.select(&app, selection)?), body).await
}

#[cfg(test)]
mod client_tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::{header, Request},
        Router,
    };
    use tower::ServiceExt;

    fn app(cfg: Config) -> AppState {
        let conn = crate::db::open(&cfg.db_path()).unwrap();
        AppState::new(Arc::new(StdMutex::new(conn)), cfg)
    }
    fn input(name: &str, url: &str) -> ClientInput {
        ClientInput {
            name: name.into(),
            url: url.into(),
        }
    }
    fn selection(id: &str) -> Selection {
        Selection {
            client_id: Some(id.into()),
        }
    }

    #[tokio::test]
    async fn mediabridge_clients_persist_validate_and_isolate() {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = Config::for_paths(root.path().join("data"), root.path().join("music"));
        cfg.mediabridge_url = Some("http://environment.example".into());
        let state = app(cfg.clone());
        let first = store_client(&state, None, input("One", "http://one.example")).unwrap();
        let second = store_client(&state, None, input("Two", "http://two.example")).unwrap();
        assert_eq!(entries(&state).unwrap().len(), 3);
        assert!(store_client(&state, None, input("Duplicate", "http://one.example:80/")).is_err());
        assert!(store_client(
            &state,
            None,
            input("Duplicate env", "http://environment.example/")
        )
        .is_err());
        for url in [
            "192.168.1.2",
            "ftp://receiver",
            "http://user:secret@receiver",
            "http://receiver/status",
            "http://receiver/?token=secret",
            "http://receiver/#fragment",
        ] {
            assert!(store_client(&state, None, input("Invalid", url)).is_err());
        }
        assert!(store_client(
            &state,
            Some("environment"),
            input("Env", "http://new.example")
        )
        .is_err());
        let bridge = MediaBridge::new(&cfg);
        let one = bridge.select(&state, selection(&first.id)).unwrap();
        let two = bridge.select(&state, selection(&second.id)).unwrap();
        assert!(!Arc::ptr_eq(&one.playback, &two.playback));
        assert!(Arc::ptr_eq(
            &one.playback,
            &bridge
                .select(&state, selection(&first.id))
                .unwrap()
                .playback
        ));
        let held = one.lock().await.unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(100), two.lock())
            .await
            .is_ok());
        drop(held);
        assert_eq!(
            bridge
                .select(&state, Selection::default())
                .unwrap()
                .endpoint,
            cfg.mediabridge_url
        );
        assert!(bridge.select(&state, selection("missing")).is_err());
        drop(state);
        let state = app(cfg);
        assert_eq!(entries(&state).unwrap()[0].id, first.id);
        let renamed = store_client(
            &state,
            Some(&first.id),
            input("Renamed", "https://new.example"),
        )
        .unwrap();
        assert_eq!(renamed.id, first.id);
        assert_eq!(
            bridge.select(&state, selection(&first.id)).unwrap().name,
            "Renamed"
        );
        delete_client(
            State(state.clone()),
            Path(first.id.clone()),
            Extension(bridge.clone()),
        )
        .await
        .unwrap();
        assert!(bridge.select(&state, selection(&first.id)).is_err());
        drop(state);
        let state = app(Config::for_paths(
            root.path().join("data"),
            root.path().join("music"),
        ));
        assert_eq!(entries(&state).unwrap().len(), 1);
        assert_eq!(entries(&state).unwrap()[0].id, second.id);
    }

    #[tokio::test]
    async fn mediabridge_failed_peer_does_not_block_healthy_peer() {
        let receiver = Router::new().route(
            "/status",
            axum::routing::get(|| async {
                Json(json!({"playback_epoch": 1, "playback_state": "idle"}))
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, receiver).await.unwrap() });
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let failed_origin = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        let root = tempfile::tempdir().unwrap();
        let state = app(Config::for_paths(
            root.path().join("data"),
            root.path().join("music"),
        ));
        let bridge = MediaBridge::new(&state.cfg);
        let healthy = store_client(&state, None, input("Healthy", &origin)).unwrap();
        let failed = store_client(&state, None, input("Failed", &failed_origin)).unwrap();
        let healthy = bridge.select(&state, selection(&healthy.id)).unwrap();
        let failed = bridge.select(&state, selection(&failed.id)).unwrap();
        let (good, bad) = tokio::join!(status(Extension(healthy)), status(Extension(failed)));
        assert_eq!(good.unwrap().0["available"], true);
        let bad = bad.unwrap().0;
        assert_eq!(bad["available"], false);
        assert!(bad["error"].as_str().unwrap().contains("Docker"));
        assert!(!bad.to_string().contains("castToken"));
        let unconfigured = status(Extension(bridge)).await.unwrap().0;
        assert_eq!(unconfigured["configured"], false);
        assert!(unconfigured["error"].is_null());
        server.abort();
    }

    #[tokio::test]
    async fn mediabridge_clients_require_session_and_csrf() {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = Config::for_paths(root.path().join("data"), root.path().join("music"));
        cfg.auth_setup_code = Some("test-code".into());
        let state = app(cfg);
        let router = crate::api::router(state);
        let setup = Request::builder()
            .method("POST")
            .uri("/api/auth/setup")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"setupCode":"test-code","username":"admin","password":"test-password"}"#,
            ))
            .unwrap();
        let response = router.clone().oneshot(setup).await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let cookie = response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        for (method, path) in [
            ("GET", "/api/mediabridge/clients"),
            ("POST", "/api/mediabridge/clients"),
            ("PUT", "/api/mediabridge/clients/id"),
            ("DELETE", "/api/mediabridge/clients/id"),
            ("GET", "/api/mediabridge/status?clientId=id"),
            ("POST", "/api/mediabridge/play?clientId=id"),
            ("POST", "/api/mediabridge/command?clientId=id"),
        ] {
            let req = Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())
                .unwrap();
            assert_eq!(
                router.clone().oneshot(req).await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
            if method != "GET" {
                let req = Request::builder()
                    .method(method)
                    .uri(path)
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap();
                assert_eq!(
                    router.clone().oneshot(req).await.unwrap().status(),
                    StatusCode::FORBIDDEN
                );
            }
        }
        let req = Request::builder()
            .method("POST")
            .uri("/api/mediabridge/clients")
            .header(header::COOKIE, &cookie)
            .header("x-hitori-csrf", "1")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"name":"Living room","url":"http://receiver.example"}"#,
            ))
            .unwrap();
        let response = router.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let created: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(created["source"], "settings");
        let req = Request::builder()
            .uri("/api/mediabridge/clients")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap();
        let response = router.oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let listed: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(listed["clients"][0], created);
    }
    #[tokio::test]
    async fn mediabridge_diagnostics_are_actionable_and_redacted() {
        let mut cfg = Config::for_paths("data".into(), "music".into());
        cfg.mediabridge_url = Some("192.168.1.2".into());
        let bad = status(Extension(MediaBridge::new(&cfg))).await.unwrap().0;
        assert_eq!(bad["configured"], true);
        assert!(bad["error"]
            .as_str()
            .unwrap()
            .contains("http://192.168.1.50:8765"));
        let receiver = Router::new()
            .route("/status", axum::routing::get(|| async {
                Json(json!({"playback_epoch": 1, "playback_state": "unknown", "current": "http://host/?castToken=secret"}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        cfg.mediabridge_url = Some(format!("http://{}", listener.local_addr().unwrap()));
        let server = tokio::spawn(async move { axum::serve(listener, receiver).await.unwrap() });
        let bridge = MediaBridge::new(&cfg);
        let bad = status(Extension(bridge.clone())).await.unwrap().0;
        assert_eq!(bad["available"], false);
        assert!(bad["error"]
            .as_str()
            .unwrap()
            .contains("Incompatible MediaBridge /status"));
        assert!(!bad.to_string().contains("secret"));
        let error = bridge
            .request(Method::GET, "/missing", None)
            .await
            .err()
            .unwrap();
        assert!(error.message.contains("HTTP 404 for /missing"));
        assert!(!error.message.contains("secret"));
        server.abort();
    }
    #[test]
    fn mediabridge_selection_holds_db_while_waiting_for_peers() {
        let root = tempfile::tempdir().unwrap();
        let state = app(Config::for_paths(
            root.path().join("data"),
            root.path().join("music"),
        ));
        let entry = store_client(&state, None, input("One", "http://one.example")).unwrap();
        let bridge = MediaBridge::new(&state.cfg);
        let peers = bridge.peers.lock().unwrap();
        let worker = {
            let state = state.clone();
            let bridge = bridge.clone();
            std::thread::spawn(move || bridge.select(&state, selection(&entry.id)).unwrap())
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut db_held = false;
        while Instant::now() < deadline {
            if state.db.try_lock().is_err() {
                db_held = true;
                break;
            }
            std::thread::yield_now();
        }
        // Release even if the assertion fails, so the worker cannot remain blocked.
        drop(peers);
        let selected = worker.join().unwrap();
        assert!(
            db_held,
            "selection must retain DB lock while waiting for peers"
        );
        assert_eq!(selected.endpoint.as_deref(), Some("http://one.example/"));
    }

    #[tokio::test]
    async fn mediabridge_environment_listing_redacts_invalid_urls() {
        for raw in [
            "http://admin:password@receiver:8765/?token=secret#fragment",
            "http://receiver:8765/?token=secret",
            "http://receiver:8765/#secret",
            "http://admin:password@invalid host/?token=secret",
            "receiver?token=secret#fragment",
        ] {
            let root = tempfile::tempdir().unwrap();
            let mut cfg = Config::for_paths(root.path().join("data"), root.path().join("music"));
            cfg.mediabridge_url = Some(raw.into());
            let state = app(cfg);
            let listing = clients(State(state.clone())).await.unwrap().0;
            assert_eq!(listing["clients"][0]["url"], "[invalid MediaBridge origin]");
            let text = listing.to_string();
            for secret in ["password", "token", "secret", "fragment"] {
                assert!(!text.contains(secret));
            }
            let bridge = MediaBridge::new(&state.cfg);
            let selected = bridge.select(&state, selection("environment")).unwrap();
            assert_eq!(selected.endpoint.as_deref(), Some(raw));
            let diagnostic = status(Extension(selected)).await.unwrap().0;
            assert_eq!(diagnostic["available"], false);
            assert!(diagnostic["error"]
                .as_str()
                .unwrap()
                .contains("http://192.168.1.50:8765"));
        }
        assert_eq!(display_environment_url("192.168.1.50"), "192.168.1.50");
        assert_eq!(
            display_environment_url("http://receiver:9999"),
            "http://receiver:9999/"
        );
    }
}
