use crate::{
    appearance,
    db,
    downloads::CreateDownloadBody,
    error::{ApiError, ApiResult},
    state::AppState,
    stream,
};
use axum::{
    body::{Body, HttpBody},
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::Next,
    response::Response,
    Extension, Json,
};
use ring::{digest, rand::{SecureRandom, SystemRandom}};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use tokio::{io::AsyncWriteExt, sync::watch};
use tokio_util::io::ReaderStream;
use uuid::Uuid;

const ROOM_TTL: Duration = Duration::from_secs(24 * 3600);
const INVITE_TTL: Duration = Duration::from_secs(3600);
const MAX_ROOMS: usize = 32;
const MAX_GUESTS: usize = 64;
const MAX_QUEUE: usize = 1000;
const MAX_REQUESTS: usize = 100;
const MAX_REQUEST_HISTORY: usize = 200;
const MAX_SEARCH_RESULTS: usize = 25;
const MAX_COMMANDS: usize = 32;
const COMMAND_TTL_MS: i64 = 30_000;
const GUEST_SEARCH_WINDOW_MS: i64 = 60_000;
const MAX_GUEST_SEARCHES: u32 = 30;
const DOWNLOAD_WINDOW_MS: i64 = 3_600_000;
const MAX_GUEST_DOWNLOADS_PER_HOUR: u32 = 20;
const MAX_ACTIVE_GUEST_DOWNLOADS: usize = 3;

#[derive(Clone, Default)]
pub(crate) struct Listening(Arc<Mutex<HashMap<Uuid, Room>>>);

struct Lease {
    deadline: Instant,
    expires_at: i64,
}

impl Lease {
    fn new(ttl: Duration) -> Self {
        Self {
            deadline: Instant::now() + ttl,
            expires_at: now_ms() + ttl.as_millis() as i64,
        }
    }

    fn active(&self) -> bool {
        Instant::now() < self.deadline
    }
}

struct Invite {
    code: String,
    hash: [u8; 32],
    lease: Lease,
}

struct Room {
    lease: Lease,
    saved_room_id: Option<String>,
    name: String,
    background_artwork_id: Option<i64>,
    invite: Option<Invite>,
    guests: HashMap<[u8; 32], Guest>,
    requests: Vec<TrackRequest>,
    request_history: VecDeque<Decision>,
    commands: VecDeque<Command>,
    next_command_id: i64,
    downloads: Vec<GuestDownload>,
    state: Playback,
}

impl Room {
    fn rotate_invite(&mut self) -> (String, i64) {
        self.issue_invite(true)
    }

    /// Issue a fresh invite. Reopen keeps existing guests/playback unless explicitly revoked.
    fn issue_invite(&mut self, revoke_guests: bool) -> (String, i64) {
        if revoke_guests {
            self.revoke_guests();
        }
        let code = secret();
        let mut lease = Lease::new(INVITE_TTL);
        lease.deadline = lease.deadline.min(self.lease.deadline);
        lease.expires_at = lease.expires_at.min(self.lease.expires_at);
        let expires_at = lease.expires_at;
        self.invite = Some(Invite { code: code.clone(), hash: hash(&code), lease });
        (code, expires_at)
    }

    fn revoke_guests(&mut self) {
        self.guests.clear();
        self.requests.clear();
        self.request_history.clear();
        self.commands.clear();
        self.downloads.clear();
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Guest {
    guest_id: String,
    display_name: String,
    joined_at: i64,
    last_seen_at: i64,
    #[serde(default)]
    trusted: bool,
    #[serde(skip)]
    search_window_start: i64,
    #[serde(skip)]
    search_count: u32,
    #[serde(skip)]
    download_window_start: i64,
    #[serde(skip)]
    download_count: u32,
    #[serde(skip)]
    lifetime: watch::Sender<()>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Command {
    id: i64,
    guest_id: String,
    display_name: String,
    action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    track_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    position_secs: Option<f64>,
    created_at: i64,
}

fn prune_commands(commands: &mut VecDeque<Command>, now: i64) {
    commands.retain(|command| now.saturating_sub(command.created_at) <= COMMAND_TTL_MS);
}

struct GuestDownload {
    job_id: String,
    guest_id: String,
    pending: bool,
}

struct TrackRequest {
    request_id: String,
    track: QueueTrack,
    submitters: Vec<Submission>,
}

impl TrackRequest {
    fn view<'a>(&'a self, submitter: &'a Submission) -> RequestView<'a> {
        RequestView { request_id: &self.request_id, track: &self.track, submitter }
    }

    fn submission(&self, guest_id: &str) -> Option<&Submission> {
        self.submitters.iter().find(|submitter| submitter.guest_id == guest_id)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Submission {
    guest_id: String,
    display_name: String,
    requested_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RequestView<'a> {
    request_id: &'a str,
    #[serde(flatten)]
    track: &'a QueueTrack,
    #[serde(flatten)]
    submitter: &'a Submission,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum RequestStatus {
    Pending,
    Approved,
    Dismissed,
}

struct Decision {
    request: TrackRequest,
    status: RequestStatus,
    decided_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GuestRequestView<'a> {
    #[serde(flatten)]
    request: RequestView<'a>,
    status: RequestStatus,
    decided_at: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Playback {
    queue: Vec<QueueTrack>,
    track_id: Option<i64>,
    queue_index: Option<usize>,
    position_secs: f64,
    playing: bool,
    updated_at: i64,
    revision: u64,
}

impl Playback {
    fn snapshot(&self) -> Value {
        self.snapshot_at(now_ms())
    }

    fn snapshot_at(&self, server_time: i64) -> Value {
        const HOST_TIMEOUT_MS: i64 = 15_000;
        let mut value = json!(self);
        value["serverTime"] = json!(server_time);
        if self.playing && server_time.saturating_sub(self.updated_at) > HOST_TIMEOUT_MS {
            let mut position = self.position_secs + HOST_TIMEOUT_MS as f64 / 1000.0;
            if let Some(duration) = self.queue_index
                .and_then(|index| self.queue.get(index))
                .map(|track| track.duration_secs)
                .filter(|duration| duration.is_finite() && *duration >= 0.0)
            {
                position = position.min(duration);
            }
            // Keep the published timestamp and revision so a subsequent publish can resume.
            value["playing"] = json!(false);
            value["positionSecs"] = json!(position);
        }
        value
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct QueueTrack {
    track_id: i64,
    title: String,
    artist: String,
    album: String,
    duration_secs: f64,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn secret() -> String {
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).expect("read operating-system randomness");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(token: &str) -> [u8; 32] {
    digest::digest(&digest::SHA256, token.as_bytes()).as_ref().try_into().unwrap()
}

fn valid_secret(secret: &str) -> bool {
    secret.len() == 64 && secret.bytes().all(|b| b.is_ascii_hexdigit())
}

fn invalid_guest() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "Invalid or expired listening guest token")
}

fn room_missing() -> ApiError {
    ApiError::not_found("Listening room not found")
}

fn host_room(rooms: &HashMap<Uuid, Room>, id: Uuid) -> ApiResult<&Room> {
    rooms.get(&id).filter(|room| room.lease.active()).ok_or_else(room_missing)
}

fn host_room_mut(rooms: &mut HashMap<Uuid, Room>, id: Uuid) -> ApiResult<&mut Room> {
    rooms.get_mut(&id).filter(|room| room.lease.active()).ok_or_else(room_missing)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let (scheme, token) = headers.get(header::AUTHORIZATION)?.to_str().ok()?.split_once(' ')?;
    scheme.eq_ignore_ascii_case("Bearer").then_some(token)
}

pub(crate) async fn uncached(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    response.headers_mut().insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

pub(crate) async fn create(
    Extension(listening): Extension<Listening>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let mut rooms = listening.0.lock().unwrap();
    rooms.retain(|_, room| room.lease.active());
    if rooms.len() >= MAX_ROOMS {
        return Err(ApiError::conflict("Too many listening rooms"));
    }
    let id = Uuid::new_v4();
    let mut room = Room {
        lease: Lease::new(ROOM_TTL),
        saved_room_id: None,
        name: "Listening Room".to_string(),
        background_artwork_id: None,
        invite: None,
        guests: HashMap::new(),
        requests: Vec::new(),
        request_history: VecDeque::new(),
        commands: VecDeque::new(),
        next_command_id: 1,
        downloads: Vec::new(),
        state: Playback {
            queue: Vec::new(),
            track_id: None,
            queue_index: None,
            position_secs: 0.0,
            playing: false,
            updated_at: now_ms(),
            revision: 0,
        },
    };
    let (invite, invite_expires_at) = room.rotate_invite();
    let response = json!({
        "roomId": id.to_string(),
        "inviteCode": invite,
        "inviteExpiresAt": invite_expires_at,
        "expiresAt": room.lease.expires_at,
        "state": room.state.snapshot(),
        "savedRoomId": Value::Null,
        "backgroundArtworkId": Value::Null,
    });
    rooms.insert(id, room);
    Ok((StatusCode::CREATED, Json(response)))
}

pub(crate) async fn close(
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let mut rooms = listening.0.lock().unwrap();
    host_room(&rooms, id)?;
    rooms.remove(&id);
    Ok(StatusCode::NO_CONTENT)
}

// ───────────────────────────── saved rooms ─────────────────────────────

fn saved_room_name(raw: &str) -> ApiResult<String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "Room name must be 1 to 60 characters without control characters",
        ));
    }
    Ok(name.to_string())
}

fn artwork_public_name(
    conn: &rusqlite::Connection,
    artwork_id: Option<i64>,
) -> rusqlite::Result<Option<String>> {
    let Some(artwork_id) = artwork_id else {
        return Ok(None);
    };
    conn.query_row(
        "SELECT sha256 || '.' || ext FROM artworks WHERE id = ?1",
        [artwork_id],
        |row| row.get(0),
    )
    .optional()
}

fn require_artwork(conn: &rusqlite::Connection, artwork_id: i64) -> ApiResult<()> {
    if artwork_public_name(conn, Some(artwork_id))?.is_none() {
        return Err(ApiError::bad_request("Unknown background artwork"));
    }
    Ok(())
}

fn saved_room_view(room: &db::SavedRoom) -> Value {
    json!({
        "id": room.id,
        "name": room.name,
        "backgroundArtworkId": room.background_artwork_id,
        "createdAt": room.created_at * 1000,
        "updatedAt": room.updated_at * 1000,
    })
}

fn room_start_payload(
    room_id: Uuid,
    room: &Room,
    invite_code: &str,
    invite_expires_at: i64,
) -> Value {
    json!({
        "roomId": room_id.to_string(),
        "inviteCode": invite_code,
        "inviteExpiresAt": invite_expires_at,
        "expiresAt": room.lease.expires_at,
        "state": room.state.snapshot(),
        "savedRoomId": room.saved_room_id,
        "backgroundArtworkId": room.background_artwork_id,
    })
}

pub(crate) async fn list_saved_rooms(
    State(app): State<AppState>,
) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let rooms = db::list_saved_rooms(&conn)?;
    Ok(Json(json!({
        "rooms": rooms.iter().map(saved_room_view).collect::<Vec<_>>(),
    })))
}

/// Host artwork picker: only cached artwork referenced by library tracks, newest first.
pub(crate) async fn list_saved_room_artworks(
    State(app): State<AppState>,
) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let mut stmt = conn.prepare(
        "SELECT a.id, a.mime, a.created_at,
                (SELECT t.title FROM tracks t WHERE t.artwork_id = a.id ORDER BY t.id LIMIT 1),
                (SELECT t.artist FROM tracks t WHERE t.artwork_id = a.id ORDER BY t.id LIMIT 1)
         FROM artworks a
         WHERE EXISTS (SELECT 1 FROM tracks t WHERE t.artwork_id = a.id)
         ORDER BY a.created_at DESC, a.id DESC
         LIMIT 100",
    )?;
    let artworks = stmt
        .query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "mime": row.get::<_, String>(1)?,
                "createdAt": row.get::<_, i64>(2)? * 1000,
                "sampleTitle": row.get::<_, Option<String>>(3)?,
                "sampleArtist": row.get::<_, Option<String>>(4)?,
            }))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(json!({ "artworks": artworks })))
}

pub(crate) async fn host_saved_room_artwork(
    State(app): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Response> {
    let name: String = {
        let conn = app.db.lock().unwrap();
        artwork_public_name(&conn, Some(id))?
            .ok_or_else(|| ApiError::not_found("Artwork not found"))?
    };
    appearance::serve_artwork(State(app), Path(name)).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NewSavedRoom {
    name: String,
    #[serde(default)]
    background_artwork_id: Option<i64>,
}

pub(crate) async fn create_saved_room(
    State(app): State<AppState>,
    Json(body): Json<NewSavedRoom>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let name = saved_room_name(&body.name)?;
    let conn = app.db.lock().unwrap();
    if let Some(artwork_id) = body.background_artwork_id {
        require_artwork(&conn, artwork_id)?;
    }
    let room = db::create_saved_room(&conn, &name, body.background_artwork_id)?;
    let view = saved_room_view(&room);
    Ok((StatusCode::CREATED, Json(view)))
}

pub(crate) async fn update_saved_room(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("Expected a JSON object"))?;
    let conn = app.db.lock().unwrap();
    let current = db::get_saved_room(&conn, &id)?.ok_or_else(|| room_missing())?;
    let name = match obj.get("name") {
        Some(value) => saved_room_name(
            value
                .as_str()
                .ok_or_else(|| ApiError::bad_request("name must be a string"))?,
        )?,
        None => current.name.clone(),
    };
    let background_artwork_id = match obj.get("backgroundArtworkId") {
        None => current.background_artwork_id,
        Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_i64()
                .ok_or_else(|| ApiError::bad_request("backgroundArtworkId must be an integer or null"))?,
        ),
    };
    if let Some(artwork_id) = background_artwork_id {
        require_artwork(&conn, artwork_id)?;
    }
    let updated = db::update_saved_room(&conn, &id, &name, background_artwork_id)?
        .ok_or_else(|| room_missing())?;
    let view = saved_room_view(&updated);
    drop(conn);

    // Keep an already-running room in sync with its saved configuration.
    let mut rooms = listening.0.lock().unwrap();
    for room in rooms.values_mut() {
        if room.saved_room_id.as_deref() == Some(id.as_str()) && room.lease.active() {
            room.name = name.clone();
            room.background_artwork_id = background_artwork_id;
        }
    }
    Ok(Json(view))
}

pub(crate) async fn delete_saved_room(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let conn = app.db.lock().unwrap();
    if !db::delete_saved_room(&conn, &id)? {
        return Err(room_missing());
    }
    // Already-started live rooms are independent of the saved configuration and stay running.
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn start_saved_room(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let saved = {
        let conn = app.db.lock().unwrap();
        db::get_saved_room(&conn, &id)?.ok_or_else(|| room_missing())?
    };

    let mut rooms = listening.0.lock().unwrap();
    rooms.retain(|_, room| room.lease.active());

    // Reuse the active live room for this saved room so concurrent starts are idempotent.
    if let Some((room_id, room)) = rooms
        .iter_mut()
        .find(|(_, room)| room.saved_room_id.as_deref() == Some(id.as_str()))
    {
        let (invite_code, invite_expires_at) = match room
            .invite
            .as_ref()
            .filter(|invite| invite.lease.active())
        {
            Some(invite) => (invite.code.clone(), invite.lease.expires_at),
            None => room.issue_invite(false),
        };
        room.name = saved.name.clone();
        room.background_artwork_id = saved.background_artwork_id;
        let payload = room_start_payload(*room_id, room, &invite_code, invite_expires_at);
        return Ok((StatusCode::OK, Json(payload)));
    }

    if rooms.len() >= MAX_ROOMS {
        return Err(ApiError::conflict("Too many listening rooms"));
    }
    let room_id = Uuid::new_v4();
    let mut room = Room {
        lease: Lease::new(ROOM_TTL),
        saved_room_id: Some(saved.id.clone()),
        name: saved.name.clone(),
        background_artwork_id: saved.background_artwork_id,
        invite: None,
        guests: HashMap::new(),
        requests: Vec::new(),
        request_history: VecDeque::new(),
        commands: VecDeque::new(),
        next_command_id: 1,
        downloads: Vec::new(),
        state: Playback {
            queue: Vec::new(),
            track_id: None,
            queue_index: None,
            position_secs: 0.0,
            playing: false,
            updated_at: now_ms(),
            revision: 0,
        },
    };
    let (invite_code, invite_expires_at) = room.rotate_invite();
    let payload = room_start_payload(room_id, &room, &invite_code, invite_expires_at);
    rooms.insert(room_id, room);
    Ok((StatusCode::CREATED, Json(payload)))
}

pub(crate) async fn rotate_invite(
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let mut rooms = listening.0.lock().unwrap();
    let (invite, expires_at) = host_room_mut(&mut rooms, id)?.rotate_invite();
    Ok(Json(json!({ "inviteCode": invite, "inviteExpiresAt": expires_at })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RevokeQuery {
    #[serde(default)]
    keep_guests: bool,
}

pub(crate) async fn revoke_invite(
    Query(query): Query<RevokeQuery>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let mut rooms = listening.0.lock().unwrap();
    let room = host_room_mut(&mut rooms, id)?;
    room.invite = None;
    if !query.keep_guests {
        room.revoke_guests();
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn host_state(
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let rooms = listening.0.lock().unwrap();
    let room = host_room(&rooms, id)?;
    Ok(Json(json!({
        "state": room.state.snapshot(),
        "backgroundArtworkId": room.background_artwork_id,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Update {
    queue: Vec<i64>,
    approved_request_id: Option<String>,
    track_id: Option<i64>,
    queue_index: Option<usize>,
    position_secs: f64,
    playing: bool,
}

pub(crate) async fn publish(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    Json(update): Json<Update>,
) -> ApiResult<Json<Value>> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    if update.queue.len() > MAX_QUEUE {
        return Err(ApiError::bad_request("Listening queue exceeds 1000 tracks"));
    }
    if !update.position_secs.is_finite() || update.position_secs < 0.0 {
        return Err(ApiError::bad_request("Invalid playback position"));
    }
    let index = match (update.track_id, update.queue_index) {
        (Some(track), Some(index)) if update.queue.get(index) == Some(&track) => Some(index),
        (Some(track), None) => Some(update.queue.iter().position(|id| *id == track)
            .ok_or_else(|| ApiError::bad_request("Current track must be in the room queue"))?),
        (None, None) if !update.playing => None,
        _ => return Err(ApiError::bad_request("Invalid current track or queue index")),
    };

    let mut rooms = listening.0.lock().unwrap();
    let room = host_room_mut(&mut rooms, id)?;
    let approval = if let Some(request_id) = update.approved_request_id.as_deref() {
        if room.request_history.iter().any(|decision| {
            decision.status == RequestStatus::Approved && decision.request.request_id == request_id
        }) {
            return Ok(Json(json!({ "state": room.state.snapshot() })));
        }
        let index = pending_request_index(room, request_id)?;
        if !update.queue.contains(&room.requests[index].track.track_id) {
            return Err(ApiError::bad_request("Approved track must be in the published room queue"));
        }
        Some(index)
    } else {
        None
    };
    // Reuse metadata for unchanged queues. Timeline updates do not hit SQLite.
    let queue = if room.state.queue.iter().map(|track| track.track_id).eq(update.queue.iter().copied()) {
        std::mem::take(&mut room.state.queue)
    } else {
        load_queue(&app, &update.queue)?
    };
    room.state = Playback {
        queue,
        track_id: update.track_id,
        queue_index: index,
        position_secs: update.position_secs,
        playing: update.playing,
        updated_at: now_ms(),
        revision: room.state.revision + 1,
    };
    if let Some(index) = approval {
        record_decision(room, index, RequestStatus::Approved);
    }
    Ok(Json(json!({ "state": room.state.snapshot() })))
}

fn load_queue(app: &AppState, ids: &[i64]) -> ApiResult<Vec<QueueTrack>> {
    let conn = app.db.lock().unwrap();
    let mut stmt = conn.prepare("SELECT title, artist, album, duration_secs FROM tracks WHERE id = ?1")?;
    ids.iter().map(|&id| {
        stmt.query_row([id], |row| {
            Ok(QueueTrack {
                track_id: id,
                title: row.get(0)?,
                artist: row.get(1)?,
                album: row.get(2)?,
                duration_secs: row.get(3)?,
            })
        }).optional()?.ok_or_else(|| ApiError::bad_request("Listening queue contains an unknown track"))
    }).collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Join {
    invite_code: String,
    display_name: String,
}

pub(crate) async fn join(
    Extension(listening): Extension<Listening>,
    Json(body): Json<Join>,
) -> ApiResult<Json<Value>> {
    let invalid = || ApiError::new(StatusCode::UNAUTHORIZED, "Invalid or expired listening invite");
    if !valid_secret(&body.invite_code) {
        return Err(invalid());
    }
    let display_name = body.display_name.trim();
    if display_name.is_empty() || display_name.chars().count() > 40
        || body.display_name.chars().any(char::is_control)
    {
        return Err(ApiError::bad_request("Display name must contain 1 to 40 characters without control characters"));
    }
    let code_hash = hash(&body.invite_code);
    let mut rooms = listening.0.lock().unwrap();
    let (id, room) = rooms.iter_mut().find(|(_, room)| {
        room.lease.active() && room.invite.as_ref().is_some_and(|invite| {
            invite.lease.active() && bool::from(invite.hash.ct_eq(&code_hash))
        })
    }).ok_or_else(invalid)?;
    if room.guests.len() >= MAX_GUESTS {
        return Err(ApiError::conflict("Listening room guest limit reached"));
    }
    let token = secret();
    let guest_id = Uuid::new_v4().to_string();
    let joined_at = now_ms();
    room.guests.insert(hash(&token), Guest {
        guest_id: guest_id.clone(),
        display_name: display_name.to_owned(),
        joined_at,
        last_seen_at: joined_at,
        trusted: false,
        search_window_start: 0,
        search_count: 0,
        download_window_start: 0,
        download_count: 0,
        lifetime: watch::channel(()).0,
    });
    Ok(Json(json!({
        "roomId": id.to_string(),
        "guestToken": token,
        "guestId": guest_id,
        "displayName": display_name,
        "trusted": false,
        "expiresAt": room.lease.expires_at,
        "state": room.state.snapshot(),
        "backgroundArtworkId": room.background_artwork_id,
    })))
}

fn guest_room<'a>(
    rooms: &'a mut HashMap<Uuid, Room>,
    id: &str,
    token: Option<&str>,
) -> ApiResult<(&'a mut Room, [u8; 32])> {
    let id = Uuid::parse_str(id).map_err(|_| invalid_guest())?;
    let token_hash = hash(token.filter(|token| valid_secret(token)).ok_or_else(invalid_guest)?);
    let room = host_room_mut(rooms, id).map_err(|_| invalid_guest())?;
    let guest = room.guests.get_mut(&token_hash).ok_or_else(invalid_guest)?;
    guest.last_seen_at = guest.last_seen_at.max(now_ms());
    Ok((room, token_hash))
}
fn wallpaper_from_appearance(ap: &serde_json::Map<String, Value>) -> Value {
    let raw = ap.get("backgroundUrl").and_then(Value::as_str).unwrap_or("").trim();
    if raw.is_empty() {
        json!({ "kind": "none" })
    } else if raw.starts_with("/uploads/") {
        json!({ "kind": "upload" })
    } else if raw.starts_with("http://") || raw.starts_with("https://") {
        json!({ "kind": "external", "url": raw })
    } else {
        json!({ "kind": "none" })
    }
}

pub(crate) async fn guest_state(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let wallpaper = {
        let conn = app.db.lock().unwrap();
        wallpaper_from_appearance(&appearance::load_appearance(&conn))
    };
    let mut rooms = listening.0.lock().unwrap();
    let (room, token_hash) = guest_room(&mut rooms, &id, bearer(&headers))?;
    let trusted = room.guests[&token_hash].trusted;
    Ok(Json(json!({
        "state": room.state.snapshot(),
        "backgroundArtworkId": room.background_artwork_id,
        "trusted": trusted,
        "wallpaper": wallpaper,
    })))
}

pub(crate) async fn list_guests(
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let rooms = listening.0.lock().unwrap();
    let mut guests: Vec<_> = host_room(&rooms, id)?.guests.values().collect();
    guests.sort_unstable_by(|a, b| (a.joined_at, &a.guest_id).cmp(&(b.joined_at, &b.guest_id)));
    Ok(Json(json!({ "guests": guests })))
}

pub(crate) async fn kick_guest(
    Extension(listening): Extension<Listening>,
    Path((id, guest_id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let mut rooms = listening.0.lock().unwrap();
    let room = host_room_mut(&mut rooms, id)?;
    let token_hash = room.guests.iter().find_map(|(token_hash, guest)| {
        (guest.guest_id == guest_id).then_some(*token_hash)
    }).ok_or_else(|| ApiError::not_found("Listening guest not found"))?;
    room.guests.remove(&token_hash);
    room.commands.retain(|command| command.guest_id != guest_id);
    room.downloads.retain(|download| download.guest_id != guest_id);
    room.requests.retain_mut(|request| {
        request.submitters.retain(|submitter| submitter.guest_id != guest_id);
        !request.submitters.is_empty()
    });
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(crate) struct GuestRole {
    trusted: bool,
}

/// Promote/demote a guest. Demotion drops any pending playback commands from that guest.
pub(crate) async fn set_guest_role(
    Extension(listening): Extension<Listening>,
    Path((id, guest_id)): Path<(String, String)>,
    Json(body): Json<GuestRole>,
) -> ApiResult<Json<Value>> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let mut rooms = listening.0.lock().unwrap();
    let room = host_room_mut(&mut rooms, id)?;
    let (display_name, trusted) = {
        let guest = room
            .guests
            .values_mut()
            .find(|guest| guest.guest_id == guest_id)
            .ok_or_else(|| ApiError::not_found("Listening guest not found"))?;
        guest.trusted = body.trusted;
        (guest.display_name.clone(), guest.trusted)
    };
    if !trusted {
        room.commands.retain(|command| command.guest_id != guest_id);
    }
    Ok(Json(json!({
        "guestId": guest_id,
        "displayName": display_name,
        "trusted": trusted,
    })))
}

#[derive(Deserialize)]
pub(crate) struct SearchQuery {
    #[serde(default)]
    q: String,
}

pub(crate) async fn guest_search(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> ApiResult<Json<Value>> {
    {
        let mut rooms = listening.0.lock().unwrap();
        guest_room(&mut rooms, &id, bearer(&headers))?;
    }
    let term = query.q.trim();
    if term.chars().count() > 100 || term.chars().any(char::is_control) {
        return Err(ApiError::bad_request("Invalid listening search query"));
    }
    let tracks = if term.is_empty() {
        Vec::new()
    } else {
        let conn = app.db.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, title, artist, album, duration_secs FROM tracks
             WHERE instr(lower(title), lower(?1)) > 0
                OR instr(lower(artist), lower(?1)) > 0
                OR instr(lower(album), lower(?1)) > 0
             ORDER BY title COLLATE NOCASE, id LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![term, MAX_SEARCH_RESULTS as i64], read_track)?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut rooms = listening.0.lock().unwrap();
    guest_room(&mut rooms, &id, bearer(&headers))?;
    Ok(Json(json!({ "tracks": tracks })))
}

fn read_track(row: &rusqlite::Row<'_>) -> rusqlite::Result<QueueTrack> {
    Ok(QueueTrack {
        track_id: row.get(0)?,
        title: row.get(1)?,
        artist: row.get(2)?,
        album: row.get(3)?,
        duration_secs: row.get(4)?,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestTrack {
    track_id: i64,
}

pub(crate) async fn request_track(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<RequestTrack>,
) -> ApiResult<Json<Value>> {
    let mut rooms = listening.0.lock().unwrap();
    let (room, token_hash) = guest_room(&mut rooms, &id, bearer(&headers))?;
    let guest = &room.guests[&token_hash];
    let submission = Submission {
        guest_id: guest.guest_id.clone(),
        display_name: guest.display_name.clone(),
        requested_at: now_ms(),
    };
    if let Some(request) = room.requests.iter_mut().find(|request| request.track.track_id == body.track_id) {
        if let Some(existing) = request.submission(&submission.guest_id) {
            return Ok(Json(json!({ "request": request.view(existing) })));
        }
        request.submitters.push(submission);
        return Ok(Json(json!({ "request": request.view(request.submitters.last().unwrap()) })));
    }
    if room.requests.len() >= MAX_REQUESTS {
        return Err(ApiError::conflict("Listening room request limit reached"));
    }
    let track = app.db.lock().unwrap().query_row(
        "SELECT id, title, artist, album, duration_secs FROM tracks WHERE id = ?1",
        [body.track_id],
        read_track,
    ).optional()?.ok_or_else(|| ApiError::not_found("Listening track not found"))?;
    let request = TrackRequest {
        request_id: Uuid::new_v4().to_string(),
        track,
        submitters: vec![submission],
    };
    let response = json!({ "request": request.view(&request.submitters[0]) });
    room.requests.push(request);
    Ok(Json(response))
}

pub(crate) async fn guest_requests(
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let mut rooms = listening.0.lock().unwrap();
    let (room, token_hash) = guest_room(&mut rooms, &id, bearer(&headers))?;
    let guest_id = &room.guests[&token_hash].guest_id;
    let pending = room.requests.iter().filter_map(|request| {
        Some(GuestRequestView {
            request: request.view(request.submission(guest_id)?),
            status: RequestStatus::Pending,
            decided_at: None,
        })
    });
    let decided = room.request_history.iter().rev().filter_map(|decision| {
        Some(GuestRequestView {
            request: decision.request.view(decision.request.submission(guest_id)?),
            status: decision.status,
            decided_at: Some(decision.decided_at),
        })
    });
    Ok(Json(json!({ "requests": pending.chain(decided).collect::<Vec<_>>() })))
}

pub(crate) async fn list_requests(
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let rooms = listening.0.lock().unwrap();
    let requests: Vec<_> = host_room(&rooms, id)?.requests.iter()
        .map(|request| request.view(&request.submitters[0]))
        .collect();
    Ok(Json(json!({ "requests": requests })))
}

fn pending_request_index(room: &Room, request_id: &str) -> ApiResult<usize> {
    room.requests.iter().position(|request| request.request_id == request_id)
        .ok_or_else(|| ApiError::not_found("Listening request not found"))
}

fn record_decision(room: &mut Room, index: usize, status: RequestStatus) {
    let request = room.requests.remove(index);
    if room.request_history.len() >= MAX_REQUEST_HISTORY {
        room.request_history.pop_front();
    }
    room.request_history.push_back(Decision { request, status, decided_at: now_ms() });
}

pub(crate) async fn approve_request(
    Extension(listening): Extension<Listening>,
    Path((id, request_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let rooms = listening.0.lock().unwrap();
    let room = host_room(&rooms, id)?;
    let index = pending_request_index(room, &request_id)?;
    Ok(Json(json!({ "trackId": room.requests[index].track.track_id })))
}

pub(crate) async fn dismiss_request(
    Extension(listening): Extension<Listening>,
    Path((id, request_id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let mut rooms = listening.0.lock().unwrap();
    let room = host_room_mut(&mut rooms, id)?;
    let index = pending_request_index(room, &request_id)?;
    record_decision(room, index, RequestStatus::Dismissed);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GuestControl {
    action: String,
    position_secs: Option<f64>,
    track_id: Option<i64>,
    to_index: Option<i64>,
}

const GUEST_ACTIONS: &[&str] = &[
    "play",
    "pause",
    "next",
    "previous",
    "seek",
    "playTrack",
    "queueTrack",
    "move",
];

/// Queue a trusted guest playback command for the host to execute. Does not mutate playback.
pub(crate) async fn guest_control(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<GuestControl>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let now = now_ms();
    let mut rooms = listening.0.lock().unwrap();
    let (room, token_hash) = guest_room(&mut rooms, &id, bearer(&headers))?;
    let (guest_id, display_name, trusted) = {
        let guest = &room.guests[&token_hash];
        (guest.guest_id.clone(), guest.display_name.clone(), guest.trusted)
    };
    if !trusted {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "Only trusted DJ guests can control playback",
        ));
    }
    if !GUEST_ACTIONS.contains(&body.action.as_str()) {
        return Err(ApiError::bad_request("Invalid guest playback action"));
    }
    if let Some(position) = body.position_secs {
        if !position.is_finite() || position < 0.0 {
            return Err(ApiError::bad_request("positionSecs must be a finite number >= 0"));
        }
    }
    match body.action.as_str() {
        "seek" if body.position_secs.is_none() => {
            return Err(ApiError::bad_request("positionSecs is required for seek"));
        }
        "playTrack" | "queueTrack" => {
            let track_id = body
                .track_id
                .ok_or_else(|| ApiError::bad_request("trackId is required"))?;
            let exists: bool = {
                let conn = app.db.lock().unwrap();
                conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tracks WHERE id = ?1)",
                    [track_id],
                    |row| row.get(0),
                )?
            };
            if !exists {
                return Err(ApiError::bad_request("Track is not in the library"));
            }
        }
        "move" => {
            let to_index = body
                .to_index
                .ok_or_else(|| ApiError::bad_request("toIndex is required for move"))?;
            if to_index < 0 || to_index as usize >= room.state.queue.len() {
                return Err(ApiError::bad_request("toIndex is outside the room queue"));
            }
        }
        _ => {}
    }
    prune_commands(&mut room.commands, now);
    if room.commands.len() >= MAX_COMMANDS {
        return Err(ApiError::conflict("Listening command queue is full"));
    }
    let command_id = room.next_command_id;
    room.next_command_id += 1;
    room.commands.push_back(Command {
        id: command_id,
        guest_id,
        display_name,
        action: body.action,
        track_id: body.track_id,
        to_index: body.to_index.map(|index| index as usize),
        position_secs: body.position_secs,
        created_at: now,
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "commandId": command_id, "queuedAt": now })),
    ))
}

/// Trusted-guest Discover search. Reuses the normal Obscura search pipeline and shape.
pub(crate) async fn guest_discover(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    let kind = params
        .get("type")
        .map(|kind| kind.trim())
        .filter(|kind| !kind.is_empty())
        .unwrap_or("tracks");
    if kind != "tracks" {
        return Err(ApiError::bad_request("type must be 'tracks'"));
    }
    let now = now_ms();
    {
        let mut rooms = listening.0.lock().unwrap();
        let (room, token_hash) = guest_room(&mut rooms, &id, bearer(&headers))?;
        let guest = room
            .guests
            .get_mut(&token_hash)
            .ok_or_else(invalid_guest)?;
        if !guest.trusted {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "Only trusted DJ guests can search Discover",
            ));
        }
        if now.saturating_sub(guest.search_window_start) >= GUEST_SEARCH_WINDOW_MS {
            guest.search_window_start = now;
            guest.search_count = 0;
        }
        if guest.search_count >= MAX_GUEST_SEARCHES {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "Discover search rate limit reached; try again shortly",
            ));
        }
        guest.search_count += 1;
    }
    let mut query = params;
    query.insert("type".to_string(), "tracks".to_string());
    let Json(payload) = crate::obscura::web_search_handler(
        State(app.clone()),
        axum::extract::Query(query),
    )
    .await?;
    Ok(Json(json!({
        "results": payload.get("results").cloned().unwrap_or(json!([])),
    })))
}

/// Trusted-guest Discover download into the host library. Reuses the host download pipeline.
pub(crate) async fn guest_discover_download(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<CreateDownloadBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let now = now_ms();
    let placeholder = format!("pending:{}", Uuid::new_v4());
    {
        let mut rooms = listening.0.lock().unwrap();
        let (room, token_hash) = guest_room(&mut rooms, &id, bearer(&headers))?;
        let (guest_id, trusted) = {
            let guest = room
                .guests
                .get(&token_hash)
                .ok_or_else(invalid_guest)?;
            (guest.guest_id.clone(), guest.trusted)
        };
        if !trusted {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "Only trusted DJ guests can download from Discover",
            ));
        }
        {
            let guest = room
                .guests
                .get_mut(&token_hash)
                .ok_or_else(invalid_guest)?;
            if now.saturating_sub(guest.download_window_start) >= DOWNLOAD_WINDOW_MS {
                guest.download_window_start = now;
                guest.download_count = 0;
            }
            if guest.download_count >= MAX_GUEST_DOWNLOADS_PER_HOUR {
                return Err(ApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Discover download rate limit reached; try again later",
                ));
            }
            guest.download_count += 1;
        }

        let pending = room
            .downloads
            .iter()
            .filter(|download| download.guest_id == guest_id && download.pending)
            .count();
        let job_ids: Vec<String> = room
            .downloads
            .iter()
            .filter(|download| download.guest_id == guest_id && !download.pending)
            .map(|download| download.job_id.clone())
            .collect();
        let mut active = pending;
        if !job_ids.is_empty() {
            let conn = app.db.lock().unwrap();
            for job_id in job_ids {
                let status: Option<String> = conn
                    .query_row(
                        "SELECT status FROM download_jobs WHERE id = ?1",
                        [&job_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if status.is_some_and(|status| {
                    matches!(
                        status.as_str(),
                        "queued" | "downloading" | "importing" | "matching"
                    )
                }) {
                    active += 1;
                }
            }
        }
        if active >= MAX_ACTIVE_GUEST_DOWNLOADS {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "At most 3 guest downloads can be active at once",
            ));
        }
        room.downloads.push(GuestDownload {
            job_id: placeholder.clone(),
            guest_id,
            pending: true,
        });
    }

    let created = crate::downloads::create_download_handler(State(app.clone()), Json(body)).await;
    match created {
        Ok((_, Json(job))) => {
            let job = job.get("job").cloned().unwrap_or(job);
            let job_id = job
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| ApiError::internal("Download job id missing"))?
                .to_string();
            let status = job
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("queued")
                .to_string();
            let mut rooms = listening.0.lock().unwrap();
            for room in rooms.values_mut() {
                if let Some(download) = room
                    .downloads
                    .iter_mut()
                    .find(|download| download.job_id == placeholder)
                {
                    download.job_id = job_id.clone();
                    download.pending = false;
                    break;
                }
            }
            Ok((
                StatusCode::ACCEPTED,
                Json(json!({ "id": job_id, "status": status })),
            ))
        }
        Err(error) => {
            let mut rooms = listening.0.lock().unwrap();
            for room in rooms.values_mut() {
                room.downloads.retain(|download| download.job_id != placeholder);
            }
            Err(error)
        }
    }
}

pub(crate) async fn guest_download_status(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path((room_id, job_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let owned = {
        let mut rooms = listening.0.lock().unwrap();
        let (room, token_hash) = guest_room(&mut rooms, &room_id, bearer(&headers))?;
        let guest = room
            .guests
            .get(&token_hash)
            .ok_or_else(invalid_guest)?;
        if !guest.trusted {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "Only trusted DJ guests can view Discover downloads",
            ));
        }
        room.downloads.iter().any(|download| {
            !download.pending
                && download.guest_id == guest.guest_id
                && download.job_id == job_id
        })
    };
    if !owned {
        return Err(ApiError::not_found("Download job not found"));
    }
    let (status, title, error, track_id): (String, String, Option<String>, Option<i64>) = {
        let conn = app.db.lock().unwrap();
        conn.query_row(
            "SELECT status, source_title, error, track_id FROM download_jobs WHERE id = ?1",
            [&job_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
        .ok_or_else(|| ApiError::not_found("Download job not found"))?
    };
    Ok(Json(json!({
        "id": job_id,
        "status": status,
        "title": title,
        "error": error,
        "trackId": track_id,
    })))
}

pub(crate) async fn list_commands(
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let now = now_ms();
    let mut rooms = listening.0.lock().unwrap();
    let room = host_room_mut(&mut rooms, id)?;
    prune_commands(&mut room.commands, now);
    Ok(Json(json!({
        "commands": room.commands.iter().cloned().collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub(crate) struct AckCommands {
    ids: Vec<i64>,
}

pub(crate) async fn ack_commands(
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    Json(body): Json<AckCommands>,
) -> ApiResult<StatusCode> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let now = now_ms();
    let mut rooms = listening.0.lock().unwrap();
    let room = host_room_mut(&mut rooms, id)?;
    prune_commands(&mut room.commands, now);
    if !body.ids.is_empty() {
        let ids: std::collections::HashSet<i64> = body.ids.into_iter().collect();
        room.commands.retain(|command| !ids.contains(&command.id));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RoomBackground {
    background_artwork_id: Option<i64>,
}

/// Host-only live room background update. Persists to the linked saved room when it still exists.
pub(crate) async fn update_room_background(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(id): Path<String>,
    Json(body): Json<RoomBackground>,
) -> ApiResult<Json<Value>> {
    let id = Uuid::parse_str(&id).map_err(|_| room_missing())?;
    let mut rooms = listening.0.lock().unwrap();
    let room = host_room_mut(&mut rooms, id)?;
    if let Some(artwork_id) = body.background_artwork_id {
        let conn = app.db.lock().unwrap();
        require_artwork(&conn, artwork_id)?;
        if let Some(saved_id) = room.saved_room_id.clone() {
            if let Some(saved) = db::get_saved_room(&conn, &saved_id)? {
                db::update_saved_room(&conn, &saved_id, &saved.name, Some(artwork_id))?;
            }
        }
    } else if let Some(saved_id) = room.saved_room_id.clone() {
        let conn = app.db.lock().unwrap();
        if let Some(saved) = db::get_saved_room(&conn, &saved_id)? {
            db::update_saved_room(&conn, &saved_id, &saved.name, None)?;
        }
    }
    room.background_artwork_id = body.background_artwork_id;
    Ok(Json(json!({
        "roomId": id.to_string(),
        "backgroundArtworkId": body.background_artwork_id,
    })))
}

fn require_queued_track(room: &Room, track_id: i64) -> ApiResult<()> {
    if room.state.queue.iter().any(|track| track.track_id == track_id) {
        Ok(())
    } else {
        Err(ApiError::not_found("Track not in listening queue"))
    }
}

/// Guest wallpaper upload bytes. External URLs are intentionally not proxied.
pub(crate) async fn guest_wallpaper(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(room_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    {
        let mut rooms = listening.0.lock().unwrap();
        guest_room(&mut rooms, &room_id, bearer(&headers))?;
    }
    let background_url = {
        let conn = app.db.lock().unwrap();
        appearance::load_appearance(&conn)
            .get("backgroundUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let name = background_url
        .strip_prefix("/uploads/")
        .filter(|name| !name.is_empty() && !name.contains('/') && !name.contains('\\'))
        .ok_or_else(|| ApiError::not_found("No room wallpaper"))?
        .to_string();
    if std::fs::metadata(app.cfg.uploads_dir().join(&name)).is_err() {
        return Err(ApiError::not_found("No room wallpaper"));
    }
    let response = appearance::serve_upload(State(app), Path(name)).await?;
    let mut rooms = listening.0.lock().unwrap();
    guest_room(&mut rooms, &room_id, bearer(&headers))?;
    Ok(response)
}

/// Guest-authorized room background (bearer only; the UI fetches it as a blob).
pub(crate) async fn guest_background(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path(room_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let artwork_id = {
        let mut rooms = listening.0.lock().unwrap();
        let (room, _) = guest_room(&mut rooms, &room_id, bearer(&headers))?;
        room.background_artwork_id
            .ok_or_else(|| ApiError::not_found("Room background not found"))?
    };
    let name: String = {
        let conn = app.db.lock().unwrap();
        artwork_public_name(&conn, Some(artwork_id))?
            .ok_or_else(|| ApiError::not_found("Room background not found"))?
    };
    let response = appearance::serve_artwork(State(app), Path(name)).await?;
    let mut rooms = listening.0.lock().unwrap();
    let (room, _) = guest_room(&mut rooms, &room_id, bearer(&headers))?;
    if room.background_artwork_id != Some(artwork_id) {
        return Err(ApiError::not_found("Room background not found"));
    }
    Ok(response)
}

pub(crate) async fn guest_artwork(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path((room_id, track_id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    {
        let mut rooms = listening.0.lock().unwrap();
        let (room, _) = guest_room(&mut rooms, &room_id, bearer(&headers))?;
        require_queued_track(room, track_id)?;
    }
    let name: String = app.db.lock().unwrap().query_row(
        "SELECT a.sha256 || '.' || a.ext FROM tracks t
         JOIN artworks a ON a.id = t.artwork_id WHERE t.id = ?1",
        [track_id],
        |row| row.get(0),
    ).optional()?.ok_or_else(|| ApiError::not_found("Artwork not found"))?;
    let response = appearance::serve_artwork(State(app), Path(name)).await?;
    let mut rooms = listening.0.lock().unwrap();
    let (room, _) = guest_room(&mut rooms, &room_id, bearer(&headers))?;
    require_queued_track(room, track_id)?;
    Ok(response)
}

/// Guest lyrics for a track currently in the published room queue.
pub(crate) async fn guest_lyrics(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path((room_id, track_id)): Path<(String, i64)>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    {
        let mut rooms = listening.0.lock().unwrap();
        let (room, _) = guest_room(&mut rooms, &room_id, bearer(&headers))?;
        require_queued_track(room, track_id)?;
    }
    let (synced, plain, source): (Option<String>, Option<String>, Option<String>) = {
        let conn = app.db.lock().unwrap();
        conn.query_row(
            "SELECT lyrics_synced, lyrics_plain, lyrics_source FROM tracks WHERE id = ?1",
            [track_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| ApiError::not_found("Lyrics not found"))?
    };
    let synced = synced.filter(|text| !text.trim().is_empty());
    let plain = plain.filter(|text| !text.trim().is_empty());
    if synced.is_none() && plain.is_none() {
        return Err(ApiError::not_found("Lyrics not found"));
    }
    Ok(Json(json!({
        "synced": synced,
        "plain": plain,
        "source": source,
    })))
}

#[derive(Deserialize)]
pub(crate) struct StreamQuery {
    token: Option<String>,
}

pub(crate) async fn guest_audio(
    State(app): State<AppState>,
    Extension(listening): Extension<Listening>,
    Path((room_id, track_id)): Path<(String, i64)>,
    Query(query): Query<StreamQuery>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let (mut lifetime, deadline) = {
        let mut rooms = listening.0.lock().unwrap();
        let (room, token_hash) = guest_room(&mut rooms, &room_id, bearer(&headers).or(query.token.as_deref()))?;
        require_queued_track(room, track_id)?;
        (room.guests[&token_hash].lifetime.subscribe(), room.lease.deadline)
    };
    let expiry = tokio::time::Instant::from_std(deadline);
    let response = tokio::select! {
        biased;
        _ = lifetime.changed() => return Err(invalid_guest()),
        _ = tokio::time::sleep_until(expiry) => return Err(invalid_guest()),
        response = stream::serve_track(&app, track_id, None, &headers) => response?,
    };
    let (parts, mut body) = response.into_parts();
    let (reader, mut writer) = tokio::io::duplex(8 * 1024);
    tokio::spawn(async move {
        let forward = async {
            while let Some(Ok(frame)) = std::future::poll_fn(|cx| {
                std::pin::Pin::new(&mut body).poll_frame(cx)
            }).await {
                if let Ok(bytes) = frame.into_data() {
                    if writer.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
            }
        };
        tokio::select! {
            biased;
            _ = lifetime.changed() => {},
            _ = tokio::time::sleep_until(expiry) => {},
            _ = forward => {},
        }
    });
    Ok(Response::from_parts(parts, Body::from_stream(ReaderStream::new(reader))))
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_queue_expires_after_ttl() {
        let mut commands = VecDeque::new();
        commands.push_back(Command {
            id: 1,
            guest_id: "g".into(),
            display_name: "Guest".into(),
            action: "pause".into(),
            track_id: None,
            to_index: None,
            position_secs: None,
            created_at: 0,
        });
        commands.push_back(Command {
            id: 2,
            guest_id: "g".into(),
            display_name: "Guest".into(),
            action: "play".into(),
            track_id: None,
            to_index: None,
            position_secs: None,
            created_at: 30_001,
        });
        prune_commands(&mut commands, 30_001);
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].id, 2);
    }

    #[test]
    fn stale_playback_freezes_at_timeout_and_fresh_updates_resume() {
        let mut state = Playback {
            queue: vec![QueueTrack {
                track_id: 42,
                title: String::new(),
                artist: String::new(),
                album: String::new(),
                duration_secs: 60.0,
            }],
            track_id: Some(42),
            queue_index: Some(0),
            position_secs: 20.0,
            playing: true,
            updated_at: 1_000,
            revision: 3,
        };

        assert_eq!(state.snapshot_at(16_000)["playing"], true);
        let stale = state.snapshot_at(16_001);
        assert_eq!(stale["playing"], false);
        assert_eq!(stale["positionSecs"], 35.0);
        assert_eq!(stale["revision"], 3);
        assert_eq!(stale["updatedAt"], 1_000);
        assert_eq!(stale["serverTime"], 16_001);
        assert_eq!(state.snapshot_at(120_000)["positionSecs"], 35.0);

        state.position_secs = 55.0;
        assert_eq!(state.snapshot_at(120_000)["positionSecs"], 60.0);
        state.playing = false;
        assert_eq!(state.snapshot_at(120_000)["positionSecs"], 55.0);

        state.playing = true;
        state.updated_at = 120_000;
        state.revision += 1;
        let fresh = state.snapshot_at(120_001);
        assert_eq!(fresh["playing"], true);
        assert_eq!(fresh["positionSecs"], 55.0);
        assert_eq!(fresh["revision"], 4);
    }


    #[tokio::test]
    async fn invite_and_room_expiry_are_enforced_independently() {
        let listening = Listening::default();
        let (_, Json(created)) = create(Extension(listening.clone())).await.unwrap();
        let room_id = created["roomId"].as_str().unwrap();
        let invite = created["inviteCode"].as_str().unwrap();
        let credentials = || Json(Join { invite_code: invite.to_owned(), display_name: "Guest".into() });
        let Json(grant) = join(Extension(listening.clone()), credentials()).await.unwrap();
        let guest = grant["guestToken"].as_str();

        let id = Uuid::parse_str(room_id).unwrap();
        {
            let mut rooms = listening.0.lock().unwrap();
            let room = rooms.get_mut(&id).unwrap();
            room.invite.as_mut().unwrap().lease.deadline = Instant::now();
        }
        let error = join(Extension(listening.clone()), credentials()).await.unwrap_err();
        assert_eq!(error.status, StatusCode::UNAUTHORIZED);

        let mut rooms = listening.0.lock().unwrap();
        assert!(guest_room(&mut rooms, room_id, guest).is_ok());
        rooms.get_mut(&id).unwrap().lease.deadline = Instant::now();
        assert!(guest_room(&mut rooms, room_id, guest).is_err());
        assert!(host_room(&rooms, id).is_err());
    }
}

