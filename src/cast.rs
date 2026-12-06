use crate::{
    config::Config,
    db::{get_setting, set_setting},
    error::{ApiError, ApiResult},
    state::AppState,
    stream::{browser_native, mime_for},
};
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap},
    Json,
};
use serde_json::{json, Value};
use std::{collections::HashMap, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

struct Proc {
    _child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

/// Long-lived Python (PyChromecast) bridge speaking line-delimited JSON.
#[derive(Default)]
pub struct Bridge {
    inner: tokio::sync::Mutex<Option<Proc>>,
}

impl Bridge {
    pub async fn request(&self, cfg: &Config, req: Value, timeout_secs: u64) -> ApiResult<Value> {
        self.request_inner(cfg, req, timeout_secs, true)
            .await?
            .ok_or_else(|| ApiError::internal("Chromecast bridge request was not sent"))
    }

    /// Send a request only if the long-lived bridge process is already running. Never spawns a
    /// new bridge process (used by disconnect so a restarted server doesn't reconnect).
    pub async fn request_if_active(
        &self,
        cfg: &Config,
        req: Value,
        timeout_secs: u64,
    ) -> ApiResult<Option<Value>> {
        self.request_inner(cfg, req, timeout_secs, false).await
    }

    async fn request_inner(
        &self,
        cfg: &Config,
        req: Value,
        timeout_secs: u64,
        spawn_if_missing: bool,
    ) -> ApiResult<Option<Value>> {
        let mut guard = self.inner.lock().await;
        if guard.is_none() {
            if !spawn_if_missing {
                return Ok(None);
            }
            let mut child = Command::new(&cfg.cast_python)
                .arg(&cfg.cast_script)
                .env("HITORI_CAST_HOSTS", &cfg.cast_hosts)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| ApiError::unavailable("Chromecast bridge is not available in this environment"))?;
            let stdin = child.stdin.take().ok_or_else(|| ApiError::internal("bridge stdin"))?;
            let stdout = BufReader::new(child.stdout.take().ok_or_else(|| ApiError::internal("bridge stdout"))?);
            *guard = Some(Proc { _child: child, stdin, stdout });
        }
        let proc = guard.as_mut().unwrap();
        let mut line = req.to_string();
        line.push('\n');
        let io = async {
            proc.stdin.write_all(line.as_bytes()).await?;
            proc.stdin.flush().await?;
            let mut out = String::new();
            let n = proc.stdout.read_line(&mut out).await?;
            if n == 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "bridge exited"));
            }
            Ok(out)
        };
        let result = tokio::time::timeout(Duration::from_secs(timeout_secs), io).await;
        let out = match result {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => {
                *guard = None;
                return Err(ApiError::new(axum::http::StatusCode::BAD_GATEWAY, format!("Chromecast bridge failed: {e}")));
            }
            Err(_) => {
                *guard = None; // kill the stuck process; next request respawns
                return Err(ApiError::new(axum::http::StatusCode::GATEWAY_TIMEOUT, "Chromecast bridge timed out"));
            }
        };
        let v: Value = serde_json::from_str(out.trim())
            .map_err(|_| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, "Chromecast bridge sent invalid output"))?;
        if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
            return Err(ApiError::new(axum::http::StatusCode::BAD_GATEWAY, e.to_string()));
        }
        Ok(Some(v))
    }
}

/// HITORI_PUBLIC_URL -> appearance.publicBaseUrl -> request Host header.
pub fn resolve_base_url(app: &AppState, headers: &HeaderMap) -> ApiResult<String> {
    if let Some(u) = &app.cfg.public_url {
        return Ok(u.trim_end_matches('/').to_string());
    }
    {
        let conn = app.db.lock().unwrap();
        let ap = crate::appearance::load_appearance(&conn);
        if let Some(u) = ap.get("publicBaseUrl").and_then(|u| u.as_str()).filter(|u| !u.is_empty()) {
            return Ok(u.trim_end_matches('/').to_string());
        }
    }
    base_from_headers(headers)
}

pub fn base_from_headers(headers: &HeaderMap) -> ApiResult<String> {
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| ApiError::bad_request("Cannot determine a public URL; set HITORI_PUBLIC_URL"))?;
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|h| h.to_str().ok())
        .filter(|p| *p == "http" || *p == "https")
        .unwrap_or("http");
    Ok(format!("{proto}://{host}"))
}

fn paired(app: &AppState) -> Vec<Value> {
    let conn = app.db.lock().unwrap();
    get_setting(&conn, "castPaired")
        .and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok())
        .unwrap_or_default()
}

fn save_paired(app: &AppState, list: &[Value]) -> ApiResult<()> {
    let conn = app.db.lock().unwrap();
    set_setting(&conn, "castPaired", &Value::Array(list.to_vec()).to_string())?;
    Ok(())
}

fn receiver_id(b: &Value) -> ApiResult<String> {
    let id = b
        .get("receiver")
        .and_then(|r| r.as_str())
        .ok_or_else(|| ApiError::bad_request("receiver (Chromecast UUID) is required"))?;
    uuid::Uuid::parse_str(id).map_err(|_| ApiError::bad_request("receiver must be a UUID"))?;
    Ok(id.to_string())
}

pub async fn discover(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    match app.cast.request(&app.cfg, json!({ "command": "discover" }), 20).await {
        Ok(v) => Ok(Json(json!({
            "available": true,
            "receivers": v.get("receivers").cloned().unwrap_or(json!([])),
            "paired": paired(&app),
        }))),
        Err(e) if e.status == axum::http::StatusCode::SERVICE_UNAVAILABLE => Ok(Json(json!({
            "available": false,
            "receivers": [],
            "paired": paired(&app),
            "error": e.message,
        }))),
        Err(e) => Err(e),
    }
}

pub async fn pair(State(app): State<AppState>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let id = receiver_id(&b)?;
    let v = app.cast.request(&app.cfg, json!({ "command": "pair", "receiver": id }), 30).await?;
    let name = v.get("name").and_then(|n| n.as_str()).unwrap_or("Chromecast").to_string();
    let mut list = paired(&app);
    list.retain(|p| p["id"] != id);
    list.push(json!({ "id": id, "name": name }));
    save_paired(&app, &list)?;
    Ok(Json(json!({ "ready": true, "id": id, "name": name, "paired": list })))
}

pub async fn unpair(State(app): State<AppState>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let id = receiver_id(&b)?;
    let res = app.cast.request(&app.cfg, json!({ "command": "unpair", "receiver": id }), 20).await;
    // Always forget the pairing locally, even if the device is unreachable.
    let mut list = paired(&app);
    list.retain(|p| p["id"] != id);
    save_paired(&app, &list)?;
    match res {
        Ok(_) => Ok(Json(json!({ "disconnected": true, "paired": list }))),
        Err(e) if e.status == axum::http::StatusCode::BAD_GATEWAY => {
            Ok(Json(json!({ "disconnected": false, "warning": e.message, "paired": list })))
        }
        Err(e) => Err(e),
    }
}

pub fn parse_track_id(content_id: &str) -> Option<i64> {
    let path = content_id.split('?').next()?;
    let rest = path.split("/api/tracks/").nth(1)?;
    rest.split('/').next()?.parse().ok()
}

pub async fn status(
    State(app): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let list = paired(&app);
    let Some(id) = q.get("receiver") else {
        return Ok(Json(json!({ "paired": list })));
    };
    receiver_id(&json!({ "receiver": id }))?;
    let mut v = app.cast.request(&app.cfg, json!({ "command": "status", "receiver": id }), 20).await?;
    let track_id = v.get("content_id").and_then(|c| c.as_str()).and_then(parse_track_id);
    v["trackId"] = json!(track_id);
    v["paired"] = json!(list);
    Ok(Json(v))
}

fn signed_media(
    app: &AppState,
    auth: &crate::auth::Auth,
    headers: &HeaderMap,
    body: &Value,
) -> ApiResult<Value> {
    let track_id = body
        .get("trackId")
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .ok_or_else(|| ApiError::bad_request("Positive trackId is required"))?;
    let base = resolve_base_url(app, headers)?;
    let track = {
        let conn = app.db.lock().unwrap();
        crate::models::get_track(&conn, track_id)?
    };
    let format = track["format"].as_str().unwrap_or("");
    let transcode = !browser_native(format);
    let path = format!("/api/tracks/{track_id}/stream");
    let token = auth.cast_token(&path);
    let mut url = format!("{base}{path}?castToken={token}");
    if transcode {
        url.push_str("&transcode=mp3");
    }
    let content_type = if transcode {
        "audio/mpeg"
    } else {
        mime_for(format).split(';').next().unwrap_or("audio/mpeg")
    };
    let artwork_url = track["artworkUrl"].as_str().map(|path| {
        let token = auth.cast_token(path);
        format!("{base}{path}?castToken={token}")
    });
    Ok(json!({
        "trackId": track_id,
        "url": url,
        "contentType": content_type,
        "artworkUrl": artwork_url,
        "title": track["title"].as_str().unwrap_or(""),
        "artist": track["artist"].as_str().unwrap_or(""),
        "album": track["album"].as_str().unwrap_or(""),
        "durationSecs": if transcode { Value::Null } else { track["durationSecs"].clone() }
    }))
}

/// Prepare one receiver-readable stream without discovering or contacting a receiver.
pub(crate) async fn media(
    State(app): State<AppState>,
    axum::Extension(auth): axum::Extension<crate::auth::Auth>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    let media = signed_media(&app, &auth, &headers, &body)?;
    Ok(([(header::CACHE_CONTROL, "private, no-store")], Json(media)))
}

pub(crate) async fn play(
    State(app): State<AppState>,
    axum::Extension(auth): axum::Extension<crate::auth::Auth>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let id = receiver_id(&body)?;
    let media = signed_media(&app, &auth, &headers, &body)?;
    let req = json!({
        "command": "play", "receiver": id, "url": media["url"],
        "content_type": media["contentType"], "title": media["title"],
        "artist": media["artist"], "album": media["album"],
        "thumb": media["artworkUrl"], "duration": media["durationSecs"],
        "position": body.get("position").and_then(Value::as_f64).unwrap_or(0.0),
        "paused": body.get("paused").and_then(Value::as_bool).unwrap_or(false),
    });
    app.cast.request(&app.cfg, req, 30).await?;
    Ok(Json(json!({
        "accepted": true,
        "trackId": media["trackId"],
        "url": media["url"],
        "contentType": media["contentType"],
    })))
}


pub async fn command(State(app): State<AppState>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let id = receiver_id(&b)?;
    let cmd = b
        .get("command")
        .and_then(|c| c.as_str())
        .filter(|c| ["play", "pause", "seek", "volume", "stop", "disconnect"].contains(c))
        .ok_or_else(|| {
            ApiError::bad_request(
                "command must be one of play, pause, seek, volume, stop, disconnect",
            )
        })?;
    if cmd == "disconnect" {
        // Never spawn a new bridge just to disconnect; that would reconnect after a restart.
        let req = json!({ "command": "disconnect", "receiver": id });
        let response = match app.cast.request_if_active(&app.cfg, req, 20).await {
            Ok(Some(v)) => {
                let was_connected = v
                    .get("was_connected")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                json!({
                    "disconnected": true,
                    "receiver": id,
                    "wasConnected": was_connected,
                    "paired": paired(&app),
                })
            }
            Ok(None) => json!({
                "disconnected": true,
                "receiver": id,
                "wasConnected": false,
                "paired": paired(&app),
                "warning": "Chromecast bridge is not running; no active connection to close",
            }),
            Err(e)
                if e.status == axum::http::StatusCode::BAD_GATEWAY
                    || e.status == axum::http::StatusCode::GATEWAY_TIMEOUT =>
            {
                json!({
                    "disconnected": true,
                    "receiver": id,
                    "wasConnected": true,
                    "paired": paired(&app),
                    "warning": e.message,
                })
            }
            Err(e) => return Err(e),
        };
        return Ok(Json(response));
    }

    let value = b.get("value").cloned().unwrap_or(Value::Null);
    if ["seek", "volume"].contains(&cmd) && !value.is_number() {
        return Err(ApiError::bad_request("value (number) is required for seek and volume"));
    }
    let v = app
        .cast
        .request(&app.cfg, json!({ "command": cmd, "receiver": id, "value": value }), 20)
        .await?;
    Ok(Json(v))
}
