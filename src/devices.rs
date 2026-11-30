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
use rusqlite::{params, Connection};
use serde_json::{json, Value};

pub const ONLINE_WINDOW_SECS: i64 = 30;
pub const COMMANDS: &[&str] = &["play", "pause", "next", "previous", "seek", "volume", "stop", "load", "queue"];

fn device_json(conn: &Connection, id: &str, now: i64) -> ApiResult<Value> {
    conn.query_row(
        "SELECT id, name, kind, capabilities, state, registered_at, last_seen FROM devices WHERE id=?1",
        [id],
        |r| {
            let caps: String = r.get(3)?;
            let state: String = r.get(4)?;
            let last: i64 = r.get(6)?;
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "name": r.get::<_, String>(1)?,
                "kind": r.get::<_, String>(2)?,
                "capabilities": serde_json::from_str::<Value>(&caps).unwrap_or(json!([])),
                "state": serde_json::from_str::<Value>(&state).unwrap_or(json!({})),
                "registeredAt": r.get::<_, i64>(5)?,
                "lastSeen": last,
                "online": now - last <= ONLINE_WINDOW_SECS,
            }))
        },
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Device not found"),
        o => o.into(),
    })
}

pub async fn list(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let ids: Vec<String> = conn
        .prepare("SELECT id FROM devices ORDER BY last_seen DESC")?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let now = now_secs();
    let devices = ids.iter().map(|id| device_json(&conn, id, now)).collect::<ApiResult<Vec<_>>>()?;
    Ok(Json(json!({ "devices": devices, "onlineWindowSecs": ONLINE_WINDOW_SECS })))
}

pub async fn register(State(app): State<AppState>, Json(b): Json<Value>) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = b
        .get("name")
        .and_then(|n| n.as_str())
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.chars().count() <= 100)
        .ok_or_else(|| ApiError::bad_request("name is required (1-100 characters)"))?;
    let kind = b.get("kind").and_then(|k| k.as_str()).unwrap_or("companion");
    if kind.len() > 32 || kind.is_empty() {
        return Err(ApiError::bad_request("kind must be 1-32 characters"));
    }
    let caps = b.get("capabilities").cloned().unwrap_or(json!([]));
    if !caps.is_array() {
        return Err(ApiError::bad_request("capabilities must be an array"));
    }
    let id = match b.get("id").and_then(|i| i.as_str()) {
        Some(i) if !i.is_empty() && i.len() <= 64 && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') => {
            i.to_string()
        }
        Some(_) => return Err(ApiError::bad_request("id must be 1-64 chars of [A-Za-z0-9_-]")),
        None => uuid::Uuid::new_v4().to_string(),
    };
    let now = now_secs();
    let conn = app.db.lock().unwrap();
    conn.execute(
        "INSERT INTO devices(id, name, kind, capabilities, state, registered_at, last_seen)
         VALUES (?1,?2,?3,?4,'{}',?5,?5)
         ON CONFLICT(id) DO UPDATE SET name=excluded.name, kind=excluded.kind,
            capabilities=excluded.capabilities, last_seen=excluded.last_seen",
        params![id, name, kind, caps.to_string(), now],
    )?;
    let mut v = device_json(&conn, &id, now)?;
    v["heartbeatIntervalSecs"] = json!(5);
    Ok((StatusCode::CREATED, Json(v)))
}

pub async fn heartbeat(
    State(app): State<AppState>,
    Path(id): Path<String>,
    body: Option<Json<Value>>,
) -> ApiResult<Json<Value>> {
    let now = now_secs();
    let mut conn = app.db.lock().unwrap();
    let tx = conn.transaction()?;
    let n = tx.execute("UPDATE devices SET last_seen=?1 WHERE id=?2", params![now, id])?;
    if n == 0 {
        return Err(ApiError::not_found("Device not registered"));
    }
    if let Some(Json(b)) = body {
        if let Some(state) = b.get("state") {
            if !state.is_object() {
                return Err(ApiError::bad_request("state must be an object"));
            }
            tx.execute("UPDATE devices SET state=?1 WHERE id=?2", params![state.to_string(), id])?;
        }
    }
    let cmds: Vec<(i64, Value)> = tx
        .prepare("SELECT id, command FROM device_commands WHERE device_id=?1 ORDER BY id")?
        .query_map([&id], |r| {
            let raw: String = r.get(1)?;
            Ok((r.get(0)?, serde_json::from_str(&raw).unwrap_or(Value::Null)))
        })?
        .collect::<Result<_, _>>()?;
    tx.execute("DELETE FROM device_commands WHERE device_id=?1", [&id])?;
    tx.commit()?;
    let commands: Vec<Value> = cmds
        .into_iter()
        .map(|(cid, mut c)| {
            c["id"] = json!(cid);
            c
        })
        .collect();
    Ok(Json(json!({ "ok": true, "serverTime": now, "commands": commands })))
}

pub async fn command(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let ty = b
        .get("type")
        .and_then(|t| t.as_str())
        .filter(|t| COMMANDS.contains(t))
        .ok_or_else(|| ApiError::bad_request(format!("type must be one of: {}", COMMANDS.join(", "))))?;
    let mut cmd = json!({ "type": ty, "issuedAt": now_secs() });
    for key in ["value", "trackId", "trackIds", "position"] {
        if let Some(v) = b.get(key) {
            cmd[key] = v.clone();
        }
    }
    let conn = app.db.lock().unwrap();
    // Keep the queue bounded.
    conn.query_row("SELECT id FROM devices WHERE id=?1", [&id], |r| r.get::<_, String>(0))
        .map_err(|_| ApiError::not_found("Device not found"))?;
    let pending: i64 = conn.query_row("SELECT COUNT(*) FROM device_commands WHERE device_id=?1", [&id], |r| r.get(0))?;
    if pending >= 100 {
        return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "Device command queue is full"));
    }
    conn.execute(
        "INSERT INTO device_commands(device_id, command, created_at) VALUES (?1,?2,?3)",
        params![id, cmd.to_string(), now_secs()],
    )?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "queued": true, "commandId": conn.last_insert_rowid() }))))
}
