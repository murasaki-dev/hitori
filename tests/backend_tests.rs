use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use chrono::{Datelike, TimeZone, Utc};
use http_body_util::BodyExt;
use hitori::{config::Config, db, scanner, state::AppState};
use rusqlite::params;
use serde_json::{json, Value};
use std::path::Path;
use tempfile::TempDir;
use tower::ServiceExt;

const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
    0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00,
    0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xFF, 0xFF, 0x3F, 0x00, 0x05, 0xFE, 0x02, 0xFE, 0xA7,
    0x35, 0x81, 0x84, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

const LRC: &str = "[00:01.00]Hello\n[00:02.00]World\n";

/// 8 kHz mono 16-bit PCM WAV, 800 samples (0.1 s).
fn tiny_wav() -> Vec<u8> {
    let samples = 800u32;
    let data_len = samples * 2;
    let mut v = Vec::new();
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&8000u32.to_le_bytes());
    v.extend_from_slice(&16000u32.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..samples {
        v.extend_from_slice(&(((i % 40) as i16 - 20) * 100).to_le_bytes());
    }
    v
}

struct Env {
    app: Router,
    state: AppState,
    _data: TempDir,
    lib: TempDir,
}

const TEST_SETUP_CODE: &str = "operator-test-code";
const TEST_PASSWORD: &str = "test-account-password";

fn test_router(state: AppState) -> Router {
    let app = hitori::api::router(state);
    let setup_app = app.clone();
    let token = std::sync::Arc::new(tokio::sync::OnceCell::<header::HeaderValue>::new());
    app.layer(axum::middleware::from_fn(
        move |mut req: axum::extract::Request, next: axum::middleware::Next| {
            let setup_app = setup_app.clone();
            let token = token.clone();
            async move {
                let bearer = token.get_or_init(|| async {
                    let req = auth_post("/api/auth/setup", json!({
                        "setupCode": TEST_SETUP_CODE, "username": "admin", "password": TEST_PASSWORD,
                    }), &[("X-Hitori-Auth-Mode", "bearer")]);
                    let (status, _, bytes) = send(&setup_app, req).await;
                    assert_eq!(status, StatusCode::CREATED, "{}", String::from_utf8_lossy(&bytes));
                    let body: Value = serde_json::from_slice(&bytes).unwrap();
                    format!("Bearer {}", body["token"].as_str().unwrap()).parse().unwrap()
                }).await;
                req.headers_mut().insert(header::AUTHORIZATION, bearer.clone());
                next.run(req).await
            }
        }
    ))
}

fn auth_post(path: &str, body: Value, headers: &[(&str, &str)]) -> Request<Body> {
    let mut req = Request::builder().method(Method::POST).uri(path)
        .header(header::CONTENT_TYPE, "application/json");
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    req.body(Body::from(body.to_string())).unwrap()
}

#[tokio::test]
async fn admin_setup_cookie_bearer_and_protected_media() {
    let e = scanned_env().await;
    let app = hitori::api::router(e.state.clone());
    let (status, body) = get(&app, "/api/auth/status").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "needsSetup": true, "authenticated": false }));
    for path in ["/api/health", "/api/tracks", "/api/tracks/1/stream", "/api/devices", "/api/missing"] {
        assert_eq!(get(&app, path).await.0, StatusCode::UNAUTHORIZED);
    }
    let setup_body = |code| json!({ "setupCode": code, "username": "admin", "password": TEST_PASSWORD });
    let wrong = auth_post("/api/auth/setup", setup_body("wrong"), &[]);
    assert_eq!(send(&app, wrong).await.0, StatusCode::UNAUTHORIZED);

    let first = auth_post("/api/auth/setup", setup_body(TEST_SETUP_CODE), &[("Origin", "https://music.example")]);
    let second = auth_post("/api/auth/setup", setup_body(TEST_SETUP_CODE), &[("Origin", "https://music.example")]);
    let (a, b) = tokio::join!(send(&app, first), send(&app, second));
    let (created, rejected) = if a.0 == StatusCode::CREATED { (a, b) } else { (b, a) };
    assert_eq!(created.0, StatusCode::CREATED);
    assert_eq!(rejected.0, StatusCode::CONFLICT);
    let cookie = created.1.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax") && cookie.contains("; Secure"));
    let cookie = cookie.split(';').next().unwrap();
    let body: Value = serde_json::from_slice(&created.2).unwrap();
    assert!(body.get("token").is_none());
    assert!(!String::from_utf8_lossy(&created.2).contains(TEST_SETUP_CODE));

    let status_req = Request::builder().uri("/api/auth/status").header(header::COOKIE, cookie)
        .body(Body::empty()).unwrap();
    let (_, _, bytes) = send(&app, status_req).await;
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), json!({"needsSetup": false, "authenticated": true}));
    let stream = Request::builder().uri("/api/tracks/1/stream").header(header::COOKIE, cookie)
        .header(header::RANGE, "bytes=0-9").body(Body::empty()).unwrap();
    assert_eq!(send(&app, stream).await.0, StatusCode::PARTIAL_CONTENT);

    let headers = [(header::COOKIE.as_str(), cookie)];
    let logout = auth_post("/api/auth/logout", json!({}), &headers);
    assert_eq!(send(&app, logout).await.0, StatusCode::FORBIDDEN);
    let cross_site = auth_post("/api/auth/logout", json!({}), &[
        ("Cookie", cookie), ("X-Hitori-CSRF", "1"), ("Sec-Fetch-Site", "cross-site")
    ]);
    assert_eq!(send(&app, cross_site).await.0, StatusCode::FORBIDDEN);
    let logout = auth_post("/api/auth/logout", json!({}), &[("Cookie", cookie), ("X-Hitori-CSRF", "1")]);
    let (status, cleared, _) = send(&app, logout).await;
    assert_eq!(status, StatusCode::OK);
    assert!(cleared[header::SET_COOKIE].to_str().unwrap().contains("Max-Age=0"));
    let old_cookie = Request::builder().uri("/api/tracks").header(header::COOKIE, cookie)
        .body(Body::empty()).unwrap();
    assert_eq!(send(&app, old_cookie).await.0, StatusCode::UNAUTHORIZED);

    let restarted = hitori::api::router(e.state.clone());
    assert_eq!(get(&restarted, "/api/auth/status").await.1,
        json!({ "needsSetup": false, "authenticated": false }));
    let login = auth_post("/api/auth/login", json!({
        "username": "admin", "password": TEST_PASSWORD,
    }), &[("X-Hitori-Auth-Mode", "bearer")]);
    let (status, headers, bytes) = send(&restarted, login).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers.get(header::SET_COOKIE).is_none());
    let login: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(login["expiresAt"].as_i64().unwrap() > db::now_secs());
    let bearer = format!("Bearer {}", login["token"].as_str().unwrap());
    let bearer_get = || Request::builder().uri("/api/tracks").header(header::AUTHORIZATION, &bearer)
        .body(Body::empty()).unwrap();
    assert_eq!(send(&restarted, bearer_get()).await.0, StatusCode::OK);
    let logout = auth_post("/api/auth/logout", json!({}), &[("Authorization", &bearer)]);
    assert_eq!(send(&restarted, logout).await.0, StatusCode::OK);
    assert_eq!(send(&restarted, bearer_get()).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn admin_setup_limits_invalid_codes() {
    let e = env();
    let app = hitori::api::router(e.state.clone());
    for attempt in 0..6 {
        let req = auth_post("/api/auth/setup", json!({
            "setupCode": "incorrect", "username": "admin", "password": TEST_PASSWORD
        }), &[]);
        let expected = if attempt < 5 { StatusCode::UNAUTHORIZED } else { StatusCode::TOO_MANY_REQUESTS };
        assert_eq!(send(&app, req).await.0, expected);
    }
    assert_eq!(get(&app, "/api/auth/status").await.1["needsSetup"], true);
}


#[tokio::test]
async fn listening_guest_access_requests_and_moderation_are_room_scoped() {
    let e = scanned_env().await;
    let app = hitori::api::router(e.state.clone());
    let (_, _, bytes) = send(&app, auth_post("/api/auth/setup", json!({
        "setupCode": TEST_SETUP_CODE, "username": "admin", "password": TEST_PASSWORD,
    }), &[("X-Hitori-Auth-Mode", "bearer")])).await;
    let admin = serde_json::from_slice::<Value>(&bytes).unwrap()["token"].as_str().unwrap().to_owned();
    let admin = format!("Bearer {admin}");
    let rooms = "/api/listening/rooms";
    assert_eq!(call(&app, Method::POST, rooms, None).await.0, StatusCode::UNAUTHORIZED);

    let request = |method, uri: &str, token: &str, body: Option<Value>| {
        let mut req = Request::builder().method(method).uri(uri).header(header::AUTHORIZATION, token);
        let body = if let Some(json) = body {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        } else {
            Body::empty()
        };
        req.body(body).unwrap()
    };
    let (status, _, bytes) = send(&app, request(Method::POST, rooms, &admin, None)).await;
    assert_eq!(status, StatusCode::CREATED);
    let created: Value = serde_json::from_slice(&bytes).unwrap();
    let room = created["roomId"].as_str().unwrap();
    let invite = created["inviteCode"].as_str().unwrap();
    assert!(created["inviteExpiresAt"].as_i64() < created["expiresAt"].as_i64());

    let (_, _, bytes) = send(&app, request(Method::POST, rooms, &admin, None)).await;
    let other: Value = serde_json::from_slice(&bytes).unwrap();
    let other_room = other["roomId"].as_str().unwrap();

    let host = format!("{rooms}/{room}");
    let host_state = format!("{host}/state");
    let guest_state = format!("/api/listening/guest/{room}/state");
    let track_id: i64 = e.state.db.lock().unwrap().query_row(
        "SELECT id FROM tracks", [], |r| r.get(0)
    ).unwrap();
    let publish = |position, playing| json!({
        "queue": [track_id, track_id],
        "trackId": track_id, "queueIndex": 1, "positionSecs": position, "playing": playing,
    });
    let (status, _, _) = send(&app, request(Method::PUT, &host_state, &admin, Some(publish(0.03, true)))).await;
    assert_eq!(status, StatusCode::OK);

    let join = |invite| json!({ "inviteCode": invite, "displayName": "  Listener 🎵  " });
    let join_path = "/api/listening/join";
    for invalid in [" ".to_owned(), "bad\nname".to_owned(), "x".repeat(41)] {
        let body = json!({ "inviteCode": invite, "displayName": invalid });
        assert_eq!(call(&app, Method::POST, join_path, Some(body)).await.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(
        call(&app, Method::POST, join_path, Some(json!({"inviteCode": invite}))).await.0,
        StatusCode::UNPROCESSABLE_ENTITY,
    );
    let (status, grant) = call(&app, Method::POST, "/api/listening/join", Some(join(invite))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grant["roomId"], room);
    assert_eq!(grant["state"]["trackId"], track_id);
    assert_eq!(grant["state"]["queueIndex"], 1);
    assert_eq!(grant["state"]["queue"].as_array().unwrap().len(), 2);
    assert_eq!(grant["state"]["playing"], true);
    assert_eq!(grant["state"]["revision"], 1);
    assert!(grant["state"]["serverTime"].as_i64() >= grant["state"]["updatedAt"].as_i64());
    assert_eq!(grant["displayName"], "Listener 🎵");
    let guest_id = grant["guestId"].as_str().unwrap();
    uuid::Uuid::parse_str(guest_id).unwrap();
    let token = grant["guestToken"].as_str().unwrap();
    assert_ne!(guest_id, token);
    let guest = format!("Bearer {token}");

    for (method, path) in [
        (Method::GET, host_state.as_str()),
        (Method::PUT, host_state.as_str()),
        (Method::GET, "/api/tracks"),
        (Method::GET, "/api/settings"),
        (Method::GET, &format!("/api/tracks/{track_id}/stream")),
        (Method::GET, &format!("/api/listening/guest/{other_room}/state")),
    ] {
        assert_eq!(send(&app, request(method, path, &guest, None)).await.0, StatusCode::UNAUTHORIZED);
    }

    let (status, _, _) = send(&app, request(Method::PUT, &host_state, &admin, Some(publish(0.06, false)))).await;
    assert_eq!(status, StatusCode::OK);
    let (status, headers, bytes) = send(&app, request(Method::GET, &guest_state, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    let snapshot: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(snapshot["state"]["revision"], 2);
    assert_eq!(snapshot["state"]["positionSecs"], 0.06);
    assert_eq!(snapshot["state"]["playing"], false);

    let stream = |id| format!("/api/listening/guest/{room}/tracks/{id}/stream?token={token}");
    let range = Request::builder().uri(stream(track_id))
        .header(header::RANGE, "bytes=0-3").body(Body::empty()).unwrap();
    let (status, headers, bytes) = send(&app, range).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert!(headers[header::CONTENT_RANGE].to_str().unwrap().starts_with("bytes 0-3/"));
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
    assert_eq!(bytes, b"RIFF");
    assert_eq!(get(&app, &stream(track_id + 1)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&app, &format!("/api/tracks/{track_id}/stream?token={token}")).await.0, StatusCode::UNAUTHORIZED);

    let guests = format!("{host}/guests");
    let guest_base = format!("/api/listening/guest/{room}");
    let search = format!("{guest_base}/search?q=album");
    let guest_requests = format!("{guest_base}/requests");
    let host_requests = format!("{host}/requests");
    let track_request = || Some(json!({"trackId": track_id}));
    let artwork = format!("{guest_base}/tracks/{track_id}/artwork");
    let (status, headers, image) = send(&app, request(Method::GET, &artwork, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(image, PNG);
    assert_eq!(call(&app, Method::GET, &artwork, None).await.0, StatusCode::UNAUTHORIZED);
    let outside_queue = format!("/api/listening/guest/{other_room}/tracks/{track_id}/artwork");
    assert_eq!(send(&app, request(Method::GET, &outside_queue, &guest, None)).await.0, StatusCode::UNAUTHORIZED);
    let (status, other_guest) = call(&app, Method::POST, join_path, Some(join(other["inviteCode"].as_str().unwrap()))).await;
    assert_eq!(status, StatusCode::OK);
    let other_guest = format!("Bearer {}", other_guest["guestToken"].as_str().unwrap());
    assert_eq!(send(&app, request(Method::GET, &outside_queue, &other_guest, None)).await.0, StatusCode::NOT_FOUND);
    let parse = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();

    for (method, path, token, body) in [
        (Method::GET, search.clone(), &admin, None),
        (Method::GET, guests.clone(), &guest, None),
        (Method::GET, host_requests.clone(), &guest, None),
        (Method::GET, format!("/api/listening/guest/{other_room}/search?q=album"), &guest, None),
        (Method::POST, format!("/api/listening/guest/{other_room}/requests"), &guest, track_request()),
    ] {
        assert_eq!(send(&app, request(method, &path, token, body)).await.0, StatusCode::UNAUTHORIZED);
    }
    let (status, _, bytes) = send(&app, request(Method::GET, &guests, &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    let listed = parse(bytes);
    let member = &listed["guests"][0];
    assert_eq!(member["guestId"], guest_id);
    assert_eq!(member["displayName"], "Listener 🎵");
    assert_eq!(member.as_object().unwrap().len(), 5);
    assert!(member["lastSeenAt"].as_i64().unwrap() >= member["joinedAt"].as_i64().unwrap());

    let (status, _, bytes) = send(&app, request(Method::GET, &search, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    let found = parse(bytes);
    assert_eq!(found["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(found["tracks"][0]["trackId"], track_id);
    assert_eq!(found["tracks"][0].as_object().unwrap().len(), 5);

    let (status, second) = call(&app, Method::POST, join_path, Some(join(invite))).await;
    assert_eq!(status, StatusCode::OK);
    let second_guest = format!("Bearer {}", second["guestToken"].as_str().unwrap());
    assert_eq!(send(&app, request(Method::POST, &guest_requests, &guest, Some(json!({
        "trackId": track_id + 1,
    })))).await.0, StatusCode::NOT_FOUND);
    let (status, _, bytes) = send(&app, request(Method::POST, &guest_requests, &guest, track_request())).await;
    assert_eq!(status, StatusCode::OK);
    let first = parse(bytes);
    assert_eq!(first["request"]["guestId"], guest_id);
    assert_eq!(first["request"]["trackId"], track_id);
    let request_id = first["request"]["requestId"].as_str().unwrap();
    let (status, _, bytes) = send(&app, request(Method::POST, &guest_requests, &second_guest, track_request())).await;
    assert_eq!(status, StatusCode::OK);
    let duplicate = parse(bytes);
    assert_eq!(duplicate["request"]["requestId"], request_id);
    assert_eq!(duplicate["request"]["guestId"], second["guestId"]);

    let (_, _, bytes) = send(&app, request(Method::GET, &host_requests, &admin, None)).await;
    assert_eq!(parse(bytes), json!({"requests": [first["request"]]}));
    let other_requests = format!("{rooms}/{other_room}/requests");
    let (_, _, bytes) = send(&app, request(Method::GET, &other_requests, &admin, None)).await;
    assert_eq!(parse(bytes), json!({"requests": []}));
    let wrong_room = format!("{other_requests}/{request_id}/approve");
    assert_eq!(send(&app, request(Method::POST, &wrong_room, &admin, None)).await.0, StatusCode::NOT_FOUND);

    let approve = format!("{host_requests}/{request_id}/approve");
    let dismiss = format!("{host_requests}/{request_id}/dismiss");
    let (status, _, bytes) = send(&app, request(Method::POST, &approve, &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parse(bytes), json!({"trackId": track_id}));
    let (status, _, bytes) = send(&app, request(Method::GET, &guest_requests, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    let own = parse(bytes);
    assert_eq!(own["requests"][0]["status"], "pending");
    assert_eq!(own["requests"][0]["decidedAt"], Value::Null);

    let confirmation = |queue: Vec<i64>| Some(json!({
        "queue": queue, "approvedRequestId": request_id,
        "trackId": track_id, "queueIndex": 0, "positionSecs": 0, "playing": false,
    }));
    let unknown_track = confirmation(vec![track_id, track_id + 1000]);
    assert_eq!(send(&app, request(Method::PUT, &host_state, &admin, unknown_track)).await.0, StatusCode::BAD_REQUEST);
    let (_, _, bytes) = send(&app, request(Method::GET, &host_requests, &admin, None)).await;
    assert_eq!(parse(bytes), json!({"requests": [first["request"]]}));

    let (status, _, bytes) = send(&app, request(Method::PUT, &host_state, &admin, confirmation(vec![track_id]))).await;
    assert_eq!(status, StatusCode::OK);
    let confirmed = parse(bytes);
    let (status, _, bytes) = send(&app, request(Method::PUT, &host_state, &admin, confirmation(vec![track_id, track_id]))).await;
    assert_eq!(status, StatusCode::OK);
    let retried = parse(bytes);
    assert_eq!(retried["state"]["revision"], confirmed["state"]["revision"]);
    assert_eq!(retried["state"]["queue"], confirmed["state"]["queue"]);
    let (_, _, bytes) = send(&app, request(Method::GET, &guest_requests, &second_guest, None)).await;
    let second_history = parse(bytes);
    assert_eq!(second_history["requests"][0]["status"], "approved");
    assert_eq!(second_history["requests"][0]["guestId"], second["guestId"]);
    assert!(second_history["requests"][0]["decidedAt"].is_number());
    assert_eq!(send(&app, request(Method::POST, &dismiss, &admin, None)).await.0, StatusCode::NOT_FOUND);
    let (_, _, bytes) = send(&app, request(Method::POST, &guest_requests, &guest, track_request())).await;
    let pending = parse(bytes);
    let dismiss = format!("{host_requests}/{}/dismiss", pending["request"]["requestId"].as_str().unwrap());
    assert_eq!(send(&app, request(Method::POST, &dismiss, &admin, None)).await.0, StatusCode::NO_CONTENT);
    let (_, _, bytes) = send(&app, request(Method::GET, &guest_requests, &guest, None)).await;
    assert_eq!(parse(bytes)["requests"][0]["status"], "dismissed");
    let (_, _, bytes) = send(&app, request(Method::GET, &guest_requests, &second_guest, None)).await;
    assert_eq!(parse(bytes)["requests"].as_array().unwrap().len(), 1);
    assert_eq!(send(&app, request(Method::POST, &guest_requests, &guest, track_request())).await.0, StatusCode::OK);

    let close_invite = format!("{host}/invite?keepGuests=true");
    assert_eq!(send(&app, request(Method::DELETE, &close_invite, &admin, None)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(call(&app, Method::POST, join_path, Some(join(invite))).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(send(&app, request(Method::GET, &guest_state, &guest, None)).await.0, StatusCode::OK);

    let full_length = 128 * 1024;
    std::fs::OpenOptions::new().write(true)
        .open(e.lib.path().join("Album One/01 - Song.wav")).unwrap()
        .set_len(full_length).unwrap();
    let active = app.clone().oneshot(request(Method::GET, &stream(track_id), &guest, None))
        .await.unwrap();
    assert_eq!(active.status(), StatusCode::OK);
    let kick = format!("{guests}/{guest_id}");
    assert_eq!(send(&app, request(Method::DELETE, &kick, &guest, None)).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(send(&app, request(Method::DELETE, &kick, &admin, None)).await.0, StatusCode::NO_CONTENT);
    let buffered = active.into_body().collect().await.unwrap().to_bytes();
    assert!(buffered.len() < full_length as usize);
    for (method, path, body) in [
        (Method::GET, guest_state.clone(), None),
        (Method::GET, search, None),
        (Method::GET, artwork, None),
        (Method::GET, guest_requests.clone(), None),
        (Method::POST, guest_requests, track_request()),
        (Method::GET, stream(track_id), None),
    ] {
        assert_eq!(send(&app, request(method, &path, &guest, body)).await.0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(send(&app, request(Method::GET, &guest_state, &second_guest, None)).await.0, StatusCode::OK);
    let (_, _, bytes) = send(&app, request(Method::GET, &host_requests, &admin, None)).await;
    assert_eq!(parse(bytes), json!({"requests": []}));

    let empty = json!({"queue": [], "trackId": null, "positionSecs": 0, "playing": false});
    assert_eq!(send(&app, request(Method::PUT, &host_state, &admin, Some(empty))).await.0, StatusCode::OK);
    let second_token = second["guestToken"].as_str().unwrap();
    let second_stream = stream(track_id).replace(token, second_token);
    assert_eq!(get(&app, &second_stream).await.0, StatusCode::NOT_FOUND);

    let invite_path = format!("{host}/invite");
    let (status, _, bytes) = send(&app, request(Method::POST, &invite_path, &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    let rotated: Value = serde_json::from_slice(&bytes).unwrap();
    let new_invite = rotated["inviteCode"].as_str().unwrap();
    assert_eq!(send(&app, request(Method::GET, &guest_state, &second_guest, None)).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, Method::POST, "/api/listening/join", Some(join(invite))).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(send(&app, request(Method::GET, &guest_state, &guest, None)).await.0, StatusCode::UNAUTHORIZED);
    let (status, grant) = call(&app, Method::POST, "/api/listening/join", Some(join(new_invite))).await;
    assert_eq!(status, StatusCode::OK);
    let new_guest = format!("Bearer {}", grant["guestToken"].as_str().unwrap());
    assert_eq!(send(&app, request(Method::DELETE, &invite_path, &admin, None)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(send(&app, request(Method::GET, &guest_state, &new_guest, None)).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(call(&app, Method::POST, "/api/listening/join", Some(join(new_invite))).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(send(&app, request(Method::DELETE, &host, &admin, None)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(send(&app, request(Method::GET, &host_state, &admin, None)).await.0, StatusCode::NOT_FOUND);
}


fn env() -> Env {
    let data = tempfile::tempdir().unwrap();
    let lib = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_paths(data.path().to_path_buf(), lib.path().to_path_buf());
    cfg.auth_setup_code = Some(TEST_SETUP_CODE.into());
    let conn = db::open(&cfg.db_path()).unwrap();
    let state = AppState::new(std::sync::Arc::new(std::sync::Mutex::new(conn)), cfg);
    Env { app: test_router(state.clone()), state, _data: data, lib }
}

fn write_sample_library(root: &Path) {
    let dir = root.join("Album One");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("01 - Song.wav"), tiny_wav()).unwrap();
    std::fs::write(dir.join("01 - Song.lrc"), LRC).unwrap();
    std::fs::write(dir.join("cover.png"), PNG).unwrap();
}

async fn scanned_env() -> Env {
    let e = env();
    write_sample_library(e.lib.path());
    let report = scanner::scan_library(&e.state).await.unwrap();
    assert_eq!(report.added, 1);
    e
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, headers, bytes)
}

async fn call(app: &Router, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(v) => {
            b = b.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let (s, _, bytes) = send(app, b.body(body).unwrap()).await;
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (s, v)
}

async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
    call(app, Method::GET, uri, None).await
}

async fn call_with_token(
    app: &Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    token: &str,
) -> (StatusCode, Value) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header("x-hitori-cookie-token", token);
    let body = match body {
        Some(v) => {
            b = b.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let (s, _, bytes) = send(app, b.body(body).unwrap()).await;
    let v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (s, v)
}

#[allow(clippy::too_many_arguments)]
fn insert_track(
    conn: &rusqlite::Connection,
    path: &str,
    title: &str,
    artist: &str,
    album: &str,
    year: i64,
    genre: &str,
    format: &str,
    dur: f64,
    added: i64,
    plays: i64,
) -> i64 {
    conn.execute(
        "INSERT INTO tracks(path,title,artist,album_artist,album,year,genre,duration_secs,format,size_bytes,mtime_secs,play_count,added_at)
         VALUES (?1,?2,?3,?3,?4,?5,?6,?7,?8,100,0,?9,?10)",
        params![path, title, artist, album, year, genre, dur, format, plays, added],
    )
    .unwrap();
    conn.last_insert_rowid()
}

fn seed_sortable(e: &Env) {
    let c = e.state.db.lock().unwrap();
    insert_track(&c, "Rock/c.mp3", "Charlie", "Zed", "Alpha Album", 2001, "Rock", "mp3", 100.0, 1000, 5);
    insert_track(&c, "Jazz/a.flac", "alpha", "Yan", "Beta Album", 1999, "Jazz", "flac", 300.0, 3000, 1);
    insert_track(&c, "Rock/b.mp3", "Bravo", "Zed", "Alpha Album", 2001, "Rock", "mp3", 200.0, 2000, 9);
}

fn titles(v: &Value) -> Vec<String> {
    v["tracks"].as_array().unwrap().iter().map(|t| t["title"].as_str().unwrap().to_string()).collect()
}

// ---------------------------------------------------------------- schema / basics

#[test]
fn schema_migration_creates_tables_and_is_idempotent() {
    let conn = db::open_memory().unwrap();
    for t in [
        "settings", "artworks", "tracks", "playlists", "playlist_tracks", "play_events", "devices", "device_commands",
    ] {
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1", [t], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "missing table {t}");
    }
    let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(v, db::SCHEMA_VERSION);
    db::migrate(&conn).unwrap();
    // CHECK constraints are active.
    insert_track(&conn, "a.mp3", "t", "a", "b", 2000, "x", "mp3", 1.0, 1, 0);
    let bad = conn.execute(
        "INSERT INTO play_events(track_id, played_at, hour_of_day, day_of_week) VALUES (1, 1, 24, 0)",
        [],
    );
    assert!(bad.is_err());
}

#[tokio::test]
async fn health_and_empty_library() {
    let e = env();
    let (s, v) = get(&e.app, "/api/health").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["status"], "ok");
    assert_eq!(v["tracks"], 0);
    let (s, v) = get(&e.app, "/api/library").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["tracks"], 0);
    assert_eq!(v["libraryAvailable"], true);
    assert_eq!(v["scanning"], false);
}

// ---------------------------------------------------------------- scanner helpers

#[test]
fn is_audio_checks_extension_case_insensitively() {
    assert!(scanner::is_audio(Path::new("a/b.mp3")));
    assert!(scanner::is_audio(Path::new("a/b.FLAC")));
    assert!(scanner::is_audio(Path::new("b.wav")));
    assert!(!scanner::is_audio(Path::new("cover.png")));
    assert!(!scanner::is_audio(Path::new("song.lrc")));
    assert!(!scanner::is_audio(Path::new("noext")));
}

#[test]
fn safe_resolve_rejects_traversal() {
    let outer = tempfile::tempdir().unwrap();
    let root = outer.path().join("lib");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("sub/a.mp3"), b"x").unwrap();
    std::fs::write(outer.path().join("secret.txt"), b"s").unwrap();

    assert!(scanner::safe_resolve(&root, "sub/a.mp3").is_some());
    assert!(scanner::safe_resolve(&root, "sub/../sub/a.mp3").is_some());
    assert!(scanner::safe_resolve(&root, "../secret.txt").is_none());
    assert!(scanner::safe_resolve(&root, "sub/../../secret.txt").is_none());
    assert!(scanner::safe_resolve(&root, "missing.mp3").is_none());
    let abs = outer.path().join("secret.txt");
    assert!(scanner::safe_resolve(&root, abs.to_str().unwrap()).is_none());
}

#[test]
fn classify_lyrics_synced_plain_and_empty() {
    let (s, p) = scanner::classify_lyrics(LRC);
    assert!(s.unwrap().contains("[00:01.00]Hello"));
    assert_eq!(p.unwrap(), "Hello\nWorld");
    let (s, p) = scanner::classify_lyrics("just some words\nmore");
    assert!(s.is_none());
    assert_eq!(p.unwrap(), "just some words\nmore");
    assert_eq!(scanner::classify_lyrics("   \n "), (None, None));
}

#[tokio::test]
async fn scan_temp_library_picks_up_wav_lrc_and_cover() {
    let e = scanned_env().await;
    let (s, v) = get(&e.app, "/api/tracks").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["total"], 1);
    let t = &v["tracks"][0];
    assert_eq!(t["title"], "Song");
    assert_eq!(t["album"], "Album One");
    assert_eq!(t["format"], "wav");
    assert_eq!(t["hasLyrics"], true);
    assert_eq!(t["lyricsSource"], "sidecar");
    assert_eq!(t["relPath"], "Album One/01 - Song.wav");
    let art = t["artworkUrl"].as_str().expect("folder cover.png should become artwork");
    assert!(art.starts_with("/artwork/") && art.ends_with(".png"));

    let id = t["id"].as_i64().unwrap();
    let (s, l) = get(&e.app, &format!("/api/tracks/{id}/lyrics")).await;
    assert_eq!(s, StatusCode::OK);
    assert!(l["synced"].as_str().unwrap().contains("[00:02.00]World"));
    assert_eq!(l["plain"], "Hello\nWorld");

    // Artwork is served.
    let (s, h, body) = send(&e.app, Request::get(art).body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h[header::CONTENT_TYPE], "image/png");
    assert_eq!(body, PNG);

    let (_, lib) = get(&e.app, "/api/library").await;
    assert_eq!(lib["tracks"], 1);
    assert_eq!(lib["albums"], 1);
    assert_eq!(lib["formats"], json!(["wav"]));

    // A rescan changes nothing.
    let r = scanner::scan_library(&e.state).await.unwrap();
    assert_eq!((r.added, r.removed), (0, 0));
    assert_eq!(r.unchanged, 1);
}

// ---------------------------------------------------------------- streaming

#[tokio::test]
async fn stream_full_partial_and_unsatisfiable() {
    let e = scanned_env().await;
    let wav = tiny_wav();
    let uri = "/api/tracks/1/stream";

    let (s, h, body) = send(&e.app, Request::get(uri).body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h[header::ACCEPT_RANGES], "bytes");
    assert_eq!(h[header::CONTENT_TYPE], "audio/wav");
    assert_eq!(body, wav);

    let req = Request::get(uri).header(header::RANGE, "bytes=0-15").body(Body::empty()).unwrap();
    let (s, h, body) = send(&e.app, req).await;
    assert_eq!(s, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body.len(), 16);
    assert_eq!(body, &wav[..16]);
    assert_eq!(h[header::CONTENT_RANGE], format!("bytes 0-15/{}", wav.len()).as_str());
    assert_eq!(h[header::CONTENT_LENGTH], "16");

    let req = Request::get(uri).header(header::RANGE, "bytes=99999-").body(Body::empty()).unwrap();
    let (s, h, _) = send(&e.app, req).await;
    assert_eq!(s, StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(h[header::CONTENT_RANGE], format!("bytes */{}", wav.len()).as_str());

    let (s, _) = get(&e.app, "/api/tracks/999/stream").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

// ---------------------------------------------------------------- playlists

#[tokio::test]
async fn playlists_crud_reorder_and_preview_artworks() {
    let e = scanned_env().await;
    {
        let c = e.state.db.lock().unwrap();
        insert_track(&c, "x/two.mp3", "Two", "A", "B", 2000, "g", "mp3", 10.0, 5, 0);
        insert_track(&c, "x/three.mp3", "Three", "A", "B", 2000, "g", "mp3", 20.0, 6, 0);
    }
    let app = &e.app;

    // validation
    let (s, _) = call(app, Method::POST, "/api/playlists", Some(json!({ "name": "   " }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(app, Method::POST, "/api/playlists", Some(json!({ "name": "P", "trackIds": [4242] }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // create with the artwork-bearing scanned track (id 1)
    let (s, p) = call(
        app,
        Method::POST,
        "/api/playlists",
        Some(json!({ "name": "  Mix  ", "description": "d", "trackIds": [1] })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(p["name"], "Mix");
    assert_eq!(p["trackCount"], 1);
    let previews = p["previewArtworks"].as_array().unwrap();
    assert_eq!(previews.len(), 1);
    assert!(previews[0].as_str().unwrap().starts_with("/artwork/"));
    let pid = p["id"].as_i64().unwrap();

    // list + get
    let (_, l) = get(app, "/api/playlists").await;
    assert_eq!(l["playlists"].as_array().unwrap().len(), 1);
    assert_eq!(l["playlists"][0]["previewArtworks"].as_array().unwrap().len(), 1);
    let (s, g) = get(app, &format!("/api/playlists/{pid}")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(g["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(get(app, "/api/playlists/9999").await.0, StatusCode::NOT_FOUND);

    // patch
    let (s, p) = call(
        app,
        Method::PATCH,
        &format!("/api/playlists/{pid}"),
        Some(json!({ "name": "Renamed", "description": "new", "coverUrl": "/uploads/x.png" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!((p["name"].as_str(), p["description"].as_str()), (Some("Renamed"), Some("new")));
    assert_eq!(p["coverUrl"], "/uploads/x.png");
    let (_, p) = call(app, Method::PATCH, &format!("/api/playlists/{pid}"), Some(json!({ "coverUrl": null }))).await;
    assert_eq!(p["coverUrl"], "/uploads/x.png"); // null == "unchanged" for Option<Option<_>> via serde default
    let (s, _) = call(app, Method::PATCH, &format!("/api/playlists/{pid}"), Some(json!({ "name": "" }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(app, Method::PATCH, "/api/playlists/9999", Some(json!({ "name": "z" }))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // add tracks
    let (s, _) = call(app, Method::POST, &format!("/api/playlists/{pid}/tracks"), Some(json!({}))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, p) = call(app, Method::POST, &format!("/api/playlists/{pid}/tracks"), Some(json!({ "trackIds": [2, 3] }))).await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(p["trackCount"], 3);
    let (s, p) = call(app, Method::POST, &format!("/api/playlists/{pid}/tracks"), Some(json!({ "trackId": 2 }))).await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(p["trackCount"], 4);
    let entries: Vec<i64> = p["tracks"].as_array().unwrap().iter().map(|t| t["entryId"].as_i64().unwrap()).collect();
    assert_eq!(entries.len(), 4);
    assert!((p["durationSecs"].as_f64().unwrap() - (p["tracks"][0]["track"]["durationSecs"].as_f64().unwrap() + 10.0 + 20.0 + 10.0)).abs() < 1e-6);

    // reorder
    let rev: Vec<i64> = entries.iter().rev().cloned().collect();
    let (s, p) = call(app, Method::PUT, &format!("/api/playlists/{pid}/reorder"), Some(json!({ "entryIds": rev }))).await;
    assert_eq!(s, StatusCode::OK);
    let order: Vec<i64> = p["tracks"].as_array().unwrap().iter().map(|t| t["entryId"].as_i64().unwrap()).collect();
    assert_eq!(order, rev);
    let (s, _) = call(app, Method::PUT, &format!("/api/playlists/{pid}/reorder"), Some(json!({ "entryIds": [entries[0]] }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // remove entry renumbers positions
    let (s, p) = call(app, Method::DELETE, &format!("/api/playlists/{pid}/tracks/{}", rev[0]), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(p["trackCount"], 3);
    let positions: Vec<i64> = p["tracks"].as_array().unwrap().iter().map(|t| t["position"].as_i64().unwrap()).collect();
    assert_eq!(positions, vec![0, 1, 2]);
    let (s, _) = call(app, Method::DELETE, &format!("/api/playlists/{pid}/tracks/{}", rev[0]), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // delete playlist (cascade entries)
    let (s, d) = call(app, Method::DELETE, &format!("/api/playlists/{pid}"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(d["deleted"], true);
    assert_eq!(get(app, &format!("/api/playlists/{pid}")).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(app, Method::DELETE, &format!("/api/playlists/{pid}"), None).await.0, StatusCode::NOT_FOUND);
    let n: i64 = e.state.db.lock().unwrap().query_row("SELECT COUNT(*) FROM playlist_tracks", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
}

// ---------------------------------------------------------------- stats

#[tokio::test]
async fn stats_play_events_ranges_and_timezone_buckets() {
    let e = env();
    let (a, b) = {
        let c = e.state.db.lock().unwrap();
        (
            insert_track(&c, "a.mp3", "A", "Art1", "Alb1", 2000, "g", "mp3", 10.0, 1, 0),
            insert_track(&c, "b.mp3", "B", "Art2", "Alb2", 2000, "g", "mp3", 10.0, 2, 0),
        )
    };
    let now = db::now_secs();
    let yesterday_midnight = (now / 86400) * 86400 - 86400; // 00:00 UTC yesterday
    let off = 180; // JS offset for UTC-3: local = utc - 3h
    let local = |ts: i64| Utc.timestamp_opt(ts - off * 60, 0).unwrap();
    let wd = local(yesterday_midnight).weekday().num_days_from_monday() as usize;

    let post = |track: i64, at: i64, secs: f64, done: bool| {
        let app = e.app.clone();
        async move {
            call(
                &app,
                Method::POST,
                "/api/stats/play",
                Some(json!({ "trackId": track, "playedAt": at, "listenedSecs": secs, "completed": done, "tzOffsetMinutes": off })),
            )
            .await
        }
    };
    for (t, at, secs, done) in [
        (a, yesterday_midnight, 10.0, true),
        (a, yesterday_midnight + 60, 5.0, false),
        (b, yesterday_midnight + 2 * 3600, 7.0, true),
        (a, now - 40 * 86400, 3.0, true),
        (b, now - 100 * 86400, 2.0, false),
    ] {
        let (s, v) = post(t, at, secs, done).await;
        assert_eq!(s, StatusCode::CREATED);
        assert_eq!(v["ok"], true);
    }

    // validation
    let (s, _) = call(&e.app, Method::POST, "/api/stats/play", Some(json!({ "trackId": 9999 }))).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = call(&e.app, Method::POST, "/api/stats/play", Some(json!({ "trackId": a, "source": "" }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(get(&e.app, "/api/stats?range=bogus").await.0, StatusCode::BAD_REQUEST);

    // stored hour/dow honour the client's timezone (21:00 and 23:00 local)
    {
        let c = e.state.db.lock().unwrap();
        let hours: Vec<i64> = c
            .prepare("SELECT hour_of_day FROM play_events WHERE played_at >= ?1 ORDER BY played_at")
            .unwrap()
            .query_map([yesterday_midnight], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(hours, vec![21, 21, 23]);
        let pc: i64 = c.query_row("SELECT play_count FROM tracks WHERE id=?1", [a], |r| r.get(0)).unwrap();
        assert_eq!(pc, 3);
    }

    for (range, plays) in [("7d", 3), ("30d", 3), ("90d", 4), ("year", 5), ("all", 5)] {
        let (s, v) = get(&e.app, &format!("/api/stats?range={range}&tzOffsetMinutes={off}")).await;
        assert_eq!(s, StatusCode::OK, "{range}");
        assert_eq!(v["range"], range);
        assert_eq!(v["totals"]["plays"], plays, "{range} plays");
        assert_eq!(v["byHour"].as_array().unwrap().len(), 24);
        assert_eq!(v["byWeekday"].as_array().unwrap().len(), 7);
        let by_hour_sum: i64 = v["byHour"].as_array().unwrap().iter().map(|h| h["plays"].as_i64().unwrap()).sum();
        assert_eq!(by_hour_sum, plays);
    }

    let (_, v) = get(&e.app, &format!("/api/stats?range=7d&tzOffsetMinutes={off}")).await;
    assert_eq!(v["totals"]["completedPlays"], 2);
    assert!((v["totals"]["listenedSecs"].as_f64().unwrap() - 22.0).abs() < 1e-9);
    assert_eq!(v["totals"]["uniqueTracks"], 2);
    assert_eq!(v["byHour"][21]["plays"], 2);
    assert_eq!(v["byHour"][23]["plays"], 1);
    assert_eq!(v["byHour"][0]["plays"], 0);
    assert_eq!(v["byWeekday"][wd]["plays"], 3);
    assert_eq!(v["topTracks"][0]["trackId"], a);
    assert_eq!(v["topTracks"][0]["plays"], 2);
    assert_eq!(v["topTracks"][1]["trackId"], b);
    assert_eq!(v["topArtists"][0]["artist"], "Art1");
    assert_eq!(v["topAlbums"][0]["album"], "Alb1");
    assert_eq!(v["byDate"].as_array().unwrap().len(), 1);
    assert_eq!(v["byDate"][0]["date"], local(yesterday_midnight).format("%Y-%m-%d").to_string());
    assert_eq!(v["recentPlays"].as_array().unwrap().len(), 3);

    let (_, v) = get(&e.app, "/api/stats?range=all").await;
    assert_eq!(v["topTracks"][0]["trackId"], a);
    assert_eq!(v["topTracks"][0]["plays"], 3);
    assert_eq!(v["topTracks"][1]["plays"], 2);
    // default range is 30d
    let (_, v) = get(&e.app, "/api/stats").await;
    assert_eq!(v["range"], "30d");
    assert_eq!(v["totals"]["plays"], 3);
}

// ---------------------------------------------------------------- appearance / uploads

#[tokio::test]
async fn appearance_get_put_reset_and_validation() {
    let e = env();
    let app = &e.app;
    let (s, v) = get(app, "/api/appearance").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["siteName"], "Hitori");
    assert_eq!(v["theme"], "dark");

    let (s, v) = call(
        app,
        Method::PUT,
        "/api/appearance",
        Some(json!({ "siteName": "Mine", "accentColor": "#ff0000", "uiOpacity": 80, "theme": "light", "sidebarCollapsed": true, "publicBaseUrl": "https://x.test/" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["siteName"], "Mine");
    assert_eq!(v["publicBaseUrl"], "https://x.test");
    let (_, v) = get(app, "/api/appearance").await;
    assert_eq!(v["theme"], "light");
    assert_eq!(v["uiOpacity"], 80);
    assert_eq!(v["sidebarCollapsed"], true);
    assert_eq!(v["sidebarWidth"], 220); // untouched default preserved

    for bad in [
        json!({ "nope": 1 }),
        json!({ "theme": "neon" }),
        json!({ "uiOpacity": 10 }),
        json!({ "uiOpacity": "high" }),
        json!({ "sidebarWidth": 9999 }),
        json!({ "logoUrl": "javascript:alert(1)" }),
        json!({ "logoUrl": "/uploads/../etc/passwd" }),
        json!({ "publicBaseUrl": "ftp://x" }),
        json!({ "siteName": "a\u{0007}b" }),
        json!({ "siteName": "x".repeat(501) }),
        json!({ "sidebarCollapsed": "yes" }),
        json!([1, 2]),
    ] {
        let (s, _) = call(app, Method::PUT, "/api/appearance", Some(bad.clone())).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    // rejected writes changed nothing
    let (_, v) = get(app, "/api/appearance").await;
    assert_eq!(v["siteName"], "Mine");

    let (s, v) = call(app, Method::POST, "/api/appearance/reset", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["siteName"], "Hitori");
    let (_, v) = get(app, "/api/appearance").await;
    assert_eq!(v["theme"], "dark");
    assert_eq!(v["uiOpacity"], 94);
}

#[tokio::test]
async fn upload_logo_accepts_png_rejects_svg_and_garbage() {
    let e = env();
    let up = |bytes: Vec<u8>, ct: &str| {
        Request::builder()
            .method(Method::POST)
            .uri("/api/uploads/logo")
            .header(header::CONTENT_TYPE, ct.to_string())
            .body(Body::from(bytes))
            .unwrap()
    };

    let (s, _, body) = send(&e.app, up(PNG.to_vec(), "image/png")).await;
    assert_eq!(s, StatusCode::CREATED);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["kind"], "logo");
    assert_eq!(v["size"], PNG.len());
    let url = v["url"].as_str().unwrap().to_string();
    assert!(url.starts_with("/uploads/") && url.ends_with(".png"));
    let (s, h, served) = send(&e.app, Request::get(&url).body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h[header::CONTENT_TYPE], "image/png");
    assert_eq!(served, PNG);

    // the returned URL is usable in appearance
    let (s, _) = call(&e.app, Method::PUT, "/api/appearance", Some(json!({ "logoUrl": url }))).await;
    assert_eq!(s, StatusCode::OK);

    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#.to_vec();
    let (s, _, _) = send(&e.app, up(svg, "image/svg+xml")).await;
    assert_eq!(s, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (s, _, _) = send(&e.app, up(b"not an image at all".to_vec(), "image/png")).await;
    assert_eq!(s, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (s, _, _) = send(&e.app, up(Vec::new(), "image/png")).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, _, _) = send(
        &e.app,
        Request::builder().method(Method::POST).uri("/api/uploads/bogus").body(Body::from(PNG.to_vec())).unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // traversal in /uploads/{name} is refused
    assert_eq!(get(&e.app, "/uploads/not-a-uuid.png").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn upload_radio_accepts_png() {
    let e = env();
    let (s, _, body) = send(
        &e.app,
        Request::builder()
            .method(Method::POST)
            .uri("/api/uploads/radio")
            .header(header::CONTENT_TYPE, "image/png")
            .body(Body::from(PNG.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["kind"], "radio");
    assert_eq!(v["size"], PNG.len());
    let url = v["url"].as_str().unwrap().to_string();
    assert!(url.starts_with("/uploads/") && url.ends_with(".png"));

    let (s, h, served) = send(&e.app, Request::get(&url).body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h[header::CONTENT_TYPE], "image/png");
    assert_eq!(served, PNG);
}

// ---------------------------------------------------------------- sorting & filtering

#[tokio::test]
async fn tracks_sorting_filtering_and_paging() {
    let e = env();
    seed_sortable(&e);
    let app = &e.app;
    macro_rules! t { ($q:expr) => { async { titles(&get(&e.app, &format!("/api/tracks{}", $q)).await.1) } }; }

    assert_eq!(t!("?sort=title_asc").await, ["alpha", "Bravo", "Charlie"]);
    assert_eq!(t!("?sort=title_desc").await, ["Charlie", "Bravo", "alpha"]);
    assert_eq!(t!("?sort=plays_desc").await, ["Bravo", "Charlie", "alpha"]);
    assert_eq!(t!("?sort=plays_asc").await, ["alpha", "Charlie", "Bravo"]);
    assert_eq!(t!("?sort=year_asc").await, ["alpha", "Bravo", "Charlie"]);
    assert_eq!(t!("?sort=year_desc").await, ["Bravo", "Charlie", "alpha"]);
    assert_eq!(t!("?sort=duration_desc").await, ["alpha", "Bravo", "Charlie"]);
    assert_eq!(t!("?sort=duration_asc").await, ["Charlie", "Bravo", "alpha"]);
    assert_eq!(t!("?sort=added_desc").await, ["alpha", "Bravo", "Charlie"]);
    assert_eq!(t!("?sort=added_asc").await, ["Charlie", "Bravo", "alpha"]);
    assert_eq!(t!("?sort=artist_asc").await.first().unwrap(), "alpha");
    assert_eq!(t!("?sort=artist_desc").await.last().unwrap(), "alpha");
    assert_eq!(t!("?sort=album_asc").await.last().unwrap(), "alpha");
    assert_eq!(t!("?sort=random").await.len(), 3);
    assert_eq!(t!("").await, ["alpha", "Bravo", "Charlie"]); // default: album artist (Yan < Zed), album, track no, title

    // filters
    assert_eq!(t!("?genre=rock&sort=title_asc").await, ["Bravo", "Charlie"]);
    assert_eq!(t!("?format=FLAC").await, ["alpha"]);
    assert_eq!(t!("?artist=Zed&sort=title_asc").await, ["Bravo", "Charlie"]);
    assert_eq!(t!("?album=Beta%20Album").await, ["alpha"]);
    assert_eq!(t!("?albumArtist=Yan").await, ["alpha"]);
    assert_eq!(t!("?q=bravo").await, ["Bravo"]);
    assert_eq!(t!("?q=alpha&sort=title_asc").await, ["alpha", "Bravo", "Charlie"]); // title or album match
    assert_eq!(t!("?folder=Rock&sort=title_asc").await, ["Bravo", "Charlie"]);
    assert_eq!(t!("?folder=/Jazz/").await, ["alpha"]);
    assert_eq!(t!("?folder=Nope").await.len(), 0);
    assert_eq!(t!("?folder=").await.len(), 0); // nothing at the library root
    assert_eq!(t!("?genre=Rock&format=flac").await.len(), 0);

    // paging
    let (_, v) = get(app, "/api/tracks?sort=title_asc&limit=1&offset=1").await;
    assert_eq!(v["total"], 3);
    assert_eq!(v["limit"], 1);
    assert_eq!(v["offset"], 1);
    assert_eq!(titles(&v), ["Bravo"]);

    assert_eq!(get(app, "/api/tracks?sort=bogus").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(get(app, "/api/tracks/999").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn albums_artists_folders_sorting_and_filtering() {
    let e = env();
    seed_sortable(&e);
    let app = &e.app;
    let names = |v: &Value, key: &str, field: &str| -> Vec<String> {
        v[key].as_array().unwrap().iter().map(|x| x[field].as_str().unwrap().to_string()).collect()
    };

    // albums
    let (s, v) = get(app, "/api/albums").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(names(&v, "albums", "album"), ["Alpha Album", "Beta Album"]);
    assert_eq!(v["albums"][0]["trackCount"], 2);
    assert_eq!(v["albums"][0]["playCount"], 14);
    assert_eq!(v["albums"][0]["year"], 2001);
    assert!((v["albums"][0]["durationSecs"].as_f64().unwrap() - 300.0).abs() < 1e-9);
    for (q, want) in [
        ("sort=title_desc", ["Beta Album", "Alpha Album"]),
        ("sort=year_asc", ["Beta Album", "Alpha Album"]),
        ("sort=year_desc", ["Alpha Album", "Beta Album"]),
        ("sort=added_desc", ["Beta Album", "Alpha Album"]),
        ("sort=plays_desc", ["Alpha Album", "Beta Album"]),
        ("sort=tracks_desc", ["Alpha Album", "Beta Album"]),
        ("sort=artist_asc", ["Beta Album", "Alpha Album"]),
    ] {
        let (s, v) = get(app, &format!("/api/albums?{q}")).await;
        assert_eq!(s, StatusCode::OK, "{q}");
        assert_eq!(names(&v, "albums", "album"), want, "{q}");
    }
    let (_, v) = get(app, "/api/albums?q=beta").await;
    assert_eq!(names(&v, "albums", "album"), ["Beta Album"]);
    let (_, v) = get(app, "/api/albums?q=zed").await; // matches album artist
    assert_eq!(names(&v, "albums", "album"), ["Alpha Album"]);
    assert_eq!(get(app, "/api/albums?sort=bogus").await.0, StatusCode::BAD_REQUEST);

    // artists
    let (s, v) = get(app, "/api/artists").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(names(&v, "artists", "artist"), ["Yan", "Zed"]);
    assert_eq!(v["artists"][1]["trackCount"], 2);
    assert_eq!(v["artists"][1]["albumCount"], 1);
    for (q, want) in [
        ("sort=name_desc", ["Zed", "Yan"]),
        ("sort=tracks_desc", ["Zed", "Yan"]),
        ("sort=albums_desc", ["Yan", "Zed"]),
        ("sort=plays_desc", ["Zed", "Yan"]),
    ] {
        let (_, v) = get(app, &format!("/api/artists?{q}")).await;
        assert_eq!(names(&v, "artists", "artist"), want, "{q}");
    }
    let (_, v) = get(app, "/api/artists?q=ya").await;
    assert_eq!(names(&v, "artists", "artist"), ["Yan"]);
    assert_eq!(get(app, "/api/artists?sort=bogus").await.0, StatusCode::BAD_REQUEST);

    // folders
    let (s, v) = get(app, "/api/folders").await;
    assert_eq!(s, StatusCode::OK);
    let folders = v["folders"].as_array().unwrap();
    assert_eq!(folders.len(), 2);
    let jazz = folders.iter().find(|f| f["path"] == "Jazz").unwrap();
    assert_eq!((jazz["name"].as_str(), jazz["trackCount"].as_i64()), (Some("Jazz"), Some(1)));
    let rock = folders.iter().find(|f| f["path"] == "Rock").unwrap();
    assert_eq!(rock["trackCount"], 2);
    assert!((rock["durationSecs"].as_f64().unwrap() - 300.0).abs() < 1e-9);
}

#[tokio::test]
async fn albums_group_by_name_and_multi_artist_albums_share_artwork() {
    let e = env();
    let ids = {
        let c = e.state.db.lock().unwrap();
        let ids = vec![
            insert_track(&c, "Split/01.flac", "One", "Alpha", "Shared Album", 2020, "Rock", "flac", 30.0, 100, 1),
            insert_track(&c, "Split/02.flac", "Two", "Beta", "Shared Album", 2020, "Rock", "flac", 40.0, 200, 2),
            insert_track(&c, "Solo/01.flac", "Three", "Gamma", "Solo Album", 2021, "Pop", "flac", 50.0, 300, 3),
        ];
        // Blank album artists fall back to "Unknown Artist".
        c.execute("UPDATE tracks SET album_artist = '' WHERE title = 'Three'", []).unwrap();
        ids
    };

    // The multi-artist album is one row, credited to "Various Artists".
    let (s, v) = get(&e.app, "/api/albums?sort=title_asc").await;
    assert_eq!(s, StatusCode::OK);
    let albums = v["albums"].as_array().unwrap();
    assert_eq!(albums.len(), 2);
    assert_eq!(albums[0]["album"], "Shared Album");
    assert_eq!(albums[0]["albumArtist"], "Various Artists");
    assert_eq!(albums[0]["trackCount"], 2);
    assert_eq!(albums[0]["playCount"], 3);
    assert_eq!(albums[1]["album"], "Solo Album");
    assert_eq!(albums[1]["albumArtist"], "Unknown Artist");

    // Album detail works with the album name alone (albumArtist filter is not required).
    let (_, tracks) = get(&e.app, "/api/tracks?album=Shared%20Album&sort=default").await;
    assert_eq!(titles(&tracks), ["One", "Two"]);

    let (_, status) = get(&e.app, "/api/library").await;
    assert_eq!(status["albums"], 2);

    // Album-scoped artwork upload covers every track on the album, regardless of album artist.
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/tracks/{}/artwork?scope=album", ids[0]))
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(PNG.to_vec()))
        .unwrap();
    let (s, _, body) = send(&e.app, req).await;
    assert_eq!(s, StatusCode::OK);
    let uploaded: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(uploaded["updatedTracks"], 2);
    let art_url = uploaded["artworkUrl"].as_str().unwrap().to_string();
    let (_, other) = get(&e.app, &format!("/api/tracks/{}", ids[1])).await;
    assert_eq!(other["artworkUrl"], art_url);
}

// ---------------------------------------------------------------- cast / providers

#[tokio::test]
async fn cast_discover_unavailable_and_providers() {
    let e = env();
    let (s, v) = get(&e.app, "/api/cast/discover").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["available"], false);
    assert_eq!(v["receivers"], json!([]));

    let (s, v) = get(&e.app, "/api/providers").await;
    assert_eq!(s, StatusCode::OK);
    // Tool availability depends on the host running the tests, so only assert
    // the shape here; the test app deliberately points cast at a missing bridge.
    assert!(v["downloadsEnabled"].is_boolean());
    assert!(!v["providers"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn cast_disconnect_is_idempotent_and_keeps_pairing() {
    let e = env();
    let receiver = uuid::Uuid::new_v4().to_string();
    {
        let conn = e.state.db.lock().unwrap();
        db::set_setting(
            &conn,
            "castPaired",
            &json!([{ "id": receiver, "name": "Living Room" }]).to_string(),
        )
        .unwrap();
    }
    let pairing_before = {
        let conn = e.state.db.lock().unwrap();
        db::get_setting(&conn, "castPaired").unwrap()
    };

    for _ in 0..2 {
        let (s, v) = call(
            &e.app,
            Method::POST,
            "/api/cast/command",
            Some(json!({ "receiver": receiver, "command": "disconnect" })),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["disconnected"], true);
        assert_eq!(v["receiver"], receiver);
        assert_eq!(v["wasConnected"], false);
        assert_eq!(v["paired"][0]["id"], receiver);
        assert!(v["warning"].is_string());
    }

    let pairing_after = {
        let conn = e.state.db.lock().unwrap();
        db::get_setting(&conn, "castPaired").unwrap()
    };
    assert_eq!(pairing_before, pairing_after);

    assert_eq!(
        call(
            &e.app,
            Method::POST,
            "/api/cast/command",
            Some(json!({ "receiver": "not-a-uuid", "command": "disconnect" }))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &e.app,
            Method::POST,
            "/api/cast/command",
            Some(json!({ "receiver": receiver, "command": "explode" }))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

// ---------------------------------------------------------------- recognition, editing & file ops

#[test]
fn v1_to_v2_migration_adds_recognition_columns_and_preserves_rows() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE artworks (id INTEGER PRIMARY KEY AUTOINCREMENT, sha256 TEXT NOT NULL UNIQUE, ext TEXT NOT NULL, mime TEXT NOT NULL, size_bytes INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL);
         CREATE TABLE tracks (
            id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT NOT NULL UNIQUE, title TEXT NOT NULL,
            artist TEXT NOT NULL, album_artist TEXT NOT NULL, album TEXT NOT NULL,
            track_no INTEGER, disc_no INTEGER, year INTEGER, genre TEXT,
            duration_secs REAL NOT NULL DEFAULT 0, bitrate INTEGER, sample_rate INTEGER,
            format TEXT NOT NULL, size_bytes INTEGER NOT NULL, mtime_secs INTEGER NOT NULL,
            artwork_id INTEGER, artwork_source TEXT, artwork_checked_at INTEGER,
            lyrics_synced TEXT, lyrics_plain TEXT, lyrics_source TEXT, lyrics_checked_at INTEGER,
            play_count INTEGER NOT NULL DEFAULT 0, last_played_at INTEGER, added_at INTEGER NOT NULL
         );
         INSERT INTO tracks(path, title, artist, album_artist, album, format, size_bytes, mtime_secs, added_at)
         VALUES ('Legacy/Track.mp3', 'Legacy Song', 'Old Artist', 'Old Artist', 'Old Album', 'mp3', 123, 456, 789);
         PRAGMA user_version = 1;",
    )
    .unwrap();

    db::migrate(&conn).unwrap();
    db::migrate(&conn).unwrap(); // idempotent

    let uv: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(uv, db::SCHEMA_VERSION);

    let cols: Vec<String> = conn
        .prepare("PRAGMA table_info(tracks)")
        .unwrap()
        .query_map([], |r| r.get(1))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for expected in ["release_date", "mbid", "provider_source", "metadata_locked", "recognition_status"] {
        assert!(cols.iter().any(|c| c == expected), "missing migrated column {expected}");
    }

    let t = hitori::models::get_track(&conn, 1).unwrap();
    assert_eq!(t["title"], "Legacy Song");
    assert_eq!(t["metadataLocked"], false);
    assert_eq!(t["recognitionStatus"], "unmatched");
}

#[test]
fn recognition_query_cleaning_and_confidence_scoring() {
    use hitori::recognition::{build_search_query, clean_query_text, score_candidate, RecognitionCandidate};

    assert_eq!(
        clean_query_text("01 - Neon_Rain (Official Video) [FLAC]"),
        "Neon Rain"
    );
    assert_eq!(
        build_search_query("02 - Midnight Pulse (Lyrics)", "Artist X", "Some Album"),
        "Artist X Midnight Pulse"
    );
    assert_eq!(
        build_search_query("Artist X - Midnight Pulse", "Artist X", "Unknown Album"),
        "Artist X - Midnight Pulse"
    );

    let good = RecognitionCandidate {
        provider: "itunes".into(),
        provider_id: "1".into(),
        title: "Midnight City".into(),
        artist: "M83".into(),
        album_artist: Some("M83".into()),
        album: "Hurry Up, We're Dreaming".into(),
        release_date: Some("2011-10-18".into()),
        year: Some(2011),
        track_no: Some(2),
        disc_no: Some(1),
        genre: Some("Electronic".into()),
        duration_secs: Some(243.5),
        artwork_url: None,
        score: 0.0,
        duration_diff_secs: None,
    };
    let bad = RecognitionCandidate {
        title: "Completely Different Song".into(),
        artist: "Wrong Band".into(),
        duration_secs: Some(90.0),
        ..good.clone()
    };
    let good_score = score_candidate("Midnight City", "M83", "Hurry Up, We're Dreaming", Some(244.0), &good);
    let bad_score = score_candidate("Midnight City", "M83", "Hurry Up, We're Dreaming", Some(244.0), &bad);
    assert!(good_score >= 0.90, "expected >=0.90 got {good_score}");
    assert!(bad_score < 0.45, "expected <0.45 got {bad_score}");
}

#[tokio::test]
async fn manual_patch_updates_all_fields_locks_metadata_and_survives_rescan() {
    let e = scanned_env().await;
    let (s, patched) = call(
        &e.app,
        Method::PATCH,
        "/api/tracks/1",
        Some(json!({
            "title": "Edited Song",
            "artist": "Edited Artist",
            "albumArtist": "Edited Album Artist",
            "album": "Edited Album",
            "releaseDate": "2024-05-17",
            "trackNo": 4,
            "discNo": 2,
            "genre": "Synthwave",
            "lyricsSynced": "[00:05.00]Neon sky\n"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(patched["fileTagsWritten"], false);
    let t = &patched["track"];
    assert_eq!(t["title"], "Edited Song");
    assert_eq!(t["artist"], "Edited Artist");
    assert_eq!(t["albumArtist"], "Edited Album Artist");
    assert_eq!(t["album"], "Edited Album");
    assert_eq!(t["releaseDate"], "2024-05-17");
    assert_eq!(t["year"], 2024);
    assert_eq!(t["trackNo"], 4);
    assert_eq!(t["discNo"], 2);
    assert_eq!(t["genre"], "Synthwave");
    assert_eq!(t["providerSource"], "manual");
    assert_eq!(t["recognitionStatus"], "manual");
    assert_eq!(t["metadataLocked"], true);
    assert_eq!(t["lyricsSource"], "manual");
    assert_eq!(t["hasLyrics"], true);

    // Modify file on disk (change size_bytes) and rescan: locked metadata MUST survive.
    let wav_path = e.lib.path().join("Album One/01 - Song.wav");
    let mut bytes = std::fs::read(&wav_path).unwrap();
    bytes.extend_from_slice(&[0u8; 32]);
    std::fs::write(&wav_path, bytes).unwrap();

    let r = scanner::scan_library(&e.state).await.unwrap();
    assert_eq!(r.updated, 1);

    let (_, after) = get(&e.app, "/api/tracks/1").await;
    assert_eq!(after["title"], "Edited Song");
    assert_eq!(after["artist"], "Edited Artist");
    assert_eq!(after["releaseDate"], "2024-05-17");
    assert_eq!(after["year"], 2024);
    assert_eq!(after["genre"], "Synthwave");
    assert_eq!(after["metadataLocked"], true);
}

#[tokio::test]
async fn custom_artwork_upload_supports_album_scope_rejects_invalid_and_clears() {
    let e = scanned_env().await;
    let tid2 = {
        let c = e.state.db.lock().unwrap();
        insert_track(&c, "Album One/02 - Second.wav", "Second", "Unknown Artist", "Album One", 2024, "Synth", "wav", 10.0, 2, 0)
    };
    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/tracks/1/artwork?scope=album")
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(PNG.to_vec()))
        .unwrap();
    let (s, _, body) = send(&e.app, req).await;
    assert_eq!(s, StatusCode::OK);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["updatedTracks"], 2);
    let art_url = v["artworkUrl"].as_str().unwrap().to_string();

    let (_, t2) = get(&e.app, &format!("/api/tracks/{tid2}")).await;
    assert_eq!(t2["artworkUrl"], art_url);
    assert_eq!(t2["artworkSource"], "custom");
    assert_eq!(t2["metadataLocked"], true);

    let bad = Request::builder()
        .method(Method::POST)
        .uri("/api/tracks/1/artwork")
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(b"not an image".to_vec()))
        .unwrap();
    assert_eq!(send(&e.app, bad).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let (s, del) = call(&e.app, Method::DELETE, "/api/tracks/1/artwork?scope=album", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(del["updatedTracks"], 2);
    assert!(del["track"]["artworkUrl"].is_null());
    assert!(get(&e.app, &format!("/api/tracks/{tid2}")).await.1["artworkUrl"].is_null());
}

#[tokio::test]
async fn lofty_write_tags_and_artwork_roundtrip_on_wav() {
    use lofty::{file::TaggedFileExt, tag::{Accessor, ItemKey}};

    let e = scanned_env().await;
    let art_req = Request::builder()
        .method(Method::POST)
        .uri("/api/tracks/1/artwork?writeFileTags=true")
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(PNG.to_vec()))
        .unwrap();
    let (s, _, body) = send(&e.app, art_req).await;
    assert_eq!(s, StatusCode::OK);
    let art_v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(art_v["fileTagsWritten"], true);

    let (s, v) = call(
        &e.app,
        Method::PATCH,
        "/api/tracks/1",
        Some(json!({
            "title": "Embedded Title",
            "artist": "Embedded Artist",
            "albumArtist": "Embedded AA",
            "album": "Embedded Album",
            "releaseDate": "2023-11-02",
            "trackNo": 3,
            "discNo": 1,
            "genre": "Ambient",
            "lyricsSynced": "[00:01.00]Wave line",
            "writeFileTags": true
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["fileTagsWritten"], true);

    let tf = lofty::read_from_path(e.lib.path().join("Album One/01 - Song.wav")).unwrap();
    let tag = tf.primary_tag().expect("WAV file should have ID3v2 primary tag");
    assert_eq!(tag.title().as_deref(), Some("Embedded Title"));
    assert_eq!(tag.artist().as_deref(), Some("Embedded Artist"));
    assert_eq!(tag.album().as_deref(), Some("Embedded Album"));
    assert_eq!(tag.get_string(&ItemKey::AlbumArtist), Some("Embedded AA"));
    assert_eq!(tag.track(), Some(3));
    assert_eq!(tag.genre().as_deref(), Some("Ambient"));
    assert_eq!(tag.get_string(&ItemKey::ReleaseDate), Some("2023-11-02"));
    assert_eq!(tag.get_string(&ItemKey::Lyrics), Some("[00:01.00]Wave line"));
    assert_eq!(tag.pictures().len(), 1);
}

#[tokio::test]
async fn organize_preview_move_sidecars_prune_and_safety_guards() {
    let e = env();
    let loose_dir = e.lib.path().join("Unsorted");
    std::fs::create_dir_all(&loose_dir).unwrap();
    std::fs::write(loose_dir.join("raw_song.wav"), tiny_wav()).unwrap();
    std::fs::write(loose_dir.join("raw_song.lrc"), LRC).unwrap();
    scanner::scan_library(&e.state).await.unwrap();

    call(
        &e.app,
        Method::PATCH,
        "/api/tracks/1",
        Some(json!({
            "title": "Neon Rain",
            "artist": "Midnight Pulse",
            "albumArtist": "Midnight Pulse",
            "album": "Glass Horizon",
            "trackNo": 1
        })),
    )
    .await;

    let (s, prev) = call(&e.app, Method::POST, "/api/tracks/1/organize/preview", Some(json!({}))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(prev["fromRelPath"], "Unsorted/raw_song.wav");
    assert_eq!(prev["toRelPath"], "Midnight Pulse/Glass Horizon/01 - Neon Rain.wav");
    assert_eq!(prev["unchanged"], false);
    assert_eq!(prev["collision"], false);
    assert_eq!(prev["writable"], true);
    assert_eq!(prev["sidecars"], json!(["Unsorted/raw_song.lrc"]));

    // Traversal attempts must return 400
    let (s, _) = call(
        &e.app,
        Method::POST,
        "/api/tracks/1/organize/preview",
        Some(json!({ "targetFolder": "../outside" })),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = call(
        &e.app,
        Method::POST,
        "/api/tracks/1/organize/preview",
        Some(json!({ "fileName": "sub/escape" })),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (s, moved) = call(&e.app, Method::POST, "/api/tracks/1/organize", Some(json!({}))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(moved["moved"], true);
    assert_eq!(moved["toRelPath"], "Midnight Pulse/Glass Horizon/01 - Neon Rain.wav");
    assert_eq!(
        moved["sidecarsMoved"],
        json!(["Midnight Pulse/Glass Horizon/01 - Neon Rain.lrc"])
    );
    assert!(e.lib.path().join("Midnight Pulse/Glass Horizon/01 - Neon Rain.wav").is_file());
    assert!(e.lib.path().join("Midnight Pulse/Glass Horizon/01 - Neon Rain.lrc").is_file());
    assert!(!loose_dir.exists(), "empty parent folder should be pruned");
    assert_eq!(
        moved["track"]["relPath"],
        "Midnight Pulse/Glass Horizon/01 - Neon Rain.wav"
    );

    // Collision guard returns 409
    let collide_dir = e.lib.path().join("Collide");
    std::fs::create_dir_all(&collide_dir).unwrap();
    std::fs::write(collide_dir.join("Existing.wav"), tiny_wav()).unwrap();
    let (s, col_prev) = call(
        &e.app,
        Method::POST,
        "/api/tracks/1/organize/preview",
        Some(json!({ "targetFolder": "Collide", "fileName": "Existing" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(col_prev["collision"], true);
    let (s, _) = call(
        &e.app,
        Method::POST,
        "/api/tracks/1/organize",
        Some(json!({ "targetFolder": "Collide", "fileName": "Existing" })),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
}

#[tokio::test]
async fn batch_organize_dry_run_and_execute_with_collision_detection() {
    let e = env();
    std::fs::write(e.lib.path().join("a.wav"), tiny_wav()).unwrap();
    std::fs::write(e.lib.path().join("b.wav"), tiny_wav()).unwrap();
    scanner::scan_library(&e.state).await.unwrap();

    call(
        &e.app,
        Method::PATCH,
        "/api/tracks/1",
        Some(json!({ "albumArtist": "AA", "album": "Alb", "title": "First", "trackNo": 1 })),
    )
    .await;
    call(
        &e.app,
        Method::PATCH,
        "/api/tracks/2",
        Some(json!({ "albumArtist": "AA", "album": "Alb", "title": "Second", "trackNo": 2 })),
    )
    .await;

    let (s, dry) = call(
        &e.app,
        Method::POST,
        "/api/tracks/organize/batch",
        Some(json!({ "trackIds": [1, 2], "dryRun": true })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(dry["dryRun"], true);
    assert_eq!(dry["collisionCount"], 0);
    assert_eq!(dry["items"].as_array().unwrap().len(), 2);

    let (s, exec) = call(
        &e.app,
        Method::POST,
        "/api/tracks/organize/batch",
        Some(json!({ "trackIds": [1, 2], "dryRun": false })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(exec["movedCount"], 2);
    assert!(e.lib.path().join("AA/Alb/01 - First.wav").is_file());
    assert!(e.lib.path().join("AA/Alb/02 - Second.wav").is_file());
}

#[tokio::test]
async fn settings_phase2_fields_and_validation() {
    let e = env();
    let (s, defs) = get(&e.app, "/api/settings").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(defs["autoRecognize"], false);
    assert_eq!(defs["writeTagsToFiles"], false);
    assert_eq!(defs["organizeTemplate"], "{albumArtist}/{album}/{trackNo:02} - {title}");
    assert_eq!(defs["pruneEmptyDirs"], true);

    let (s, updated) = call(
        &e.app,
        Method::PUT,
        "/api/settings",
        Some(json!({
            "autoRecognize": true,
            "writeTagsToFiles": true,
            "organizeTemplate": "{artist}/{year} - {album}/{trackNo:02} - {title}",
            "pruneEmptyDirs": false
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(updated["autoRecognize"], true);
    assert_eq!(updated["writeTagsToFiles"], true);
    assert_eq!(updated["organizeTemplate"], "{artist}/{year} - {album}/{trackNo:02} - {title}");
    assert_eq!(updated["pruneEmptyDirs"], false);

    assert_eq!(
        call(&e.app, Method::PUT, "/api/settings", Some(json!({ "organizeTemplate": "../bad" }))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&e.app, Method::PUT, "/api/settings", Some(json!({ "autoRecognize": "yes" }))).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn providers_toggle_and_synthetic_match_workflow() {
    let e = scanned_env().await;

    let (s, lib) = get(&e.app, "/api/library").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(lib["libraryWritable"], true);
    assert_eq!(lib["unmatchedTracks"], 1);

    let (s, provs) = get(&e.app, "/api/providers").await;
    assert_eq!(s, StatusCode::OK);
    let ids: Vec<&str> = provs["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    for expected in ["local-library", "musicbrainz", "itunes", "deezer", "lrclib", "obscura-browser"] {
        assert!(ids.contains(&expected), "missing provider {expected}");
    }

    let (s, tog) = call(
        &e.app,
        Method::PUT,
        "/api/providers/deezer",
        Some(json!({ "enabled": false })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(tog["provider"]["enabled"], false);
    assert_eq!(
        call(&e.app, Method::PUT, "/api/providers/local-library", Some(json!({ "enabled": false }))).await.0,
        StatusCode::BAD_REQUEST
    );
    let (s, obs_tog) = call(
        &e.app,
        Method::PUT,
        "/api/providers/obscura-browser",
        Some(json!({ "enabled": true })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(obs_tog["provider"]["enabled"], true);

    let (s, st) = get(&e.app, "/api/recognition/status").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(st["running"], false);

    let (s, matched) = call(
        &e.app,
        Method::POST,
        "/api/tracks/1/match",
        Some(json!({
            "candidate": {
                "provider": "musicbrainz",
                "providerId": "mbid-1234",
                "title": "Matched Song",
                "artist": "Matched Artist",
                "albumArtist": "Matched Artist",
                "album": "Matched Album",
                "releaseDate": "2022-09-10",
                "year": 2022,
                "trackNo": 5,
                "discNo": 1,
                "genre": "Electronic",
                "durationSecs": 120.0,
                "artworkUrl": null,
                "score": 0.98,
                "durationDiffSecs": 0.0
            },
            "applyMetadata": true,
            "applyArtwork": false,
            "fetchLyrics": false,
            "writeFileTags": true,
            "organizeFile": true,
            "lockMetadata": true
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(matched["fileTagsWritten"], true);
    assert_eq!(matched["movedTo"], "Matched Artist/Matched Album/05 - Matched Song.wav");
    assert_eq!(matched["track"]["mbid"], "mbid-1234");
    assert_eq!(matched["track"]["providerSource"], "musicbrainz");
    assert_eq!(matched["track"]["recognitionStatus"], "matched");
    assert_eq!(matched["track"]["metadataLocked"], true);
}

// ---------------------------------------------------------------- obscura web search & downloads

#[test]
fn v2_to_v3_migration_creates_download_jobs_idempotently() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    db::migrate(&conn).unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='download_jobs'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
    let uv: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(uv, db::SCHEMA_VERSION);
    db::migrate(&conn).unwrap();
}

#[test]
fn obscura_eval_parsers_extract_youtube_and_spotify_results() {
    use hitori::obscura::{build_spotify_search_url, parse_duration_str, parse_spotify_eval, parse_youtube_eval};

    assert_eq!(
        build_spotify_search_url("Daft Punk Around the World"),
        "https://open.spotify.com/search/Daft%20Punk%20Around%20the%20World/tracks"
    );
    assert_eq!(
        build_spotify_search_url("AC/DC"),
        "https://open.spotify.com/search/AC%2FDC/tracks"
    );

    assert_eq!(parse_duration_str("4:02"), Some(242.0));
    assert_eq!(parse_duration_str("1:02:03"), Some(3723.0));
    assert_eq!(parse_duration_str("bad"), None);

    let yt = parse_youtube_eval(&json!({
        "available": true,
        "items": [
            {
                "id": "K0HSD_i2DvA",
                "title": "Daft Punk - Around The World",
                "channel": "Daft Punk",
                "durationText": "4:02",
                "published": "14 years ago",
                "thumbnailUrl": "https://i.ytimg.com/vi/K0HSD_i2DvA/hq720.jpg"
            },
            {
                "id": "bad",
                "title": "Ignored"
            }
        ]
    }));
    assert_eq!(yt.len(), 1);
    assert_eq!(yt[0].source, "youtube");
    assert_eq!(yt[0].downloader, "yt-dlp");
    assert_eq!(yt[0].url, "https://www.youtube.com/watch?v=K0HSD_i2DvA");
    assert_eq!(yt[0].duration_secs, Some(242.0));

    let sp = parse_spotify_eval(&json!({
        "available": true,
        "items": [
            {
                "id": "1pKYYY0dkg23sQQXi0Q5zN",
                "title": "Around the World",
                "artist": "Daft Punk",
                "album": "Homework",
                "durationText": "7:09",
                "thumbnailUrl": "https://i.scdn.co/image/ab67616d000048518ac778cc7d88779f74d33311",
                "explicit": false
            },
            {
                "id": "short",
                "title": "Skip Me"
            }
        ]
    }));
    assert_eq!(sp.len(), 1);
    assert_eq!(sp[0].source, "spotify");
    assert_eq!(sp[0].downloader, "spotdl");
    assert_eq!(sp[0].url, "https://open.spotify.com/track/1pKYYY0dkg23sQQXi0Q5zN");
    assert_eq!(
        sp[0].thumbnail_url.as_deref(),
        Some("https://i.scdn.co/image/ab67616d0000b2738ac778cc7d88779f74d33311")
    );
    assert_eq!(sp[0].duration_secs, Some(429.0));
}

#[test]
fn download_url_validators_accept_valid_and_reject_unsafe_urls() {
    use hitori::downloads::{validate_spotify_track_url, validate_youtube_url};

    assert_eq!(
        validate_youtube_url("https://youtu.be/K0HSD_i2DvA?t=12"),
        Some("https://www.youtube.com/watch?v=K0HSD_i2DvA".to_string())
    );
    assert_eq!(
        validate_youtube_url("https://music.youtube.com/watch?v=K0HSD_i2DvA"),
        Some("https://www.youtube.com/watch?v=K0HSD_i2DvA".to_string())
    );
    assert_eq!(validate_youtube_url("https://evil.example/watch?v=K0HSD_i2DvA"), None);
    assert_eq!(validate_youtube_url("--exec=whoami"), None);

    assert_eq!(
        validate_spotify_track_url("https://open.spotify.com/track/1pKYYY0dkg23sQQXi0Q5zN?si=abc"),
        Some("https://open.spotify.com/track/1pKYYY0dkg23sQQXi0Q5zN".to_string())
    );
    assert_eq!(
        validate_spotify_track_url("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"),
        None
    );
    assert_eq!(validate_spotify_track_url("javascript:alert(1)"), None);
}

#[test]
fn ytdlp_info_json_parser_extracts_structured_and_split_metadata() {
    use hitori::downloads::parse_ytdlp_info_json;

    let structured = parse_ytdlp_info_json(
        &json!({
            "track": "Neon Rain",
            "artist": "Midnight Pulse",
            "album": "Glass Horizon",
            "release_date": "20240517",
            "track_number": 3,
            "genre": "Synthwave",
            "thumbnail": "https://img.example/cover.jpg"
        }),
        "Fallback",
        "Fallback Artist",
        None,
        None,
    );
    assert_eq!(structured.title, "Neon Rain");
    assert_eq!(structured.artist, "Midnight Pulse");
    assert_eq!(structured.album, "Glass Horizon");
    assert_eq!(structured.release_date.as_deref(), Some("2024-05-17"));
    assert_eq!(structured.year, Some(2024));
    assert_eq!(structured.track_no, Some(3));

    let video_style = parse_ytdlp_info_json(
        &json!({
            "title": "M83 - Midnight City (Official Video)",
            "uploader": "M83 - Topic",
            "upload_date": "20111018"
        }),
        "Fallback",
        "M83",
        None,
        None,
    );
    assert_eq!(video_style.artist, "M83");
    assert_eq!(video_style.title, "Midnight City");
    assert_eq!(video_style.release_date.as_deref(), Some("2011-10-18"));
}

#[tokio::test]
async fn downloads_api_validation_tools_and_providers() {
    let e = env();

    let (s, tools) = get(&e.app, "/api/acquisition/tools").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(tools["libraryWritable"], true);
    assert!(tools.get("obscura").is_some());
    assert!(tools.get("ytdlp").is_some());
    assert!(tools.get("spotdl").is_some());

    let (s, prov) = get(&e.app, "/api/providers").await;
    assert_eq!(s, StatusCode::OK);
    let ids: Vec<&str> = prov["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"obscura-browser"));
    assert!(ids.contains(&"yt-dlp"));
    assert!(ids.contains(&"spotdl"));

    // Invalid URL / format -> 400
    assert_eq!(
        call(
            &e.app,
            Method::POST,
            "/api/downloads",
            Some(json!({
                "source": "youtube",
                "url": "https://notyoutube.invalid/watch?v=123",
                "title": "Bad"
            }))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &e.app,
            Method::POST,
            "/api/downloads",
            Some(json!({
                "source": "youtube",
                "url": "https://www.youtube.com/watch?v=K0HSD_i2DvA",
                "title": "Around the World",
                "audioFormat": "exe"
            }))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Seed a completed and an active download job in DB to test GET / DELETE
    {
        let conn = e.state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO download_jobs(id,source,downloader,source_url,source_title,status,created_at,updated_at)
             VALUES ('job-done','youtube','yt-dlp','https://www.youtube.com/watch?v=K0HSD_i2DvA','Done','completed',10,10)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO download_jobs(id,source,downloader,source_url,source_title,status,created_at,updated_at)
             VALUES ('job-run','spotify','spotdl','https://open.spotify.com/track/1pKYYY0dkg23sQQXi0Q5zN','Run','downloading',11,11)",
            [],
        )
        .unwrap();
    }
    let (s, list) = get(&e.app, "/api/downloads").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list["jobs"].as_array().unwrap().len(), 2);
    assert_eq!(call(&e.app, Method::DELETE, "/api/downloads/job-run", None).await.0, StatusCode::CONFLICT);
    assert_eq!(call(&e.app, Method::DELETE, "/api/downloads/job-done", None).await.0, StatusCode::OK);
}

#[tokio::test]
async fn settings_acquisition_and_masked_spotify_secret() {
    let e = env();
    let (s, defs) = get(&e.app, "/api/settings").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(defs["downloadFormat"], "mp3");
    assert_eq!(defs["autoMatchDownloads"], true);
    assert_eq!(defs["organizeDownloads"], true);
    assert_eq!(defs["hasSpotifyClientSecret"], false);

    let (s, upd) = call(
        &e.app,
        Method::PUT,
        "/api/settings",
        Some(json!({
            "downloadFormat": "flac",
            "autoMatchDownloads": false,
            "organizeDownloads": false,
            "spotifyClientId": "cid-123",
            "spotifyClientSecret": "super-secret-value"
        })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(upd["downloadFormat"], "flac");
    assert_eq!(upd["autoMatchDownloads"], false);
    assert_eq!(upd["organizeDownloads"], false);
    assert_eq!(upd["spotifyClientId"], "cid-123");
    assert_eq!(upd["hasSpotifyClientSecret"], true);
    assert!(upd.get("spotifyClientSecret").is_none());

    assert_eq!(
        call(&e.app, Method::PUT, "/api/settings", Some(json!({ "downloadFormat": "aac" })))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
}

// ----------------------------- SMB library source -----------------------------

#[test]
fn smb_path_normalisation_rejects_traversal_and_converts_separators() {
    use hitori::storage::{normalize_rel, normalize_smb_path, normalize_smb_rel, smb_join, to_wire};

    assert_eq!(normalize_smb_path("/FLAC\\Albums/").unwrap(), "FLAC/Albums");
    assert_eq!(normalize_smb_path("  //a///b// ").unwrap(), "a/b");
    assert_eq!(normalize_smb_path("").unwrap(), "");
    assert_eq!(normalize_smb_path(".").unwrap(), "");
    assert!(normalize_smb_path("../etc").is_err());
    assert!(normalize_smb_path("a/../../b").is_err());
    assert!(normalize_smb_path("a/\u{1}b").is_err());

    assert_eq!(normalize_rel("Album/01 - Song.flac").unwrap(), "Album/01 - Song.flac");
    assert!(normalize_rel("../escape.mp3").is_err());
    assert!(normalize_rel("/abs.mp3").is_err());
    assert!(normalize_rel("C:/x.mp3").is_err());
    assert!(normalize_rel("a\\b.mp3").is_err());

    assert_eq!(to_wire("Album/01.flac"), "Album\\01.flac");

    assert_eq!(smb_join("", "My Music/SciAdv"), "My Music/SciAdv");
    assert_eq!(smb_join("Media/FLAC", "Artist/01.flac"), "Media/FLAC/Artist/01.flac");
    assert_eq!(smb_join("Media/FLAC", ""), "Media/FLAC");
    assert_eq!(
        normalize_smb_rel("Coldplay\\A Head Full of Dreams\\05.mp3").unwrap(),
        "Coldplay\\A Head Full of Dreams\\05.mp3"
    );
    assert_eq!(
        normalize_smb_rel("My Music/01 Song .mp3").unwrap(),
        "My Music/01 Song .mp3"
    );
    assert!(normalize_smb_rel("../escape.mp3").is_err());
    assert!(normalize_smb_rel("/abs.mp3").is_err());
    assert!(normalize_smb_rel("a//b.mp3").is_err());
}

#[tokio::test]
async fn library_source_crud_password_privacy_and_validation() {
    let e = env();

    let (s, src) = get(&e.app, "/api/library/source").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(src["mode"], "local");
    assert_eq!(src["envConfigured"], false);
    assert_eq!(src["smb"]["hasPassword"], false);
    assert!(src["smb"].get("password").is_none());

    // Missing share / invalid mode / traversal are rejected.
    assert_eq!(
        call(&e.app, Method::PUT, "/api/library/source", Some(json!({ "mode": "smb", "smb": { "host": "127.0.0.1" } }))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&e.app, Method::PUT, "/api/library/source", Some(json!({ "mode": "cloud" }))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &e.app,
            Method::PUT,
            "/api/library/source",
            Some(json!({ "mode": "smb", "autoScan": false, "smb": {
                "host": "127.0.0.1", "port": 1, "share": "Music", "path": "../escape"
            }}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Save with a password: path is normalised, the secret never appears in responses.
    let (s, saved) = call(
        &e.app,
        Method::PUT,
        "/api/library/source",
        Some(json!({ "mode": "smb", "autoScan": false, "smb": {
            "host": "127.0.0.1", "port": 1, "share": "Music", "path": "/FLAC\\Sub/",
            "username": "hitori", "password": "s3cret", "domain": "WORKGROUP"
        }})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(saved["mode"], "smb");
    assert_eq!(saved["smb"]["path"], "FLAC/Sub");
    assert_eq!(saved["smb"]["hasPassword"], true);
    assert_eq!(saved["smb"]["username"], "hitori");
    assert_eq!(saved["scanStarted"], false);
    assert!(!saved.to_string().contains("s3cret"));

    let (_, got) = get(&e.app, "/api/library/source").await;
    assert_eq!(got["smb"]["path"], "FLAC/Sub");
    assert_eq!(got["smb"]["hasPassword"], true);
    assert!(!got.to_string().contains("s3cret"));

    // Password lives in its own settings key; the JSON source never embeds it.
    {
        let conn = e.state.db.lock().unwrap();
        assert_eq!(db::get_setting(&conn, "librarySmbPassword").as_deref(), Some("s3cret"));
        let raw = db::get_setting(&conn, "librarySource").unwrap();
        assert!(!raw.contains("s3cret"));
        assert!(!raw.contains("password"));
    }

    // Omitting the password preserves the saved one.
    let (s, kept) = call(
        &e.app,
        Method::PUT,
        "/api/library/source",
        Some(json!({ "mode": "smb", "autoScan": false, "smb": {
            "host": "127.0.0.1", "port": 1, "share": "Music", "path": "FLAC/Sub"
        }})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(kept["smb"]["hasPassword"], true);

    // clearPassword removes it; guest also drops credentials.
    let (s, cleared) = call(
        &e.app,
        Method::PUT,
        "/api/library/source",
        Some(json!({ "mode": "smb", "autoScan": false, "smb": { "clearPassword": true } })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(cleared["smb"]["hasPassword"], false);

    let (s, guest) = call(
        &e.app,
        Method::PUT,
        "/api/library/source",
        Some(json!({ "mode": "smb", "autoScan": false, "smb": {
            "password": "again", "username": "someone", "guest": true
        }})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(guest["smb"]["guest"], true);
    assert_eq!(guest["smb"]["hasPassword"], false);
    assert_eq!(guest["smb"]["username"], "");

    // Back to local, then verify GET /api/library exposes mode/error fields.
    let (s, local) = call(
        &e.app,
        Method::PUT,
        "/api/library/source",
        Some(json!({ "mode": "local", "autoScan": false })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(local["mode"], "local");

    let (s, lib) = get(&e.app, "/api/library").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(lib["libraryMode"], "local");
    assert!(lib.get("libraryError").is_some());
}

#[tokio::test]
async fn smb_test_and_browse_validation() {
    let e = env();

    assert_eq!(
        call(&e.app, Method::POST, "/api/library/smb/test", Some(json!({}))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&e.app, Method::POST, "/api/library/smb/test", Some(json!({ "host": "  " }))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&e.app, Method::POST, "/api/library/smb/test", Some(json!({ "host": "nas", "port": 0 }))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&e.app, Method::POST, "/api/library/smb/test", Some(json!({ "host": "nas", "port": 70000 }))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&e.app, Method::POST, "/api/library/smb/test", Some(json!({ "host": "nas", "path": ".." }))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&e.app, Method::POST, "/api/library/smb/browse", Some(json!({}))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&e.app, Method::POST, "/api/library/smb/browse", Some(json!({ "host": "nas", "port": 0 }))).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[test]
fn storage_env_defaults_and_db_precedence() {
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let data = tempfile::tempdir().unwrap();
    let keys = [
        "HITORI_DATA", "HITORI_SMB_HOST", "HITORI_SMB_PORT", "HITORI_SMB_SHARE", "HITORI_SMB_PATH",
        "HITORI_SMB_USERNAME", "HITORI_SMB_PASSWORD", "HITORI_SMB_DOMAIN", "HITORI_SMB_GUEST",
    ];
    let saved: Vec<(&str, Option<String>)> = keys.iter().map(|k| (*k, std::env::var(k).ok())).collect();

    std::env::set_var("HITORI_DATA", data.path());
    std::env::set_var("HITORI_SMB_HOST", "env-nas.local");
    std::env::set_var("HITORI_SMB_PORT", "1445");
    std::env::set_var("HITORI_SMB_SHARE", "EnvShare");
    std::env::set_var("HITORI_SMB_PATH", "/Music\\EnvLib/");
    std::env::set_var("HITORI_SMB_USERNAME", "env-user");
    std::env::set_var("HITORI_SMB_PASSWORD", "env-pass");
    std::env::set_var("HITORI_SMB_DOMAIN", "ENVDOM");
    std::env::set_var("HITORI_SMB_GUEST", "false");

    let result = std::panic::catch_unwind(|| {
        use hitori::storage::LibraryMode;
        let cfg = Config::from_env();
        assert_eq!(cfg.smb_host.as_deref(), Some("env-nas.local"));
        assert_eq!(cfg.smb_port, 1445);
        assert_eq!(cfg.smb_share.as_deref(), Some("EnvShare"));
        assert_eq!(cfg.smb_username, "env-user");
        assert_eq!(cfg.smb_domain, "ENVDOM");
        assert_eq!(cfg.smb_path, "/Music\\EnvLib/");

        let conn = db::open(&cfg.db_path()).unwrap();
        let state = AppState::new(std::sync::Arc::new(std::sync::Mutex::new(conn)), cfg);
        assert_eq!(state.storage.mode(), LibraryMode::Smb);
        let src = state.storage.source().smb;
        assert_eq!(src.host, "env-nas.local");
        assert_eq!(src.port, 1445);
        assert_eq!(src.share, "EnvShare");
        assert_eq!(src.path, "Music/EnvLib");
        assert_eq!(src.username, "env-user");
        assert_eq!(src.password, "env-pass");
        assert_eq!(src.domain, "ENVDOM");
        assert!(state.storage.env_configured());

        // A saved DB source overrides the environment-derived default.
        let mut local = state.storage.source();
        local.mode = LibraryMode::Local;
        futures_lite_block_on(state.storage.set_source(&state.db, local)).unwrap();
        assert_eq!(state.storage.mode(), LibraryMode::Local);
    });

    for (k, v) in saved {
        match v {
            Some(val) => std::env::set_var(k, val),
            None => std::env::remove_var(k),
        }
    }
    assert!(result.is_ok());
}

fn futures_lite_block_on<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

// ---------------------------------------------------------------- custom tags & lyrics search

fn track_id_by_title(e: &Env, title: &str) -> i64 {
    e.state
        .db
        .lock()
        .unwrap()
        .query_row("SELECT id FROM tracks WHERE title = ?1", [title], |r| r.get(0))
        .unwrap()
}

fn set_lyrics(e: &Env, id: i64, plain: Option<&str>, synced: Option<&str>) {
    e.state
        .db
        .lock()
        .unwrap()
        .execute(
            "UPDATE tracks SET lyrics_plain = ?1, lyrics_synced = ?2 WHERE id = ?3",
            params![plain, synced, id],
        )
        .unwrap();
}

#[test]
fn v3_to_v4_migration_creates_track_tags_and_is_idempotent() {
    let conn = db::open_memory().unwrap();
    // Simulate a v3 database, then migrate.
    conn.execute_batch("DROP TABLE track_tags; PRAGMA user_version = 3;").unwrap();
    db::migrate(&conn).unwrap();
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='track_tags'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1);
    let idx: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_track_tags_tag'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(idx, 1);
    let uv: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(uv, db::SCHEMA_VERSION);

    insert_track(&conn, "a.mp3", "A", "Artist", "Album", 2000, "Rock", "mp3", 1.0, 1, 0);
    conn.execute("INSERT INTO track_tags(track_id, tag) VALUES (1, 'Chill')", []).unwrap();
    // Re-running the migration keeps rows and is idempotent.
    db::migrate(&conn).unwrap();
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM track_tags", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);
    // The primary key is case-insensitive for `tag`.
    conn.execute("INSERT OR IGNORE INTO track_tags(track_id, tag) VALUES (1, 'chill')", []).unwrap();
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM track_tags", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);
    // Deleting a track cascades to its tags.
    conn.execute("DELETE FROM tracks WHERE id = 1", []).unwrap();
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM track_tags", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 0);
}

#[test]
fn tag_normalization_trims_dedupes_and_enforces_limits() {
    use hitori::library::{normalize_tags, MAX_TAG_LEN, MAX_TAGS_PER_TRACK};

    let out = normalize_tags(&[
        "  #Road Trip  ".to_string(),
        "road   trip".to_string(),
        "".to_string(),
        "#".to_string(),
        "Chill".to_string(),
    ])
    .unwrap();
    assert_eq!(out, ["Road Trip", "Chill"]);

    assert!(normalize_tags(&["bad\u{1}tag".to_string()]).is_err());
    assert!(normalize_tags(&["x".repeat(MAX_TAG_LEN)]).is_ok());
    assert!(normalize_tags(&["x".repeat(MAX_TAG_LEN + 1)]).is_err());

    let many: Vec<String> = (0..=MAX_TAGS_PER_TRACK).map(|i| format!("tag {i}")).collect();
    assert!(normalize_tags(&many).is_err());
    let max: Vec<String> = (0..MAX_TAGS_PER_TRACK).map(|i| format!("tag {i}")).collect();
    assert_eq!(normalize_tags(&max).unwrap().len(), MAX_TAGS_PER_TRACK);
}

#[tokio::test]
async fn track_tag_crud_aggregates_and_patch() {
    let e = env();
    seed_sortable(&e);
    let charlie = track_id_by_title(&e, "Charlie");
    let alpha = track_id_by_title(&e, "alpha");
    let bravo = track_id_by_title(&e, "Bravo");

    let (s, saved) = call(
        &e.app,
        Method::PUT,
        &format!("/api/tracks/{charlie}/tags"),
        Some(json!({ "tags": ["  #Road Trip  ", "Chill", "chill", "   ", "#"] })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(saved["tags"], json!(["Road Trip", "Chill"]));
    assert_eq!(saved["track"]["tags"], json!(["Chill", "Road Trip"]));
    assert_eq!(saved["track"]["metadataLocked"], false);

    let (s, _) = call(
        &e.app,
        Method::PUT,
        &format!("/api/tracks/{bravo}/tags"),
        Some(json!({ "tags": ["Chill"] })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (s, all) = get(&e.app, "/api/tags").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(all["tags"][0]["tag"], "Chill");
    assert_eq!(all["tags"][0]["count"], 2);
    assert_eq!(all["tags"][1]["tag"], "Road Trip");
    assert_eq!(all["tags"][1]["count"], 1);

    let (_, lib) = get(&e.app, "/api/library").await;
    assert_eq!(lib["tags"], json!(["Chill", "Road Trip"]));

    let (_, detail) = get(&e.app, &format!("/api/tracks/{charlie}")).await;
    assert_eq!(detail["tags"], json!(["Chill", "Road Trip"]));

    // Validation and missing tracks.
    assert_eq!(
        call(&e.app, Method::PUT, &format!("/api/tracks/{charlie}/tags"), Some(json!({ "tags": "x" }))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&e.app, Method::PUT, &format!("/api/tracks/{charlie}/tags"), Some(json!({ "tags": ["bad\u{1}"] }))).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&e.app, Method::PUT, "/api/tracks/9999/tags", Some(json!({ "tags": ["x"] }))).await.0,
        StatusCode::NOT_FOUND
    );

    // PATCH replaces tags in the same update and leaves the audio untouched.
    let (s, patched) = call(
        &e.app,
        Method::PATCH,
        &format!("/api/tracks/{alpha}"),
        Some(json!({ "tags": ["Fav", "#Road Trip"] })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(patched["track"]["tags"], json!(["Fav", "Road Trip"]));
    assert_eq!(patched["track"]["title"], "alpha");

    // Omitting `tags` preserves them.
    let (s, patched) = call(
        &e.app,
        Method::PATCH,
        &format!("/api/tracks/{alpha}"),
        Some(json!({ "genre": "Jazz" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(patched["track"]["tags"], json!(["Fav", "Road Trip"]));
}

#[tokio::test]
async fn batch_tag_add_remove_limits_and_rollback() {
    let e = env();
    seed_sortable(&e);

    let (s, v) = call(
        &e.app,
        Method::POST,
        "/api/tracks/tags/batch",
        Some(json!({ "trackIds": [1, 2, 3], "add": ["Mix", "#Late Night"] })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["updatedTracks"], 3);
    assert_eq!(v["tags"], json!(["Late Night", "Mix"]));

    // Case-insensitive add is a no-op; case-insensitive remove applies.
    let (_, v) = call(
        &e.app,
        Method::POST,
        "/api/tracks/tags/batch",
        Some(json!({ "trackIds": [1], "add": ["mix"] })),
    )
    .await;
    assert_eq!(v["updatedTracks"], 0);

    let (_, v) = call(
        &e.app,
        Method::POST,
        "/api/tracks/tags/batch",
        Some(json!({ "trackIds": [1, 2, 3], "remove": ["MIX"] })),
    )
    .await;
    assert_eq!(v["updatedTracks"], 3);
    assert_eq!(v["tags"], json!(["Late Night"]));

    // Validation.
    for body in [
        json!({ "trackIds": [], "add": ["x"] }),
        json!({ "trackIds": [1] }),
        json!({ "trackIds": "1", "add": ["x"] }),
        json!({ "trackIds": [1], "add": "x" }),
        json!({ "trackIds": [1], "add": [1] }),
        json!({ "trackIds": (0..501).collect::<Vec<i64>>(), "add": ["x"] }),
    ] {
        assert_eq!(
            call(&e.app, Method::POST, "/api/tracks/tags/batch", Some(body)).await.0,
            StatusCode::BAD_REQUEST
        );
    }

    // 50 tags fit on one track, but a batch that would exceed the cap rolls back entirely.
    let fifty: Vec<String> = (1..=50).map(|i| format!("tag{i:02}")).collect();
    let (s, _) = call(
        &e.app,
        Method::PUT,
        "/api/tracks/2/tags",
        Some(json!({ "tags": fifty })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        call(
            &e.app,
            Method::POST,
            "/api/tracks/tags/batch",
            Some(json!({ "trackIds": [1, 2], "add": ["overflow"] })),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (_, t1) = get(&e.app, "/api/tracks/1").await;
    assert!(!t1["tags"].as_array().unwrap().iter().any(|t| t == "overflow"));
}

#[tokio::test]
async fn search_tracks_by_tags_and_lyrics_with_snippets() {
    let e = env();
    seed_sortable(&e);
    let charlie = track_id_by_title(&e, "Charlie");
    let alpha = track_id_by_title(&e, "alpha");
    let bravo = track_id_by_title(&e, "Bravo");

    call(&e.app, Method::PUT, &format!("/api/tracks/{alpha}/tags"), Some(json!({ "tags": ["Road Trip", "Chill"] }))).await;
    call(&e.app, Method::PUT, &format!("/api/tracks/{bravo}/tags"), Some(json!({ "tags": ["Chill"] }))).await;

    // Tag hits via free text and hashtags.
    let (_, v) = get(&e.app, "/api/tracks?q=road").await;
    assert_eq!(titles(&v), ["alpha"]);
    assert_eq!(v["tracks"][0]["matchedIn"], json!(["tag"]));
    assert_eq!(v["tracks"][0]["lyricSnippet"], Value::Null);

    let (_, v) = get(&e.app, "/api/tracks?q=%23chill").await;
    assert_eq!(titles(&v), ["alpha", "Bravo"]);
    assert!(v["tracks"].as_array().unwrap().iter().all(|t| t["matchedIn"] == json!(["tag"])));

    // Exact tag filter (no `q`) does not add match metadata.
    let (_, v) = get(&e.app, "/api/tracks?tag=CHILL").await;
    assert_eq!(titles(&v), ["alpha", "Bravo"]);
    assert!(v["tracks"][0].get("matchedIn").is_none());

    // Multi-token AND: tag + artist.
    let (_, v) = get(&e.app, "/api/tracks?q=chill%20zed").await;
    assert_eq!(titles(&v), ["Bravo"]);
    let matched = v["tracks"][0]["matchedIn"].as_array().unwrap();
    assert!(matched.contains(&json!("artist")) && matched.contains(&json!("tag")));

    let (_, v) = get(&e.app, "/api/tracks?q=%23chill%20zed").await;
    assert_eq!(titles(&v), ["Bravo"]);

    // LIKE wildcards are escaped, so a literal `%` matches nothing here.
    let (_, v) = get(&e.app, "/api/tracks?q=%25").await;
    assert_eq!(v["total"], 0);

    // Plain lyrics search with a snippet.
    set_lyrics(
        &e,
        charlie,
        Some("Driving down the neon highway at midnight\nwe chase the fading light"),
        None,
    );
    let (_, v) = get(&e.app, "/api/tracks?q=midnight").await;
    assert_eq!(titles(&v), ["Charlie"]);
    assert_eq!(v["tracks"][0]["matchedIn"], json!(["lyrics"]));
    let snippet = v["tracks"][0]["lyricSnippet"].as_str().unwrap();
    assert!(snippet.contains("midnight"));
    assert!(!snippet.contains('\n'));

    // Synced lyrics: timestamps are stripped from the snippet.
    set_lyrics(
        &e,
        alpha,
        None,
        Some("[00:12.00]A quiet morning\n[00:15.50]the ocean sings to me\n"),
    );
    let (_, v) = get(&e.app, "/api/tracks?q=ocean").await;
    assert_eq!(titles(&v), ["alpha"]);
    assert_eq!(v["tracks"][0]["matchedIn"], json!(["lyrics"]));
    let snippet = v["tracks"][0]["lyricSnippet"].as_str().unwrap();
    assert!(snippet.contains("ocean"));
    assert!(!snippet.contains("[00:"));

    // Combined tag + lyrics tokens.
    let (_, v) = get(&e.app, "/api/tracks?q=chill%20ocean").await;
    assert_eq!(titles(&v), ["alpha"]);
    let matched = v["tracks"][0]["matchedIn"].as_array().unwrap();
    assert!(matched.contains(&json!("tag")) && matched.contains(&json!("lyrics")));

    // No search -> no search-only fields.
    let (_, v) = get(&e.app, "/api/tracks").await;
    assert!(v["tracks"][0].get("matchedIn").is_none());
    assert!(v["tracks"][0].get("lyricSnippet").is_none());
}

#[tokio::test]
async fn album_search_matches_track_tags() {
    let e = env();
    seed_sortable(&e);
    let alpha = track_id_by_title(&e, "alpha");
    call(&e.app, Method::PUT, &format!("/api/tracks/{alpha}/tags"), Some(json!({ "tags": ["Road Trip"] }))).await;

    let album_names = |v: &Value| -> Vec<String> {
        v["albums"].as_array().unwrap().iter().map(|a| a["album"].as_str().unwrap().to_string()).collect()
    };
    let (s, v) = get(&e.app, "/api/albums?q=road").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(album_names(&v), ["Beta Album"]);
    let (_, v) = get(&e.app, "/api/albums?q=road%20trip").await;
    assert_eq!(album_names(&v), ["Beta Album"]);
    let (_, v) = get(&e.app, "/api/albums?q=zzzz").await;
    assert!(album_names(&v).is_empty());
}

#[tokio::test]
async fn rescan_preserves_custom_tags() {
    let e = scanned_env().await;
    let (s, _) = call(&e.app, Method::PUT, "/api/tracks/1/tags", Some(json!({ "tags": ["Keep Me"] }))).await;
    assert_eq!(s, StatusCode::OK);

    let r = scanner::scan_library(&e.state).await.unwrap();
    assert_eq!(r.unchanged, 1);
    let (_, t) = get(&e.app, "/api/tracks/1").await;
    assert_eq!(t["tags"], json!(["Keep Me"]));

    // A content change re-parses the file but must not touch custom tags.
    let wav = e.lib.path().join("Album One/01 - Song.wav");
    let mut bytes = std::fs::read(&wav).unwrap();
    bytes.extend_from_slice(&[0u8; 16]);
    std::fs::write(&wav, bytes).unwrap();
    let r = scanner::scan_library(&e.state).await.unwrap();
    assert_eq!(r.updated, 1);
    let (_, t) = get(&e.app, "/api/tracks/1").await;
    assert_eq!(t["tags"], json!(["Keep Me"]));
}

// ---------------------------------------------------------------- discover playlists & preview

#[test]
fn web_search_playlist_parsers_extract_playlists_and_keep_track_defaults() {
    use hitori::obscura::{
        build_spotify_playlist_search_url, build_spotify_search_url, parse_spotify_playlist_search_eval,
        parse_spotify_eval, parse_youtube_eval, parse_youtube_playlist_search_eval,
    };

    assert_eq!(
        build_spotify_playlist_search_url("Chill Mix"),
        "https://open.spotify.com/search/Chill%20Mix/playlists"
    );
    assert_eq!(
        build_spotify_search_url("Chill Mix"),
        "https://open.spotify.com/search/Chill%20Mix/tracks"
    );

    // Existing track search still emits kind=track and no playlist count.
    let tracks = parse_youtube_eval(&json!({
        "items": [{ "id": "K0HSD_i2DvA", "title": "Song", "channel": "Chan", "durationText": "4:02" }]
    }));
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].kind, "track");
    assert_eq!(tracks[0].track_count, None);
    let sp_tracks = parse_spotify_eval(&json!({
        "items": [{ "id": "1pKYYY0dkg23sQQXi0Q5zN", "title": "Song", "artist": "A" }]
    }));
    assert_eq!(sp_tracks.len(), 1);
    assert_eq!(sp_tracks[0].kind, "track");
    assert_eq!(sp_tracks[0].track_count, None);

    let yt = parse_youtube_playlist_search_eval(&json!({
        "items": [
            {
                "id": "PL1234567890abcdef",
                "title": "Lo-Fi Beats",
                "channel": "LoFi Girl",
                "countText": "24 videos",
                "thumbnailUrl": "https://i.ytimg.com/vi/x/hqdefault.jpg"
            },
            { "id": "short", "title": "Invalid id" },
            { "id": "PL1234567890abcdef", "title": "Duplicate" },
            { "id": "PL1234567890abcdeX", "title": "Big Mix", "channel": "DJ", "countText": "1.2K videos" }
        ]
    }));
    assert_eq!(yt.len(), 2);
    assert_eq!(yt[0].kind, "playlist");
    assert_eq!(yt[0].source, "youtube");
    assert_eq!(yt[0].url, "https://www.youtube.com/playlist?list=PL1234567890abcdef");
    assert_eq!(yt[0].artist, "LoFi Girl");
    assert_eq!(yt[0].track_count, Some(24));
    assert_eq!(yt[0].downloader, "yt-dlp");
    assert_eq!(yt[1].track_count, Some(1200));

    let sp = parse_spotify_playlist_search_eval(&json!({
        "items": [
            {
                "id": "37i9dQZF1DXcBWIGoYBM5M",
                "title": "Today's Top Hits",
                "artist": "Spotify",
                "thumbnailUrl": "https://i.scdn.co/image/cover"
            },
            { "id": "short", "title": "Invalid id" },
            {
                "id": "37i9dQZF1DXcBWIGoYBM5M",
                "title": "Duplicate",
                "artist": "Spotify"
            }
        ]
    }));
    assert_eq!(sp.len(), 1);
    assert_eq!(sp[0].kind, "playlist");
    assert_eq!(sp[0].source, "spotify");
    assert_eq!(sp[0].url, "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M");
    assert_eq!(sp[0].artist, "Spotify");
    assert_eq!(sp[0].downloader, "spotdl");
}

#[test]
fn playlist_preview_parsers_extract_durations_and_truncation() {
    use hitori::downloads::{parse_spotify_embed_entity, parse_youtube_playlist_json, MAX_PLAYLIST_TRACKS};

    let spotify = json!({
        "props": { "pageProps": { "state": { "data": { "entity": {
            "name": "Focus Flow",
            "coverArt": { "sources": [{ "url": "https://i.scdn.co/image/cover" }] },
            "trackList": [
                {
                    "uri": "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
                    "title": "One",
                    "subtitle": "Artist One",
                    "duration": 215400
                },
                {
                    "uri": "spotify:track:1pKYYY0dkg23sQQXi0Q5zN",
                    "title": "Hidden",
                    "subtitle": "Artist Two",
                    "duration": 180000,
                    "isPlayable": false
                }
            ]
        } } } } }
    });
    let expanded = parse_spotify_embed_entity(&spotify).unwrap();
    assert_eq!(expanded.name, "Focus Flow");
    assert_eq!(expanded.thumbnail.as_deref(), Some("https://i.scdn.co/image/cover"));
    assert_eq!(expanded.total_count, 2);
    assert!(!expanded.truncated);
    assert_eq!(expanded.entries.len(), 1);
    assert_eq!(expanded.entries[0].duration_secs, Some(215.4));
    assert_eq!(expanded.entries[0].thumbnail.as_deref(), Some("https://i.scdn.co/image/cover"));

    // More source entries than the cap -> truncated metadata.
    let mut items = Vec::new();
    for i in 0..(MAX_PLAYLIST_TRACKS + 20) {
        items.push(json!({
            "uri": format!("spotify:track:{:022}", i),
            "title": format!("Song {i}"),
            "subtitle": "Artist",
            "duration": 180000
        }));
    }
    let big = json!({
        "props": { "pageProps": { "state": { "data": { "entity": {
            "name": "Big Playlist",
            "trackList": items
        } } } } }
    });
    let expanded = parse_spotify_embed_entity(&big).unwrap();
    assert_eq!(expanded.entries.len(), MAX_PLAYLIST_TRACKS);
    assert_eq!(expanded.total_count, MAX_PLAYLIST_TRACKS + 20);
    assert!(expanded.truncated);
    assert_eq!(expanded.entries[0].duration_secs, Some(180.0));

    let yt = json!({
        "title": "Night Drive",
        "thumbnails": [{ "url": "https://i.ytimg.com/vi/playlist/hq.jpg" }],
        "playlist_count": MAX_PLAYLIST_TRACKS + 50,
        "entries": [
            {
                "id": "K0HSD_i2DvA",
                "title": "Song A",
                "uploader": "Channel A",
                "duration": 245,
                "thumbnails": [{ "url": "https://i.ytimg.com/vi/K0HSD_i2DvA/hq.jpg" }]
            },
            { "id": "bad", "title": "Skip me" }
        ]
    });
    let expanded = parse_youtube_playlist_json(&yt);
    assert_eq!(expanded.name, "Night Drive");
    assert_eq!(expanded.thumbnail.as_deref(), Some("https://i.ytimg.com/vi/playlist/hq.jpg"));
    assert_eq!(expanded.entries.len(), 1);
    assert_eq!(expanded.entries[0].duration_secs, Some(245.0));
    assert_eq!(expanded.total_count, MAX_PLAYLIST_TRACKS + 50);
    assert!(expanded.truncated);

    let one = parse_youtube_playlist_json(&json!({
        "title": "Small",
        "entries": [{ "id": "K0HSD_i2DvA", "title": "Only", "duration": 10.5 }]
    }));
    assert_eq!(one.total_count, 1);
    assert!(!one.truncated);
    assert_eq!(one.entries[0].duration_secs, Some(10.5));
}

#[tokio::test]
async fn playlist_preview_endpoint_validates_urls() {
    let e = env();
    for url in [
        "https://example.com/music",
        "not a url",
        "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
        "https://www.youtube.com/watch?v=K0HSD_i2DvA",
        "https://soundcloud.com/artist-one/single-track",
        "https://soundcloud.com/artist-one/sets",
    ] {
        assert_eq!(
            call(&e.app, Method::POST, "/api/downloads/playlist/preview", Some(json!({ "url": url })))
                .await
                .0,
            StatusCode::BAD_REQUEST,
            "should reject {url}"
        );
    }
}

#[test]
fn soundcloud_flat_playlist_keeps_all_valid_entries_in_order() {
    let playlist = hitori::downloads::parse_soundcloud_playlist_json(&json!({
        "uploader": "Playlist Curator",
        "playlist_count": 4,
        "entries": [
            { "id": "123", "url": "https://soundcloud.com/artist/first?in=artist/sets/mix",
              "title": "First", "artist": "Recording Artist", "uploader": "Uploader", "duration": 42 },
            { "id": "456", "url": "https://api-v2.soundcloud.com/tracks/456" },
            { "id": "789", "webpage_url": "https://soundcloud.com/discover",
              "url": "https://api-v2.soundcloud.com/tracks/789?secret_token=s-Abc123" },
            { "id": "890", "url": "https://api-v2.soundcloud.com/playlists/890" }
        ]
    }))
    .unwrap();

    assert_eq!(playlist.total_count, 4);
    assert!(!playlist.truncated);
    let urls: Vec<_> = playlist.entries.iter().map(|entry| entry.canonical_url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://soundcloud.com/artist/first",
            "https://api-v2.soundcloud.com/tracks/456",
            "https://api-v2.soundcloud.com/tracks/789?secret_token=s-Abc123"
        ]
    );
    assert_eq!(playlist.entries[0].title, "First");
    assert_eq!(playlist.entries[0].artist, "Recording Artist");
    assert_eq!(playlist.entries[0].duration_secs, Some(42.0));
    assert_eq!(playlist.entries[1].artist, "Unknown Artist");
}

#[tokio::test]
async fn soundcloud_playlist_queue_and_recognition_lookup_validation() {
    let e = env();
    let sc_playlist = "https://soundcloud.com/artist-one/sets/late-night";
    let sc_track_1 = "https://soundcloud.com/artist-one/first-track";
    let sc_track_2 = "https://api-v2.soundcloud.com/tracks/456";

    // SoundCloud playlist rejects spotdl or invalid track URL.
    assert_eq!(
        call(
            &e.app,
            Method::POST,
            "/api/downloads/playlist",
            Some(json!({
                "url": sc_playlist,
                "tracks": [{ "url": sc_track_1, "downloader": "spotdl" }]
            })),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &e.app,
            Method::POST,
            "/api/downloads/playlist",
            Some(json!({
                "url": sc_playlist,
                "tracks": [{ "url": "https://soundcloud.com/discover" }]
            })),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Valid SoundCloud playlist track selection queues yt-dlp jobs.
    let (s, v) = call(
        &e.app,
        Method::POST,
        "/api/downloads/playlist",
        Some(json!({
            "url": sc_playlist,
            "playlistName": "Late Night SC",
            "tracks": [
                { "url": sc_track_1, "title": "First Track", "artist": "Artist One" },
                { "url": sc_track_1, "title": "Duplicate" },
                { "url": sc_track_2, "title": "Second Track", "artist": "Artist One" }
            ]
        })),
    )
    .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    assert_eq!(v["playlist"]["source"], "soundcloud");
    assert_eq!(v["playlist"]["name"], "Late Night SC");
    assert_eq!(v["playlist"]["count"], 2);
    assert_eq!(v["jobs"][0]["downloader"], "yt-dlp");

    // /api/recognition/lookup validates link format.
    let (ls, _) = get(&e.app, "/api/recognition/lookup").await;
    assert_eq!(ls, StatusCode::BAD_REQUEST);
    let (ls2, _) = get(&e.app, "/api/recognition/lookup?url=https%3A%2F%2Fexample.com%2Ftrack%2F1").await;
    assert_eq!(ls2, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn selective_playlist_download_validation_and_queueing() {
    use hitori::downloads::MAX_PLAYLIST_TRACKS;

    let e = env();
    let spotify_playlist = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M";
    let track_one = "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC";
    let track_two = "https://open.spotify.com/intl-de/track/1pKYYY0dkg23sQQXi0Q5zN";

    // Wrong source URL, malformed URL, bad downloader override, YouTube+spotdl.
    for body in [
        json!({ "url": spotify_playlist, "tracks": [{ "url": "https://www.youtube.com/watch?v=K0HSD_i2DvA" }] }),
        json!({ "url": spotify_playlist, "tracks": [{ "url": "https://open.spotify.com/track/short" }] }),
        json!({ "url": spotify_playlist, "tracks": [{ "url": track_one, "downloader": "wget" }] }),
        json!({
            "url": "https://www.youtube.com/playlist?list=PL1234567890abcdef",
            "tracks": [{ "url": "https://www.youtube.com/watch?v=K0HSD_i2DvA", "downloader": "spotdl" }]
        }),
    ] {
        assert_eq!(
            call(&e.app, Method::POST, "/api/downloads/playlist", Some(body)).await.0,
            StatusCode::BAD_REQUEST
        );
    }

    // Selection cap is enforced before any work.
    let many: Vec<Value> = (0..(MAX_PLAYLIST_TRACKS + 1)).map(|_| json!({ "url": track_one })).collect();
    assert_eq!(
        call(
            &e.app,
            Method::POST,
            "/api/downloads/playlist",
            Some(json!({ "url": spotify_playlist, "tracks": many }))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Valid selection: enqueue immediately, dedupe canonical URLs, keep the chosen downloader.
    let (s, v) = call(
        &e.app,
        Method::POST,
        "/api/downloads/playlist",
        Some(json!({
            "url": spotify_playlist,
            "playlistName": "My Selection",
            "tracks": [
                { "url": track_one, "title": "One", "artist": "Artist One" },
                { "url": track_one, "title": "Duplicate" },
                { "url": track_two, "title": "Two", "artist": "Artist Two", "downloader": "spotdl" }
            ]
        })),
    )
    .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    assert_eq!(v["playlist"]["name"], "My Selection");
    assert_eq!(v["playlist"]["count"], 2);
    assert_eq!(v["jobs"].as_array().unwrap().len(), 2);
    let stored: i64 = e
        .state
        .db
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM download_jobs WHERE source_album = 'My Selection'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored, 2);
}

#[cfg(unix)]
#[tokio::test]
async fn playlist_downloads_skip_only_completed_provenance_linked_to_library() {
    use std::os::unix::fs::PermissionsExt;

    let data = tempfile::tempdir().unwrap();
    let lib = tempfile::tempdir().unwrap();
    let downloader = data.path().join("yt-dlp");
    let mut cfg = Config::for_paths(data.path().to_path_buf(), lib.path().to_path_buf());
    cfg.ytdlp_bin = downloader.to_string_lossy().into_owned();
    cfg.auth_setup_code = Some(TEST_SETUP_CODE.into());
    let conn = db::open(&cfg.db_path()).unwrap();
    let track_id = insert_track(
        &conn, "song.mp3", "Same Song", "Artist", "Album", 2024, "Pop", "mp3", 180.0, 100, 0,
    );
    let removed_id = insert_track(
        &conn, "removed.mp3", "Removed", "Artist", "Album", 2024, "Pop", "mp3", 180.0, 100, 0,
    );
    let playlist_url = "https://www.youtube.com/playlist?list=PL1234567890abcdef";
    let existing_url = "https://www.youtube.com/watch?v=K0HSD_i2DvA";
    let removed_url = "https://www.youtube.com/watch?v=abcdefghijk";
    let different_source_url = "https://www.youtube.com/watch?v=abcdefghij0";
    let failed_url = "https://www.youtube.com/watch?v=abcdefghij1";
    for (id, source, url, status, linked_id) in [
        ("existing", "youtube", "https://youtu.be/K0HSD_i2DvA", "completed", track_id),
        ("removed", "youtube", removed_url, "completed", removed_id),
        ("other-source", "spotify", different_source_url, "completed", track_id),
        ("failed", "youtube", failed_url, "failed", track_id),
    ] {
        conn.execute(
            "INSERT INTO download_jobs
                (id, source, downloader, source_url, source_title, status, track_id, created_at, updated_at)
             VALUES (?1, ?2, 'yt-dlp', ?3, 'Same Song', ?4, ?5, 1, 1)",
            params![id, source, url, status, linked_id],
        )
        .unwrap();
    }
    conn.execute("DELETE FROM tracks WHERE id = ?1", [removed_id]).unwrap();

    let fixture = json!({
        "title": "Fixture",
        "entries": ([existing_url, removed_url, different_source_url, failed_url]
            .map(|url| json!({ "id": url.rsplit_once('=').unwrap().1, "title": "Same Song", "uploader": "Artist" }))),
    });
    std::fs::write(
        &downloader,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n  --version) echo 2026.11.23;;\n  --flat-playlist) cat <<'JSON'\n{fixture}\nJSON\n    ;;\n  *) exit 1;;\nesac\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&downloader, std::fs::Permissions::from_mode(0o755)).unwrap();

    let state = AppState::new(std::sync::Arc::new(std::sync::Mutex::new(conn)), cfg);
    let app = test_router(state.clone());
    let (status, preview) = call(
        &app, Method::POST, "/api/downloads/playlist/preview", Some(json!({ "url": playlist_url })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let tracks = preview["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 4);
    assert_eq!(tracks[0]["existingTrackId"], track_id);
    assert!(tracks[1..].iter().all(|track| track.get("existingTrackId").is_none()));

    for body in [
        json!({ "url": playlist_url, "tracks": [{ "url": existing_url }] }),
        json!({ "url": playlist_url, "selectedUrls": [existing_url] }),
    ] {
        let (status, queued) = call(&app, Method::POST, "/api/downloads/playlist", Some(body)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{queued}");
        assert_eq!(queued["playlist"]["count"], 0);
        assert_eq!(queued["playlist"]["skippedCount"], 1);
        assert_eq!(queued["jobs"], json!([]));
    }
    let (status, queued) = call(
        &app, Method::POST, "/api/downloads/playlist", Some(json!({ "url": playlist_url })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{queued}");
    assert_eq!(queued["playlist"]["count"], 3);
    assert_eq!(queued["playlist"]["skippedCount"], 1);
    assert_eq!(queued["jobs"].as_array().unwrap().len(), 3);
    let duplicates: i64 = state.db.lock().unwrap().query_row(
        "SELECT COUNT(*) FROM download_jobs WHERE source_url = ?1", [existing_url], |row| row.get(0),
    ).unwrap();
    assert_eq!(duplicates, 0);
}

#[tokio::test]
async fn web_search_rejects_unknown_type() {
    let e = env();
    let (s, v) = get(&e.app, "/api/web-search?q=chill&type=invalid").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(v["error"].as_str().unwrap_or("").contains("type"));
}

#[test]
fn spotify_preview_urls_and_oembed_thumbnails_are_validated() {
    use hitori::downloads::{parse_spotify_embed_entity, parse_spotify_oembed_thumbnail};

    let v = json!({
        "props": { "pageProps": { "state": { "data": { "entity": {
            "name": "Previews",
            "trackList": [
                {
                    "uri": "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
                    "title": "HTTPS preview",
                    "subtitle": "Artist",
                    "audioPreview": { "url": "  https://p.scdn.co/mp3-preview/abc?cid=1  " }
                },
                {
                    "uri": "spotify:track:1pKYYY0dkg23sQQXi0Q5zN",
                    "title": "HTTP preview",
                    "subtitle": "Artist",
                    "audioPreview": { "url": "http://p.scdn.co/mp3-preview/def" }
                },
                {
                    "uri": "spotify:track:2vZ6y5C2Y1pQ7m8n9o0p1q",
                    "title": "Empty preview",
                    "subtitle": "Artist",
                    "audioPreview": { "url": "   " }
                },
                {
                    "uri": "spotify:track:3wA7z6D3Z2qR8n9o0p1q2r",
                    "title": "Missing preview",
                    "subtitle": "Artist"
                }
            ]
        } } } } }
    });
    let expanded = parse_spotify_embed_entity(&v).unwrap();
    assert_eq!(expanded.entries.len(), 4);
    assert_eq!(
        expanded.entries[0].preview_url.as_deref(),
        Some("https://p.scdn.co/mp3-preview/abc?cid=1")
    );
    assert_eq!(expanded.entries[1].preview_url, None);
    assert_eq!(expanded.entries[2].preview_url, None);
    assert_eq!(expanded.entries[3].preview_url, None);

    assert_eq!(
        parse_spotify_oembed_thumbnail(&json!({
            "thumbnail_url": "  https://i.scdn.co/image/ab67616d0000b273abc  "
        })),
        Some("https://i.scdn.co/image/ab67616d0000b273abc".to_string())
    );
    for bad in [
        json!({ "thumbnail_url": "http://i.scdn.co/image/abc" }),
        json!({ "thumbnail_url": "" }),
        json!({ "thumbnail_url": "https://" }),
        json!({}),
        json!({ "thumbnail_url": 42 }),
    ] {
        assert_eq!(parse_spotify_oembed_thumbnail(&bad), None, "should reject {bad}");
    }
}

// ---------------------------------------------------------------- library track deletion

#[tokio::test]
async fn delete_track_removes_file_sidecar_tags_playlist_and_prunes_parent() {
    let e = scanned_env().await;
    let wav = e.lib.path().join("Album One/01 - Song.wav");
    let lrc = e.lib.path().join("Album One/01 - Song.lrc");
    let cover = e.lib.path().join("Album One/cover.png");
    assert!(wav.is_file() && lrc.is_file());
    // Remove the folder cover so pruning can delete the now-empty album folder.
    std::fs::remove_file(&cover).unwrap();

    {
        let conn = e.state.db.lock().unwrap();
        conn.execute(
            "INSERT INTO playlists(name, description, created_at, updated_at) VALUES ('P', '', 1, 1)",
            [],
        )
        .unwrap();
        let playlist_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO playlist_tracks(playlist_id, track_id, position, added_at) VALUES (?1, 1, 0, 1)",
            params![playlist_id],
        )
        .unwrap();
        conn.execute("INSERT INTO track_tags(track_id, tag) VALUES (1, 'Chill')", [])
            .unwrap();
    }

    let (s, v) = call(&e.app, Method::DELETE, "/api/tracks/1", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["deleted"], true);
    assert_eq!(v["id"], 1);
    assert_eq!(v["fileDeleted"], true);
    assert_eq!(v["path"], "Album One/01 - Song.wav");
    assert!(!wav.exists());
    assert!(!lrc.exists());
    assert!(!e.lib.path().join("Album One").exists(), "empty parent should be pruned");

    {
        let conn = e.state.db.lock().unwrap();
        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM tracks"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM track_tags"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM playlist_tracks"), 0);
    }

    assert_eq!(
        call(&e.app, Method::DELETE, "/api/tracks/1", None).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn delete_track_missing_audio_file_still_removes_db_row() {
    let e = scanned_env().await;
    let wav = e.lib.path().join("Album One/01 - Song.wav");
    std::fs::remove_file(&wav).unwrap();

    let (s, v) = call(&e.app, Method::DELETE, "/api/tracks/1", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["deleted"], true);
    assert_eq!(v["fileDeleted"], false);
    let remaining: i64 = e
        .state
        .db
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining, 0);
}

#[tokio::test]
async fn batch_delete_tracks_deletes_and_reports_missing() {
    let e = env();
    seed_sortable(&e);

    let (s, v) = call(
        &e.app,
        Method::POST,
        "/api/tracks/delete/batch",
        Some(json!({ "trackIds": [1, 2, 1, 999] })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["deletedIds"], json!([1, 2]));
    assert_eq!(v["deletedCount"], 2);
    assert_eq!(v["notFoundIds"], json!([999]));
    assert_eq!(v["failed"], json!([]));
    let remaining: i64 = e
        .state
        .db
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining, 1);

    // Duplicate ids are deduplicated preserving first-seen order.
    let (s, v) = call(
        &e.app,
        Method::POST,
        "/api/tracks/delete/batch",
        Some(json!({ "trackIds": [3, 3] })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["deletedIds"], json!([3]));
    assert_eq!(v["deletedCount"], 1);

    assert_eq!(
        call(&e.app, Method::POST, "/api/tracks/delete/batch", Some(json!({ "trackIds": [] })))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let too_many: Vec<i64> = (0..1001).collect();
    assert_eq!(
        call(
            &e.app,
            Method::POST,
            "/api/tracks/delete/batch",
            Some(json!({ "trackIds": too_many }))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

// ---------------------------------------------------------------- Spotify cookies & CDP parser

#[tokio::test]
async fn spotify_cookies_endpoints_validate_store_and_filter_domains() {
    let e = env();
    let (s, status) = get(&e.app, "/api/downloads/spotify-cookies").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(status["present"], false);
    assert_eq!(status["cookieCount"], 0);
    assert_eq!(status["hasAuthCookie"], false);
    let token = status["pairingToken"].as_str().unwrap().to_string();
    assert!(!token.is_empty());

    // PUT/DELETE are protected by the pairing token.
    assert_eq!(
        call(
            &e.app,
            Method::PUT,
            "/api/downloads/spotify-cookies",
            Some(json!({ "cookies": [] }))
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&e.app, Method::DELETE, "/api/downloads/spotify-cookies", None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call_with_token(
            &e.app,
            Method::PUT,
            "/api/downloads/spotify-cookies",
            Some(json!({ "cookies": [] })),
            "wrong-token"
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call_with_token(
            &e.app,
            Method::DELETE,
            "/api/downloads/spotify-cookies",
            None,
            "wrong-token"
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );

    // JSON array input: non-Spotify cookies are filtered, fields normalized.
    let (s, saved) = call_with_token(
        &e.app,
        Method::PUT,
        "/api/downloads/spotify-cookies",
        Some(json!({ "cookies": [
            {
                "name": "sp_dc",
                "value": " dc-value ",
                "domain": ".spotify.com",
                "path": "/",
                "secure": true,
                "httpOnly": true,
                "sameSite": "no_restriction",
                "expires": 1700000000,
                "hostOnly": false
            },
            { "name": "ignored", "value": "x", "domain": "example.com" },
            {
                "name": "sp_key",
                "value": "key-value",
                "domain": "accounts.spotify.com",
                "sameSite": "strict"
            }
        ]})),
        &token,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(saved["present"], true);
    assert_eq!(saved["cookieCount"], 2);
    assert_eq!(saved["hasAuthCookie"], true);
    assert!(saved["bytes"].as_u64().unwrap() > 0);

    let path = e._data.path().join("spotify-cookies.json");
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let cookies = raw.as_array().unwrap();
    assert_eq!(cookies.len(), 2);
    let sp_dc = cookies.iter().find(|c| c["name"] == "sp_dc").unwrap();
    assert_eq!(sp_dc["domain"], "spotify.com");
    assert_eq!(sp_dc["sameSite"], "None");
    assert_eq!(sp_dc["path"], "/");
    assert_eq!(sp_dc["secure"], true);
    assert_eq!(sp_dc["httpOnly"], true);
    assert_eq!(sp_dc["expires"], 1700000000);
    assert_eq!(sp_dc["hostOnly"], false);
    let sp_key = cookies.iter().find(|c| c["name"] == "sp_key").unwrap();
    assert_eq!(sp_key["domain"], "accounts.spotify.com");
    assert_eq!(sp_key["sameSite"], "Strict");
    assert_eq!(sp_key["path"], "/");
    assert_eq!(sp_key["secure"], false);
    assert_eq!(sp_key["expires"], Value::Null);

    // Netscape cookies.txt input is accepted too.
    let (s, saved) = call_with_token(
        &e.app,
        Method::PUT,
        "/api/downloads/spotify-cookies",
        Some(json!({ "content": "# Netscape HTTP Cookie File\n.spotify.com\tTRUE\t/\tTRUE\t1700000000\tsp_dc\tfrom-netscape\n" })),
        &token,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(saved["cookieCount"], 1);
    assert_eq!(saved["hasAuthCookie"], true);

    // An empty sp_dc value is stored but does not count as authenticated.
    let (s, saved) = call_with_token(
        &e.app,
        Method::PUT,
        "/api/downloads/spotify-cookies",
        Some(json!({ "cookies": [{ "name": "sp_dc", "value": "   ", "domain": "spotify.com" }] })),
        &token,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(saved["cookieCount"], 1);
    assert_eq!(saved["hasAuthCookie"], false);

    // Invalid / empty payloads.
    for body in [
        json!({ "cookies": [] }),
        json!({ "cookies": [{ "name": "x", "value": "y", "domain": "example.com" }] }),
        json!({ "cookies": "nope" }),
        json!({ "content": "not a cookie file" }),
        json!({ "content": "[{\"name\":\"x\",\"domain\":\"example.com\"}]" }),
        json!({ "content": "{not-json" }),
    ] {
        assert_eq!(
            call_with_token(
                &e.app,
                Method::PUT,
                "/api/downloads/spotify-cookies",
                Some(body),
                &token
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
    }
    let oversized = "x".repeat(256 * 1024 + 1);
    assert_eq!(
        call_with_token(
            &e.app,
            Method::PUT,
            "/api/downloads/spotify-cookies",
            Some(json!({ "content": oversized })),
            &token
        )
        .await
        .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );

    // DELETE removes the file and reports an empty status.
    let (s, deleted) = call_with_token(
        &e.app,
        Method::DELETE,
        "/api/downloads/spotify-cookies",
        None,
        &token,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(deleted["present"], false);
    assert_eq!(deleted["cookieCount"], 0);
    assert_eq!(deleted["hasAuthCookie"], false);
    assert!(!path.exists());
}

#[test]
fn spotify_cdp_playlist_parser_sorts_filters_durations_and_caps() {
    use hitori::downloads::{parse_spotify_cdp_playlist, MAX_PLAYLIST_TRACKS};

    let payload = json!({
        "authenticated": true,
        "name": "CDP Mix",
        "thumbnail": "https://i.scdn.co/image/cdp-cover",
        "totalCount": 4,
        "tracks": [
            {
                "rowIndex": 3,
                "id": "4uLU6hMCjMI75M1A2tKUQC",
                "title": "Third",
                "artist": "Artist C",
                "durationText": "1:02:03",
                "thumbnailUrl": "https://i.scdn.co/image/track-3"
            },
            {
                "rowIndex": 1,
                "id": "1pKYYY0dkg23sQQXi0Q5zN",
                "title": "First",
                "artist": "Artist A",
                "durationText": "4:02",
                "thumbnailUrl": "http://i.scdn.co/image/insecure"
            },
            {
                "rowIndex": 2,
                "id": "2vZ6y5C2Y1pQ7m8n9o0p1q",
                "title": "Second",
                "artist": "Artist B",
                "durationText": "3:00"
            },
            {
                "rowIndex": 4,
                "id": "0ofHAoxe9vBkTCp2UQIavz",
                "title": "Fourth Ms",
                "artist": "Artist D",
                "durationMs": 257800,
                "thumbnailUrl": "https://i.scdn.co/image/track-4"
            },
            {
                "rowIndex": 5,
                "id": "4uLU6hMCjMI75M1A2tKUQC",
                "title": "Duplicate",
                "artist": "Artist C",
                "durationText": "0:10"
            },
            { "rowIndex": 6, "id": "short", "title": "Invalid id" }
        ]
    });
    let playlist = parse_spotify_cdp_playlist(&payload).unwrap();
    assert!(playlist.authenticated);
    assert_eq!(playlist.name, "CDP Mix");
    assert_eq!(playlist.thumbnail.as_deref(), Some("https://i.scdn.co/image/cdp-cover"));
    assert_eq!(playlist.entries.len(), 4);
    assert_eq!(
        playlist.entries.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(),
        ["First", "Second", "Third", "Fourth Ms"]
    );
    assert_eq!(playlist.entries[0].duration_secs, Some(242.0));
    assert_eq!(playlist.entries[1].duration_secs, Some(180.0));
    assert_eq!(playlist.entries[2].duration_secs, Some(3723.0));
    assert_eq!(playlist.entries[3].duration_secs, Some(257.8));
    assert_eq!(playlist.entries[0].thumbnail, None);
    assert_eq!(
        playlist.entries[2].thumbnail.as_deref(),
        Some("https://i.scdn.co/image/track-3")
    );
    assert_eq!(playlist.total_count, 4);
    assert!(!playlist.truncated);

    // Oversized playlists keep the first MAX_PLAYLIST_TRACKS rows and report truncation.
    let mut rows = Vec::new();
    for i in 0..(MAX_PLAYLIST_TRACKS + 5) {
        rows.push(json!({
            "rowIndex": i + 1,
            "id": format!("{:022}", i),
            "title": format!("Track {i}"),
            "artist": "Artist",
            "durationText": "1:00"
        }));
    }
    let payload = json!({
        "authenticated": true,
        "name": "Huge",
        "totalCount": MAX_PLAYLIST_TRACKS + 5,
        "tracks": rows
    });
    let playlist = parse_spotify_cdp_playlist(&payload).unwrap();
    assert_eq!(playlist.entries.len(), MAX_PLAYLIST_TRACKS);
    assert_eq!(playlist.total_count, MAX_PLAYLIST_TRACKS + 5);
    assert!(playlist.truncated);
}

// ---------------------------------------------------------------- stats filters

#[tokio::test]
async fn stats_year_and_custom_date_range_filters() {
    let e = env();
    let track = {
        let c = e.state.db.lock().unwrap();
        insert_track(&c, "a.mp3", "A", "Art", "Alb", 2020, "g", "mp3", 10.0, 1, 0)
    };
    let ts = |y: i32, m: u32, d: u32| {
        Utc.with_ymd_and_hms(y, m, d, 12, 0, 0).unwrap().timestamp()
    };
    {
        let c = e.state.db.lock().unwrap();
        for (at, secs) in [
            (ts(2023, 5, 10), 11.0),
            (ts(2023, 5, 20), 12.0),
            (ts(2024, 2, 2), 13.0),
        ] {
            c.execute(
                "INSERT INTO play_events(track_id, played_at, hour_of_day, day_of_week, source, listened_secs, completed)
                 VALUES (?1, ?2, 12, 0, 'web', ?3, 1)",
                params![track, at, secs],
            )
            .unwrap();
        }
    }

    let (s, v) = get(&e.app, "/api/stats?year=2023&tzOffsetMinutes=0").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["range"], "year");
    assert_eq!(v["year"], 2023);
    assert_eq!(v["from"], Value::Null);
    assert_eq!(v["to"], Value::Null);
    assert_eq!(v["totals"]["plays"], 2);
    assert_eq!(v["availableYears"], json!([2024, 2023]));
    assert_eq!(v["byMonth"], json!([{ "month": "2023-05", "plays": 2, "listenedSecs": 23.0 }]));

    let (s, v) = get(
        &e.app,
        "/api/stats?from=2023-05-15&to=2023-05-31&tzOffsetMinutes=0",
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["range"], "custom");
    assert_eq!(v["year"], Value::Null);
    assert_eq!(v["from"], "2023-05-15");
    assert_eq!(v["to"], "2023-05-31");
    assert_eq!(v["totals"]["plays"], 1);
    assert_eq!(v["byMonth"], json!([{ "month": "2023-05", "plays": 1, "listenedSecs": 12.0 }]));

    let (_, v) = get(&e.app, "/api/stats?from=2024-01-01&tzOffsetMinutes=0").await;
    assert_eq!(v["range"], "custom");
    assert_eq!(v["totals"]["plays"], 1);
    assert_eq!(v["byMonth"], json!([{ "month": "2024-02", "plays": 1, "listenedSecs": 13.0 }]));

    let (_, v) = get(&e.app, "/api/stats?year=2024&tzOffsetMinutes=0").await;
    assert_eq!(v["totals"]["plays"], 1);

    let (_, v) = get(&e.app, "/api/stats?range=all&tzOffsetMinutes=0").await;
    assert_eq!(v["year"], Value::Null);
    assert_eq!(v["from"], Value::Null);
    assert_eq!(v["byMonth"].as_array().unwrap().len(), 2);
    assert_eq!(v["totals"]["plays"], 3);

    for query in [
        "year=abc",
        "year=1969",
        "year=2101",
        "year=2023&from=2023-01-01",
        "year=2023&to=2023-12-31",
        "from=2023-13-01",
        "to=not-a-date",
        "from=2024-01-02&to=2024-01-01",
    ] {
        assert_eq!(
            get(&e.app, &format!("/api/stats?{query}")).await.0,
            StatusCode::BAD_REQUEST,
            "{query}"
        );
    }
}

// ---------------------------------------------------------------- duplicate detection

#[tokio::test]
async fn duplicate_detection_groups_versions_and_prefers_lossless() {
    let e = env();
    let (mp3, flac, garbled_mp3, garbled_flac, remix, original) = {
        let c = e.state.db.lock().unwrap();
        let ids = (
            insert_track(&c, "A/01 - Duplicate Song.mp3", "Duplicate Song", "Artist", "Album", 2020, "g", "mp3", 200.0, 1, 0),
            insert_track(&c, "A/01 - Duplicate Song.flac", "Duplicate Song", "Artist", "Album", 2020, "g", "flac", 200.4, 2, 0),
            insert_track(&c, "B/??? Mystery.mp3", "Mystery", "X", "Album", 2020, "g", "mp3", 100.0, 3, 0),
            insert_track(&c, "B/??? Mystery.flac", "Mystery FLAC", "X", "Album", 2020, "g", "flac", 100.2, 4, 0),
            insert_track(&c, "C/Song (Remix).mp3", "Song (Remix)", "Artist", "Album", 2020, "g", "mp3", 200.0, 5, 0),
            insert_track(&c, "C/Song.mp3", "Song", "Artist", "Album", 2020, "g", "mp3", 200.0, 6, 0),
        );
        for (id, size, bitrate) in [
            (ids.0, 500, Some(128)),
            (ids.1, 900, Some(900)),
            (ids.2, 300, Some(320)),
            (ids.3, 700, Some(800)),
            (ids.4, 111, Some(320)),
            (ids.5, 222, Some(320)),
        ] {
            c.execute(
                "UPDATE tracks SET size_bytes = ?1, bitrate = ?2 WHERE id = ?3",
                params![size, bitrate, id],
            )
            .unwrap();
        }
        ids
    };

    let (s, v) = get(&e.app, "/api/library/duplicates").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["groupCount"], 2);
    assert_eq!(v["duplicateTrackCount"], 2);
    assert_eq!(v["reclaimableBytes"], 800);

    let groups = v["groups"].as_array().unwrap();
    let lossy_group = groups
        .iter()
        .find(|g| g["keepTrackId"] == flac)
        .expect("lossless duplicate group");
    assert_eq!(lossy_group["suggestedDeleteIds"], json!([mp3]));
    assert_eq!(lossy_group["reclaimableBytes"], 500);
    assert_eq!(lossy_group["tracks"][0]["id"], flac);
    assert_eq!(lossy_group["tracks"][0]["recommendedKeep"], true);
    assert!(lossy_group["tracks"][0]["qualityNotes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n == "Lossless"));
    assert!(lossy_group["tracks"][0].get("tags").is_some());

    let garbled_group = groups
        .iter()
        .find(|g| g["keepTrackId"] == garbled_flac)
        .expect("garbled filename duplicate group");
    assert_eq!(garbled_group["suggestedDeleteIds"], json!([garbled_mp3]));
    assert_eq!(garbled_group["reclaimableBytes"], 300);

    // Distinct remix/original versions must not merge.
    for id in [remix, original] {
        assert!(!groups.iter().any(|g| {
            g["tracks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"] == id)
        }));
    }
}

#[tokio::test]
async fn duplicate_detection_avoids_false_positives_for_distinct_artists_and_generic_tracks() {
    let e = env();
    let (
        solo_a,
        solo_b,
        va_long,
        va_short,
        jp_open_1,
        jp_open_2,
        tv_size,
        full_ver,
        radio1_mp3,
        radio1_flac,
        radio2_mp3,
        radio2_flac,
        clean_idol,
        garbled_idol,
    ) = {
        let c = e.state.db.lock().unwrap();
        let ids = (
            insert_track(&c, "D/01 - GO MY WAY!! (REMIX-B).mp3", "GO MY WAY!! (REMIX-B)", "Rie Kugimiya", "MASTER BOX 4", 2009, "g", "mp3", 122.3, 1, 0),
            insert_track(&c, "D/02 - GO MY WAY!! (REMIX-B).mp3", "GO MY WAY!! (REMIX-B)", "Yurika Ochiai", "MASTER BOX 4", 2009, "g", "mp3", 122.2, 2, 0),
            insert_track(&c, "E/01 - Opening.mp3", "Opening", "Various Artists", "DJCD Vol. A", 2012, "g", "mp3", 517.0, 1, 0),
            insert_track(&c, "E/02 - Opening.mp3", "Opening", "Various Artists", "DJCD Vol. A", 2012, "g", "mp3", 269.0, 2, 0),
            insert_track(&c, "F1/01 - オープニング.mp3", "オープニング", "Various Artists", "DJCD Vol. 1", 2012, "g", "mp3", 300.0, 1, 0),
            insert_track(&c, "F2/01 - オープニング.mp3", "オープニング", "Various Artists", "DJCD Vol. 2", 2012, "g", "mp3", 300.4, 1, 0),
            insert_track(&c, "G/tv.mp3", "Connect", "ClariS", "Connect (TV)", 2011, "g", "mp3", 90.0, 1, 0),
            insert_track(&c, "G/full.flac", "Connect", "ClariS", "Connect", 2011, "g", "flac", 240.0, 1, 0),
            insert_track(&c, "H1/01 - Opening.mp3", "Opening", "Various Artists", "Radio Vol. 1", 2013, "g", "mp3", 310.0, 1, 0),
            insert_track(&c, "H1/01 - Opening.flac", "Opening", "Various Artists", "Radio Vol. 1", 2013, "g", "flac", 310.2, 1, 0),
            insert_track(&c, "H2/01 - Opening.mp3", "Opening", "Various Artists", "Radio Vol. 2", 2014, "g", "mp3", 311.0, 1, 0),
            insert_track(&c, "H2/01 - Opening.flac", "Opening", "Various Artists", "Radio Vol. 2", 2014, "g", "flac", 311.2, 1, 0),
            insert_track(&c, "I/idol.flac", "Idol", "YOASOBI", "Idol", 2023, "g", "flac", 213.0, 1, 0),
            insert_track(&c, "I/track01_bad.mp3", "Idol", "???", "Idol", 2023, "g", "mp3", 213.2, 1, 0),
        );
        for (idx, id) in [
            ids.0, ids.1, ids.2, ids.3, ids.4, ids.5, ids.6, ids.7, ids.8, ids.9, ids.10, ids.11,
            ids.12, ids.13,
        ]
        .iter()
        .enumerate()
        {
            c.execute(
                "UPDATE tracks SET size_bytes = ?1 WHERE id = ?2",
                params![10_000 + (idx as i64) * 111, id],
            )
            .unwrap();
        }
        ids
    };

    let (s, v) = get(&e.app, "/api/library/duplicates").await;
    assert_eq!(s, StatusCode::OK);
    let groups = v["groups"].as_array().unwrap();
    assert_eq!(v["groupCount"], 3);
    assert_eq!(v["duplicateTrackCount"], 3);

    for non_dup_id in [
        solo_a, solo_b, va_long, va_short, jp_open_1, jp_open_2, tv_size, full_ver,
    ] {
        assert!(
            !groups.iter().any(|g| {
                g["tracks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|t| t["id"] == non_dup_id)
            }),
            "track {non_dup_id} should not be grouped as a duplicate"
        );
    }

    let r1 = groups
        .iter()
        .find(|g| g["keepTrackId"] == radio1_flac)
        .expect("Radio Vol. 1 Opening duplicate group");
    assert_eq!(r1["suggestedDeleteIds"], json!([radio1_mp3]));

    let r2 = groups
        .iter()
        .find(|g| g["keepTrackId"] == radio2_flac)
        .expect("Radio Vol. 2 Opening duplicate group");
    assert_eq!(r2["suggestedDeleteIds"], json!([radio2_mp3]));
    assert_ne!(r1["key"], r2["key"]);

    let idol = groups
        .iter()
        .find(|g| g["keepTrackId"] == clean_idol)
        .expect("clean + garbled artist Idol duplicate group");
    assert_eq!(idol["suggestedDeleteIds"], json!([garbled_idol]));
    assert_ne!(idol["reason"], "Identical file size and duration");

    let keys: std::collections::HashSet<&str> = groups
        .iter()
        .filter_map(|g| g["key"].as_str())
        .collect();
    assert_eq!(keys.len(), groups.len());
}

#[tokio::test]
async fn duplicate_detection_prevents_generic_artist_bridge_and_karaoke_merges() {
    let e = env();
    let (
        kugimiya_a,
        kugimiya_b,
        hasegawa_a,
        hasegawa_b,
        va_karaoke,
        merry_chihaya,
        merry_haruka,
        merry_unknown,
        solo_vocal,
        va_solo_karaoke,
    ) = {
        let c = e.state.db.lock().unwrap();
        let ids = (
            insert_track(&c, "M1/01 - Here we go!!.mp3", "Here we go!!", "Rie Kugimiya", "MASTER BOX 1", 2006, "g", "mp3", 124.2, 1, 0),
            insert_track(&c, "ME/02 - Here we go!!.mp3", "Here we go!!", "Rie Kugimiya", "MASTER BOX ENCORE", 2008, "g", "mp3", 123.9, 1, 0),
            insert_track(&c, "M2/03 - Here we go!!.mp3", "Here we go!!", "Akiko Hasegawa", "MASTER BOX 2", 2007, "g", "mp3", 123.8, 1, 0),
            insert_track(&c, "ME/04 - Here we go!!.mp3", "Here we go!!", "Akiko Hasegawa", "MASTER BOX ENCORE", 2008, "g", "mp3", 123.8, 1, 0),
            insert_track(&c, "ME/33 - Here we go!!.mp3", "Here we go!! (Original Karaoke)", "Various Artists", "MASTER BOX ENCORE", 2008, "g", "mp3", 124.6, 33, 0),
            insert_track(&c, "X1/01 - Merry.mp3", "メリー", "如月千早", "Christmas A", 2008, "g", "mp3", 240.0, 1, 0),
            insert_track(&c, "X2/01 - Merry.mp3", "メリー", "天海春香", "Christmas B", 2008, "g", "mp3", 240.1, 1, 0),
            insert_track(&c, "X3/01 - Merry.mp3", "メリー", "Unknown Artist", "Christmas C", 2008, "g", "mp3", 240.2, 1, 0),
            insert_track(&c, "S1/01 - Solo Song.mp3", "Solo Song", "Solo Artist", "Single", 2010, "g", "mp3", 200.0, 1, 0),
            insert_track(&c, "S2/02 - Solo Song.mp3", "Solo Song (Karaoke)", "Various Artists", "Single", 2010, "g", "mp3", 200.1, 2, 0),
        );
        for (idx, id) in [
            ids.0, ids.1, ids.2, ids.3, ids.4, ids.5, ids.6, ids.7, ids.8, ids.9,
        ]
        .iter()
        .enumerate()
        {
            c.execute(
                "UPDATE tracks SET size_bytes = ?1 WHERE id = ?2",
                params![20_000 + (idx as i64) * 137, id],
            )
            .unwrap();
        }
        ids
    };

    let (s, v) = get(&e.app, "/api/library/duplicates").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["groupCount"], 2);
    assert_eq!(v["duplicateTrackCount"], 2);
    let groups = v["groups"].as_array().unwrap();

    for non_dup_id in [
        va_karaoke,
        merry_chihaya,
        merry_haruka,
        merry_unknown,
        solo_vocal,
        va_solo_karaoke,
    ] {
        assert!(
            !groups.iter().any(|g| {
                g["tracks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|t| t["id"] == non_dup_id)
            }),
            "track {non_dup_id} should not be grouped"
        );
    }

    let g_kugimiya = groups
        .iter()
        .find(|g| g["tracks"].as_array().unwrap().iter().any(|t| t["id"] == kugimiya_a))
        .expect("Rie Kugimiya duplicate group");
    assert_eq!(g_kugimiya["tracks"].as_array().unwrap().len(), 2);
    assert!(g_kugimiya["tracks"].as_array().unwrap().iter().any(|t| t["id"] == kugimiya_b));

    let g_hasegawa = groups
        .iter()
        .find(|g| g["tracks"].as_array().unwrap().iter().any(|t| t["id"] == hasegawa_a))
        .expect("Akiko Hasegawa duplicate group");
    assert_eq!(g_hasegawa["tracks"].as_array().unwrap().len(), 2);
    assert!(g_hasegawa["tracks"].as_array().unwrap().iter().any(|t| t["id"] == hasegawa_b));
}

// ---------------------------------------------------------------- romaji indexing

#[test]
fn schema_v5_adds_search_romaji_and_kana_conversion_works() {
    use hitori::romaji::{contains_japanese, kana_to_romaji};

    let conn = db::open_memory().unwrap();
    conn.execute_batch("ALTER TABLE tracks DROP COLUMN search_romaji; PRAGMA user_version = 4;")
        .unwrap();
    db::migrate(&conn).unwrap();
    let cols: Vec<String> = conn
        .prepare("PRAGMA table_info(tracks)")
        .unwrap()
        .query_map([], |r| r.get(1))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(cols.iter().any(|c| c == "search_romaji"));
    let uv: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(uv, db::SCHEMA_VERSION);
    insert_track(&conn, "a.mp3", "A", "Artist", "Album", 2000, "g", "mp3", 1.0, 1, 0);
    let value: String = conn
        .query_row("SELECT search_romaji FROM tracks WHERE id = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(value, "");
    db::migrate(&conn).unwrap();

    assert!(contains_japanese("風になる"));
    assert!(contains_japanese("ﾊﾛｰ"));
    assert!(!contains_japanese("kaze"));
    assert_eq!(kana_to_romaji("こんにちは"), "konnichiha");
    assert_eq!(kana_to_romaji("がっこう"), "gakkou");
    assert_eq!(kana_to_romaji("しゃしん"), "shashin");
    assert_eq!(kana_to_romaji("きょう"), "kyou");
    assert_eq!(kana_to_romaji("つき"), "tsuki");
    assert_eq!(kana_to_romaji("ふじ"), "fuji");
    assert_eq!(kana_to_romaji("チャ"), "cha");
    assert_eq!(kana_to_romaji("コーヒー"), "koohii");
    assert_eq!(kana_to_romaji("かんじ"), "kanji");
}

#[tokio::test]
async fn track_album_and_artist_search_match_romaji_index() {
    let e = env();
    let id = {
        let c = e.state.db.lock().unwrap();
        let id = insert_track(
            &c,
            "J/風になる.mp3",
            "風になる",
            "やな",
            "風のアルバム",
            2020,
            "J-Pop",
            "mp3",
            10.0,
            1,
            0,
        );
        c.execute(
            "UPDATE tracks SET search_romaji = 'kaze ni naru kazeninaru' WHERE id = ?1",
            params![id],
        )
        .unwrap();
        id
    };

    let (s, v) = get(&e.app, "/api/tracks?q=kaze").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["total"], 1);
    assert_eq!(v["tracks"][0]["id"], id);
    assert_eq!(v["tracks"][0]["matchedIn"], json!(["romaji"]));
    assert_eq!(v["tracks"][0]["lyricSnippet"], Value::Null);

    let (s, v) = get(&e.app, "/api/albums?q=kaze").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["albums"][0]["album"], "風のアルバム");
    let (s, v) = get(&e.app, "/api/artists?q=kaze").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["artists"][0]["artist"], "やな");
}

#[tokio::test]
async fn track_playlists_lists_memberships_and_updates_on_remove() {
    let e = env();
    let tid = {
        let c = e.state.db.lock().unwrap();
        insert_track(&c, "P/song.mp3", "Song", "Artist", "Album", 2022, "Pop", "mp3", 120.0, 1, 0)
    };

    let (s, _) = get(&e.app, "/api/tracks/99999/playlists").await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (s, v) = get(&e.app, &format!("/api/tracks/{tid}/playlists")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["trackId"], tid);
    assert_eq!(v["playlists"], json!([]));

    let (s, z) = call(&e.app, Method::POST, "/api/playlists", Some(json!({ "name": "Zeta" }))).await;
    assert_eq!(s, StatusCode::CREATED);
    let zeta_id = z["id"].as_i64().unwrap();

    let (s, a) = call(&e.app, Method::POST, "/api/playlists", Some(json!({ "name": "alpha" }))).await;
    assert_eq!(s, StatusCode::CREATED);
    let alpha_id = a["id"].as_i64().unwrap();

    let (s, _) = call(
        &e.app,
        Method::POST,
        &format!("/api/playlists/{zeta_id}/tracks"),
        Some(json!({ "trackIds": [tid] })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);

    let (s, _) = call(
        &e.app,
        Method::POST,
        &format!("/api/playlists/{alpha_id}/tracks"),
        Some(json!({ "trackIds": [tid, tid] })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);

    let (s, v) = get(&e.app, &format!("/api/tracks/{tid}/playlists")).await;
    assert_eq!(s, StatusCode::OK);
    let pls = v["playlists"].as_array().unwrap();
    assert_eq!(pls.len(), 2);
    assert_eq!(pls[0]["id"], alpha_id);
    assert_eq!(pls[0]["name"], "alpha");
    assert_eq!(pls[0]["trackCount"], 2);
    assert_eq!(pls[0]["entryIds"].as_array().unwrap().len(), 2);
    assert_eq!(pls[1]["id"], zeta_id);
    assert_eq!(pls[1]["name"], "Zeta");
    assert_eq!(pls[1]["trackCount"], 1);
    let zeta_entry = pls[1]["entryIds"][0].as_i64().unwrap();

    let (s, _) = call(
        &e.app,
        Method::DELETE,
        &format!("/api/playlists/{zeta_id}/tracks/{zeta_entry}"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (s, v) = get(&e.app, &format!("/api/tracks/{tid}/playlists")).await;
    assert_eq!(s, StatusCode::OK);
    let pls = v["playlists"].as_array().unwrap();
    assert_eq!(pls.len(), 1);
    assert_eq!(pls[0]["id"], alpha_id);
}

#[tokio::test]
async fn download_jobs_relink_track_by_file_rel_path() {
    let e = env();
    let (t1, t2) = {
        let c = e.state.db.lock().unwrap();
        let t1 = insert_track(
            &c,
            "Artist/Album/01 - Song.mp3",
            "Song",
            "Artist",
            "Album",
            2024,
            "Pop",
            "mp3",
            180.0,
            100,
            0,
        );
        let t2 = insert_track(
            &c,
            "Backslash\\Album\\02 - Other.mp3",
            "Other",
            "Backslash",
            "Album",
            2024,
            "Rock",
            "mp3",
            200.0,
            100,
            0,
        );
        c.execute(
            "INSERT INTO download_jobs(id,source,downloader,source_url,source_title,status,track_id,file_rel_path,created_at,updated_at)
             VALUES ('job-1','youtube','yt-dlp','https://example.com/1','Song','completed',NULL,'Artist/Album/01 - Song.mp3',300,300)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO download_jobs(id,source,downloader,source_url,source_title,status,track_id,file_rel_path,created_at,updated_at)
             VALUES ('job-2','spotify','spotdl','https://example.com/2','Other','completed',NULL,'Backslash/Album/02 - Other.mp3',200,200)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO download_jobs(id,source,downloader,source_url,source_title,status,track_id,file_rel_path,created_at,updated_at)
             VALUES ('job-missing','youtube','yt-dlp','https://example.com/3','Missing','completed',NULL,'Missing/NoFile.mp3',100,100)",
            [],
        )
        .unwrap();
        (t1, t2)
    };

    let (s, single) = get(&e.app, "/api/downloads/job-1").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(single["job"]["trackId"], t1);
    assert_eq!(single["job"]["track"]["id"], t1);

    let (s, list) = get(&e.app, "/api/downloads").await;
    assert_eq!(s, StatusCode::OK);
    let jobs = list["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 3);
    assert_eq!(jobs[0]["id"], "job-1");
    assert_eq!(jobs[0]["trackId"], t1);
    assert_eq!(jobs[0]["track"]["title"], "Song");
    assert_eq!(jobs[1]["id"], "job-2");
    assert_eq!(jobs[1]["trackId"], t2);
    assert_eq!(jobs[1]["track"]["title"], "Other");
    assert_eq!(jobs[2]["id"], "job-missing");
    assert_eq!(jobs[2]["trackId"], Value::Null);
    assert_eq!(jobs[2]["track"], Value::Null);

    let c = e.state.db.lock().unwrap();
    let persisted_1: Option<i64> = c
        .query_row("SELECT track_id FROM download_jobs WHERE id = 'job-1'", [], |r| r.get(0))
        .unwrap();
    let persisted_2: Option<i64> = c
        .query_row("SELECT track_id FROM download_jobs WHERE id = 'job-2'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(persisted_1, Some(t1));
    assert_eq!(persisted_2, Some(t2));
}

#[tokio::test]
async fn scanner_preserves_existing_file_and_relinks_download_job() {
    let e = env();
    let dir = e.lib.path().join("Artist").join("Album");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("01 - Fresh.wav"), tiny_wav()).unwrap();

    {
        let c = e.state.db.lock().unwrap();
        c.execute(
            "INSERT INTO download_jobs(id,source,downloader,source_url,source_title,status,track_id,file_rel_path,created_at,updated_at)
             VALUES ('job-scan-relink','youtube','yt-dlp','https://example.com/fresh','Fresh','completed',NULL,'Artist/Album/01 - Fresh.wav',100,100)",
            [],
        )
        .unwrap();
        // Recently added row (simulates concurrent download insert during walk) and stale missing row.
        insert_track(
            &c,
            "Artist/Album/02 - Concurrent.wav",
            "Concurrent",
            "Artist",
            "Album",
            2024,
            "Pop",
            "wav",
            1.0,
            db::now_secs(),
            0,
        );
        insert_track(
            &c,
            "Artist/Album/99 - TrulyDeleted.wav",
            "Deleted",
            "Artist",
            "Album",
            2024,
            "Pop",
            "wav",
            1.0,
            100,
            0,
        );
    }

    let report = scanner::scan_library(&e.state).await.unwrap();
    assert_eq!(report.added, 1);
    assert_eq!(report.removed, 1);

    let c = e.state.db.lock().unwrap();
    let fresh_id: i64 = c
        .query_row(
            "SELECT id FROM tracks WHERE path = 'Artist/Album/01 - Fresh.wav'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let relinked_id: Option<i64> = c
        .query_row(
            "SELECT track_id FROM download_jobs WHERE id = 'job-scan-relink'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(relinked_id, Some(fresh_id));

    let concurrent_count: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM tracks WHERE path = 'Artist/Album/02 - Concurrent.wav'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let deleted_count: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM tracks WHERE path = 'Artist/Album/99 - TrulyDeleted.wav'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(concurrent_count, 1);
    assert_eq!(deleted_count, 0);
}

#[tokio::test]
async fn download_queue_returns_all_active_jobs_and_bulk_cancels_queued() {
    let e = env();
    {
        let conn = e.state.db.lock().unwrap();
        for i in 0..60i64 {
            conn.execute(
                "INSERT INTO download_jobs(id, source, downloader, source_url, source_title, status, created_at, updated_at)
                 VALUES (?1, 'youtube', 'yt-dlp', 'https://www.youtube.com/watch?v=K0HSD_i2DvA', ?1, 'queued', ?2, ?2)",
                params![format!("job-q-{i:02}"), 1000 + i],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO download_jobs(id, source, downloader, source_url, source_title, status, created_at, updated_at)
             VALUES ('job-run', 'youtube', 'yt-dlp', 'https://www.youtube.com/watch?v=K0HSD_i2DvA', 'Running', 'downloading', 2000, 2000)",
            [],
        )
        .unwrap();
        for i in 0..105i64 {
            let status = if i < 55 { "completed" } else { "failed" };
            conn.execute(
                "INSERT INTO download_jobs(id, source, downloader, source_url, source_title, status, created_at, updated_at)
                 VALUES (?1, 'spotify', 'spotdl', 'https://open.spotify.com/track/1pKYYY0dkg23sQQXi0Q5zN', ?1, ?2, ?3, ?3)",
                params![format!("job-f-{i:03}"), status, 3000 + i],
            )
            .unwrap();
        }
    }

    let (s, v) = get(&e.app, "/api/downloads").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["counts"], json!({ "active": 61, "queued": 60, "failed": 50 }));
    let jobs = v["jobs"].as_array().unwrap();
    // 61 active rows are never truncated, followed by at most 100 recent finished rows.
    assert_eq!(jobs.len(), 161);
    assert_eq!(jobs[0]["id"], "job-q-00");
    assert_eq!(jobs[59]["id"], "job-q-59");
    assert_eq!(jobs[60]["id"], "job-run");
    assert_eq!(jobs[60]["status"], "downloading");
    assert_eq!(jobs[61]["id"], "job-f-104");
    assert_eq!(jobs[jobs.len() - 1]["id"], "job-f-005");

    let (s, cancelled) = call(&e.app, Method::POST, "/api/downloads/cancel-queued", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(cancelled["cancelled"], 60);

    let (_, v) = get(&e.app, "/api/downloads").await;
    assert_eq!(v["counts"], json!({ "active": 1, "queued": 0, "failed": 50 }));
    let jobs = v["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 101);
    assert_eq!(jobs[0]["id"], "job-run");
    assert_eq!(jobs[0]["status"], "downloading");
    assert_eq!(jobs[1]["id"], "job-f-104");
    assert_eq!(jobs[jobs.len() - 1]["id"], "job-f-005");

    // Repeat bulk cancel is safe and reports zero.
    let (s, cancelled) = call(&e.app, Method::POST, "/api/downloads/cancel-queued", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(cancelled["cancelled"], 0);
}

#[tokio::test]
async fn saved_rooms_crud_start_reopen_background_and_revocation() {
    let e = scanned_env().await;
    let app = hitori::api::router(e.state.clone());
    let (_, _, bytes) = send(&app, auth_post("/api/auth/setup", json!({
        "setupCode": TEST_SETUP_CODE, "username": "admin", "password": TEST_PASSWORD,
    }), &[("X-Hitori-Auth-Mode", "bearer")])).await;
    let admin = format!(
        "Bearer {}",
        serde_json::from_slice::<Value>(&bytes).unwrap()["token"].as_str().unwrap()
    );
    let request = |method, uri: &str, token: &str, body: Option<Value>| {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, token);
        let body = if let Some(json) = body {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        } else {
            Body::empty()
        };
        req.body(body).unwrap()
    };
    let parse = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();
    let (artwork_id, track_id): (i64, i64) = e.state.db.lock().unwrap().query_row(
        "SELECT artwork_id, id FROM tracks WHERE artwork_id IS NOT NULL LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).unwrap();

    assert_eq!(send(&app, request(Method::GET, "/api/listening/saved-rooms", &admin, None)).await.0, StatusCode::OK);
    let (status, _, bytes) = send(&app, request(Method::POST, "/api/listening/saved-rooms", &admin, Some(json!({
        "name": "  Sunday Focus  ", "backgroundArtworkId": artwork_id,
    })))).await;
    assert_eq!(status, StatusCode::CREATED);
    let created = parse(bytes);
    let saved_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["name"], "Sunday Focus");
    assert_eq!(created["backgroundArtworkId"], artwork_id);
    assert!(created["createdAt"].as_i64().unwrap() > 1_000_000_000_000);
    assert_eq!(created["createdAt"], created["updatedAt"]);

    let (status, _, bytes) = send(&app, request(Method::GET, "/api/listening/saved-rooms", &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    let listed = parse(bytes);
    assert_eq!(listed["rooms"].as_array().unwrap().len(), 1);
    assert_eq!(listed["rooms"][0]["id"], saved_id);
    assert_eq!(listed["rooms"][0]["backgroundArtworkId"], artwork_id);

    // Host artwork picker and host-authenticated artwork bytes.
    let (status, _, bytes) = send(&app, request(Method::GET, "/api/listening/saved-rooms/artwork", &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    let picker = parse(bytes);
    let options = picker["artworks"].as_array().unwrap();
    assert!(options.len() <= 100);
    let option = options.iter().find(|art| art["id"] == artwork_id).expect("picker includes track artwork");
    assert_eq!(option["mime"], "image/png");
    assert!(option["createdAt"].as_i64().unwrap() > 1_000_000_000_000);
    assert!(option.get("sampleTitle").is_some());
    assert!(option.get("sampleArtist").is_some());
    let host_art = format!("/api/listening/saved-rooms/artwork/{artwork_id}");
    let (status, headers, image) = send(&app, request(Method::GET, &host_art, &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(image, PNG);
    assert_eq!(call(&app, Method::GET, &host_art, None).await.0, StatusCode::UNAUTHORIZED);

    // Rename preserves the background; invalid artwork/name are rejected.
    let (status, _, bytes) = send(&app, request(Method::PATCH, &format!("/api/listening/saved-rooms/{saved_id}"), &admin, Some(json!({
        "name": "Deep Focus",
    })))).await;
    assert_eq!(status, StatusCode::OK);
    let renamed = parse(bytes);
    assert_eq!(renamed["name"], "Deep Focus");
    assert_eq!(renamed["backgroundArtworkId"], artwork_id);
    assert_eq!(send(&app, request(Method::PATCH, &format!("/api/listening/saved-rooms/{saved_id}"), &admin, Some(json!({
        "backgroundArtworkId": 999_999,
    })))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send(&app, request(Method::PATCH, &format!("/api/listening/saved-rooms/{saved_id}"), &admin, Some(json!({
        "name": "   ",
    })))).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send(&app, request(Method::PATCH, &format!("/api/listening/saved-rooms/{saved_id}"), &admin, Some(json!({
        "name": "x".repeat(61),
    })))).await.0, StatusCode::BAD_REQUEST);
    let (status, _, bytes) = send(&app, request(Method::PATCH, &format!("/api/listening/saved-rooms/{saved_id}"), &admin, Some(json!({
        "backgroundArtworkId": Value::Null,
    })))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parse(bytes)["backgroundArtworkId"], Value::Null);
    let (status, _, bytes) = send(&app, request(Method::PATCH, &format!("/api/listening/saved-rooms/{saved_id}"), &admin, Some(json!({
        "backgroundArtworkId": artwork_id,
    })))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parse(bytes)["backgroundArtworkId"], artwork_id);

    // Start (201), then a repeated start reopens the same live room with the same invite.
    let start = format!("/api/listening/saved-rooms/{saved_id}/start");
    let (status, _, bytes) = send(&app, request(Method::POST, &start, &admin, None)).await;
    assert_eq!(status, StatusCode::CREATED);
    let started = parse(bytes);
    let room_id = started["roomId"].as_str().unwrap().to_string();
    let invite = started["inviteCode"].as_str().unwrap().to_string();
    assert_eq!(started["savedRoomId"], saved_id);
    assert_eq!(started["backgroundArtworkId"], artwork_id);
    assert!(started.get("backgroundArtworkUrl").is_none());

    let (status, _, bytes) = send(&app, request(Method::POST, &start, &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    let reopened = parse(bytes);
    assert_eq!(reopened["roomId"], room_id);
    assert_eq!(reopened["inviteCode"], invite);

    let (status, grant) = call(&app, Method::POST, "/api/listening/join", Some(json!({
        "inviteCode": invite, "displayName": "Guest",
    }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grant["backgroundArtworkId"], artwork_id);
    let guest = format!("Bearer {}", grant["guestToken"].as_str().unwrap());
    let guest_state = format!("/api/listening/guest/{room_id}/state");
    let (status, _, bytes) = send(&app, request(Method::GET, &guest_state, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parse(bytes)["backgroundArtworkId"], artwork_id);

    let background = format!("/api/listening/guest/{room_id}/background");
    let (status, headers, image) = send(&app, request(Method::GET, &background, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(image, PNG);
    assert_eq!(send(&app, request(Method::GET, &background, "Bearer invalid", None)).await.0, StatusCode::UNAUTHORIZED);
    // Compatibility alias used by the current guest client.
    let background_alias = format!("/api/listening/guest/{room_id}/artwork");
    assert_eq!(send(&app, request(Method::GET, &background_alias, &guest, None)).await.0, StatusCode::OK);
    let (status, _, bytes) = send(&app, request(Method::GET, &format!("/api/listening/rooms/{room_id}/state"), &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parse(bytes)["backgroundArtworkId"], artwork_id);

    // Host live background updates persist to the linked saved room and are guest-visible.
    let live_background = format!("/api/listening/rooms/{room_id}/background");
    let (status, _, bytes) = send(&app, request(Method::PATCH, &live_background, &admin, Some(json!({
        "backgroundArtworkId": Value::Null,
    })))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parse(bytes)["backgroundArtworkId"], Value::Null);
    assert_eq!(send(&app, request(Method::GET, &background, &guest, None)).await.0, StatusCode::NOT_FOUND);
    let (status, _, bytes) = send(&app, request(Method::GET, &guest_state, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parse(bytes)["backgroundArtworkId"], Value::Null);
    assert_eq!(send(&app, request(Method::PATCH, &live_background, &admin, Some(json!({
        "backgroundArtworkId": 999_999,
    })))).await.0, StatusCode::BAD_REQUEST);
    let (status, _, bytes) = send(&app, request(Method::PATCH, &live_background, &admin, Some(json!({
        "backgroundArtworkId": artwork_id,
    })))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parse(bytes)["backgroundArtworkId"], artwork_id);
    assert_eq!(send(&app, request(Method::GET, &background, &guest, None)).await.0, StatusCode::OK);
    let (status, _, bytes) = send(&app, request(Method::GET, "/api/listening/saved-rooms", &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parse(bytes)["rooms"][0]["backgroundArtworkId"], artwork_id);

    // Reopening an active saved room keeps the guest session alive.
    let (status, _, _) = send(&app, request(Method::POST, &start, &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(send(&app, request(Method::GET, &guest_state, &guest, None)).await.0, StatusCode::OK);

    // Guest requests remain room-scoped and the room queue still streams normally.
    assert_eq!(
        send(&app, request(Method::GET, &format!("/api/listening/guest/{room_id}/tracks/{track_id}/artwork"), &guest, None)).await.0,
        StatusCode::NOT_FOUND
    );

    // Closing the live room invalidates guest access; reopening from the saved ID works.
    assert_eq!(send(&app, request(Method::DELETE, &format!("/api/listening/rooms/{room_id}"), &admin, None)).await.0, StatusCode::NO_CONTENT);
    assert_eq!(send(&app, request(Method::GET, &background, &guest, None)).await.0, StatusCode::UNAUTHORIZED);

    // Concurrent starts after close create exactly one live room and reuse its id.
    let (first, second) = tokio::join!(
        send(&app, request(Method::POST, &start, &admin, None)),
        send(&app, request(Method::POST, &start, &admin, None)),
    );
    let (first_status, _, first_bytes) = first;
    let (second_status, _, second_bytes) = second;
    assert!(
        matches!(
            (first_status, second_status),
            (StatusCode::CREATED, StatusCode::OK) | (StatusCode::OK, StatusCode::CREATED)
        ),
        "unexpected statuses: {first_status} {second_status}"
    );
    let first_start = parse(first_bytes);
    let second_start = parse(second_bytes);
    let new_room = first_start["roomId"].as_str().unwrap().to_string();
    assert_ne!(new_room, room_id);
    assert_eq!(second_start["roomId"], new_room);
    assert_eq!(first_start["savedRoomId"], saved_id);
    assert_eq!(first_start["backgroundArtworkId"], artwork_id);

    // A new router (fresh live-room map, same DB) can reopen the saved room: app-restart path.
    let restarted = hitori::api::router(e.state.clone());
    let (_, _, bytes) = send(&restarted, auth_post("/api/auth/login", json!({
        "username": "admin", "password": TEST_PASSWORD,
    }), &[("X-Hitori-Auth-Mode", "bearer")])).await;
    let restarted_admin = format!(
        "Bearer {}",
        serde_json::from_slice::<Value>(&bytes).unwrap()["token"].as_str().unwrap()
    );
    let (status, _, bytes) = send(&restarted, request(Method::POST, &start, &restarted_admin, None)).await;
    assert_eq!(status, StatusCode::CREATED);
    let after_restart = parse(bytes);
    assert_eq!(after_restart["savedRoomId"], saved_id);
    assert_eq!(after_restart["backgroundArtworkId"], artwork_id);
    assert_eq!(after_restart["state"]["queue"], json!([]));

    // Deleting the saved room closes its live rooms and invalidates guest tokens.
    let restarted_room = after_restart["roomId"].as_str().unwrap().to_string();
    let restarted_invite = after_restart["inviteCode"].as_str().unwrap().to_string();
    let (status, restarted_grant) = call(&restarted, Method::POST, "/api/listening/join", Some(json!({
        "inviteCode": restarted_invite, "displayName": "Guest 2",
    }))).await;
    assert_eq!(status, StatusCode::OK);
    let restarted_guest = format!("Bearer {}", restarted_grant["guestToken"].as_str().unwrap());
    let restarted_background = format!("/api/listening/guest/{restarted_room}/background");
    assert_eq!(send(&restarted, request(Method::GET, &restarted_background, &restarted_guest, None)).await.0, StatusCode::OK);

    assert_eq!(send(&restarted, request(Method::DELETE, &format!("/api/listening/saved-rooms/{saved_id}"), &restarted_admin, None)).await.0, StatusCode::NO_CONTENT);
    // Deleting a saved room must not end the already-started live room; only future starts 404.
    assert_eq!(send(&restarted, request(Method::GET, &restarted_background, &restarted_guest, None)).await.0, StatusCode::OK);
    assert_eq!(send(&restarted, request(Method::POST, &start, &restarted_admin, None)).await.0, StatusCode::NOT_FOUND);
    let (_, _, bytes) = send(&app, request(Method::GET, "/api/listening/saved-rooms", &admin, None)).await;
    assert_eq!(parse(bytes)["rooms"], json!([]));
}

#[tokio::test]
async fn listening_dj_roles_and_commands() {
    let e = scanned_env().await;
    let app = hitori::api::router(e.state.clone());
    let (_, _, bytes) = send(&app, auth_post("/api/auth/setup", json!({
        "setupCode": TEST_SETUP_CODE, "username": "admin", "password": TEST_PASSWORD,
    }), &[("X-Hitori-Auth-Mode", "bearer")])).await;
    let admin = format!(
        "Bearer {}",
        serde_json::from_slice::<Value>(&bytes).unwrap()["token"].as_str().unwrap()
    );
    let request = |method, uri: &str, token: &str, body: Option<Value>| {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, token);
        let body = if let Some(json) = body {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        } else {
            Body::empty()
        };
        req.body(body).unwrap()
    };
    let parse = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();
    let track_id: i64 = e.state.db.lock().unwrap()
        .query_row("SELECT id FROM tracks LIMIT 1", [], |r| r.get(0)).unwrap();
    let library_only_id = {
        let conn = e.state.db.lock().unwrap();
        insert_track(
            &conn, "Library Only.mp3", "Library Only", "Artist", "Album", 2024, "Pop", "mp3", 180.0, 1, 0,
        )
    };

    let (status, _, bytes) = send(&app, request(Method::POST, "/api/listening/rooms", &admin, None)).await;
    assert_eq!(status, StatusCode::CREATED);
    let created = parse(bytes);
    let room_id = created["roomId"].as_str().unwrap().to_string();
    let invite = created["inviteCode"].as_str().unwrap().to_string();
    let host = format!("/api/listening/rooms/{room_id}");
    let (status, _, _) = send(&app, request(Method::PUT, &format!("{host}/state"), &admin, Some(json!({
        "queue": [track_id], "trackId": track_id, "queueIndex": 0, "positionSecs": 0.0, "playing": false,
    })))).await;
    assert_eq!(status, StatusCode::OK);

    let (status, grant) = call(&app, Method::POST, "/api/listening/join", Some(json!({
        "inviteCode": invite, "displayName": "DJ Guest",
    }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(grant["trusted"], false);
    let guest_id = grant["guestId"].as_str().unwrap().to_string();
    let token = grant["guestToken"].as_str().unwrap().to_string();
    let guest = format!("Bearer {token}");
    let guest_base = format!("/api/listening/guest/{room_id}");
    let guest_state = format!("{guest_base}/state");
    let control = format!("{guest_base}/control");
    let (status, _, bytes) = send(&app, request(Method::GET, &guest_state, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(parse(bytes)["trusted"], false);

    let (_, _, bytes) = send(&app, request(Method::GET, &format!("{host}/guests"), &admin, None)).await;
    let members = parse(bytes);
    assert_eq!(members["guests"][0]["guestId"], guest_id);
    assert_eq!(members["guests"][0]["trusted"], false);
    assert_eq!(members["guests"][0].as_object().unwrap().len(), 5);

    // Listener remains read-only until promoted.
    assert_eq!(send(&app, request(Method::POST, &control, &guest, Some(json!({"action": "pause"})))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        send(&app, request(Method::POST, &control, &guest, Some(json!({"action": "queueTrack", "trackId": library_only_id})))).await.0,
        StatusCode::FORBIDDEN
    );

    let role = format!("{host}/guests/{guest_id}");
    let (status, _, bytes) = send(&app, request(Method::PATCH, &role, &admin, Some(json!({"trusted": true})))).await;
    assert_eq!(status, StatusCode::OK);
    let promoted = parse(bytes);
    assert_eq!(promoted["guestId"], guest_id);
    assert_eq!(promoted["displayName"], "DJ Guest");
    assert_eq!(promoted["trusted"], true);
    let (_, _, bytes) = send(&app, request(Method::GET, &guest_state, &guest, None)).await;
    assert_eq!(parse(bytes)["trusted"], true);

    for body in [
        json!({"action": "bogus"}),
        json!({"action": "playTrack", "trackId": track_id + 1000}),
        json!({"action": "queueTrack", "trackId": track_id + 1000}),
        json!({"action": "move", "toIndex": 5}),
        json!({"action": "move", "toIndex": -1}),
        json!({"action": "seek", "positionSecs": -1.0}),
    ] {
        assert_eq!(
            send(&app, request(Method::POST, &control, &guest, Some(body))).await.0,
            StatusCode::BAD_REQUEST
        );
    }

    let commands = format!("{host}/commands");
    let ack = format!("{host}/commands/ack");
    let (status, _, bytes) = send(&app, request(Method::POST, &control, &guest, Some(json!({
        "action": "seek", "positionSecs": 12.5,
    })))).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let accepted = parse(bytes);
    let command_id = accepted["commandId"].as_i64().unwrap();
    assert!(accepted["queuedAt"].as_i64().unwrap() > 1_000_000_000_000);
    let (status, _, bytes) = send(&app, request(Method::GET, &commands, &admin, None)).await;
    assert_eq!(status, StatusCode::OK);
    let feed = parse(bytes);
    assert_eq!(feed["commands"][0]["id"], command_id);
    assert_eq!(feed["commands"][0]["guestId"], guest_id);
    assert_eq!(feed["commands"][0]["displayName"], "DJ Guest");
    assert_eq!(feed["commands"][0]["action"], "seek");
    assert_eq!(feed["commands"][0]["positionSecs"], 12.5);
    assert!(feed["commands"][0]["createdAt"].as_i64().unwrap() > 1_000_000_000_000);

    assert_eq!(
        send(&app, request(Method::POST, &ack, &admin, Some(json!({"ids": [command_id]})))).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, _, bytes) = send(&app, request(Method::GET, &commands, &admin, None)).await;
    assert_eq!(parse(bytes)["commands"], json!([]));

    // DJ quick actions: queue and play a library track that is not in the current queue.
    let (status, _, bytes) = send(&app, request(Method::POST, &control, &guest, Some(json!({
        "action": "queueTrack", "trackId": library_only_id,
    })))).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let queue_command = parse(bytes)["commandId"].as_i64().unwrap();
    let (status, _, bytes) = send(&app, request(Method::POST, &control, &guest, Some(json!({
        "action": "playTrack", "trackId": library_only_id,
    })))).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let play_command = parse(bytes)["commandId"].as_i64().unwrap();
    let (_, _, bytes) = send(&app, request(Method::GET, &commands, &admin, None)).await;
    let quick = parse(bytes);
    let quick = quick["commands"].as_array().unwrap();
    assert_eq!(quick.len(), 2);
    assert_eq!(quick[0]["action"], "queueTrack");
    assert_eq!(quick[0]["trackId"], library_only_id);
    assert_eq!(quick[1]["action"], "playTrack");
    assert_eq!(quick[1]["trackId"], library_only_id);
    assert_eq!(
        send(&app, request(Method::POST, &ack, &admin, Some(json!({"ids": [queue_command, play_command]})))).await.0,
        StatusCode::NO_CONTENT
    );

    // Fill the 32-command queue, then reject the next command.
    for _ in 0..32 {
        assert_eq!(
            send(&app, request(Method::POST, &control, &guest, Some(json!({"action": "pause"})))).await.0,
            StatusCode::ACCEPTED
        );
    }
    assert_eq!(
        send(&app, request(Method::POST, &control, &guest, Some(json!({"action": "pause"})))).await.0,
        StatusCode::CONFLICT
    );

    // Demotion clears that guest's pending commands and restores read-only permissions.
    assert_eq!(
        send(&app, request(Method::PATCH, &role, &admin, Some(json!({"trusted": false})))).await.0,
        StatusCode::OK
    );
    let (_, _, bytes) = send(&app, request(Method::GET, &commands, &admin, None)).await;
    assert_eq!(parse(bytes)["commands"], json!([]));
    assert_eq!(
        send(&app, request(Method::POST, &control, &guest, Some(json!({"action": "play"})))).await.0,
        StatusCode::FORBIDDEN
    );

    // Kick also drops commands and revokes guest access entirely.
    assert_eq!(
        send(&app, request(Method::PATCH, &role, &admin, Some(json!({"trusted": true})))).await.0,
        StatusCode::OK
    );
    assert_eq!(
        send(&app, request(Method::POST, &control, &guest, Some(json!({"action": "next"})))).await.0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        send(&app, request(Method::DELETE, &role, &admin, None)).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, _, bytes) = send(&app, request(Method::GET, &commands, &admin, None)).await;
    assert_eq!(parse(bytes)["commands"], json!([]));
    assert_eq!(send(&app, request(Method::GET, &guest_state, &guest, None)).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn listening_wallpaper_guest_discover_and_download_limits() {
    let e = scanned_env().await;
    let app = hitori::api::router(e.state.clone());
    let (_, _, bytes) = send(&app, auth_post("/api/auth/setup", json!({
        "setupCode": TEST_SETUP_CODE, "username": "admin", "password": TEST_PASSWORD,
    }), &[("X-Hitori-Auth-Mode", "bearer")])).await;
    let admin = format!(
        "Bearer {}",
        serde_json::from_slice::<Value>(&bytes).unwrap()["token"].as_str().unwrap()
    );
    let request = |method, uri: &str, token: &str, body: Option<Value>| {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, token);
        let body = if let Some(json) = body {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        } else {
            Body::empty()
        };
        req.body(body).unwrap()
    };
    let parse = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();
    let track_id: i64 = e.state.db.lock().unwrap()
        .query_row("SELECT id FROM tracks LIMIT 1", [], |r| r.get(0)).unwrap();

    let (_, _, bytes) = send(&app, request(Method::POST, "/api/listening/rooms", &admin, None)).await;
    let created = parse(bytes);
    let room_id = created["roomId"].as_str().unwrap().to_string();
    let invite = created["inviteCode"].as_str().unwrap().to_string();
    let host = format!("/api/listening/rooms/{room_id}");
    assert_eq!(
        send(&app, request(Method::PUT, &format!("{host}/state"), &admin, Some(json!({
            "queue": [track_id], "trackId": track_id, "queueIndex": 0, "positionSecs": 0.0, "playing": false,
        })))).await.0,
        StatusCode::OK
    );
    let (_, grant) = call(&app, Method::POST, "/api/listening/join", Some(json!({
        "inviteCode": invite, "displayName": "Guest",
    }))).await;
    let guest_id = grant["guestId"].as_str().unwrap().to_string();
    let token = grant["guestToken"].as_str().unwrap().to_string();
    let guest = format!("Bearer {token}");
    let guest_base = format!("/api/listening/guest/{room_id}");
    let state_path = format!("{guest_base}/state");
    let wallpaper_path = format!("{guest_base}/wallpaper");
    let discover = format!("{guest_base}/discover?q=test&sources=youtube,spotify,soundcloud&type=tracks");
    let discover_download = format!("{guest_base}/discover/download");
    let role = format!("{host}/guests/{guest_id}");

    // Wallpaper: none by default.
    let (_, _, bytes) = send(&app, request(Method::GET, &state_path, &guest, None)).await;
    assert_eq!(parse(bytes)["wallpaper"], json!({ "kind": "none" }));
    assert_eq!(send(&app, request(Method::GET, &wallpaper_path, &guest, None)).await.0, StatusCode::NOT_FOUND);

    // Local uploaded wallpaper is guest-readable; external is metadata-only.
    let upload_name = format!("{}.png", uuid::Uuid::new_v4());
    let upload_dir = e._data.path().join("uploads");
    std::fs::create_dir_all(&upload_dir).unwrap();
    std::fs::write(upload_dir.join(&upload_name), PNG).unwrap();
    assert_eq!(
        send(&app, request(Method::PUT, "/api/appearance", &admin, Some(json!({
            "backgroundUrl": format!("/uploads/{upload_name}"),
        })))).await.0,
        StatusCode::OK
    );
    let (_, _, bytes) = send(&app, request(Method::GET, &state_path, &guest, None)).await;
    assert_eq!(parse(bytes)["wallpaper"], json!({ "kind": "upload" }));
    let (status, headers, image) = send(&app, request(Method::GET, &wallpaper_path, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(image, PNG);
    assert_eq!(call(&app, Method::GET, &wallpaper_path, None).await.0, StatusCode::UNAUTHORIZED);

    assert_eq!(
        send(&app, request(Method::PUT, "/api/appearance", &admin, Some(json!({
            "backgroundUrl": "https://example.com/wallpaper.jpg",
        })))).await.0,
        StatusCode::OK
    );
    let (_, _, bytes) = send(&app, request(Method::GET, &state_path, &guest, None)).await;
    assert_eq!(
        parse(bytes)["wallpaper"],
        json!({ "kind": "external", "url": "https://example.com/wallpaper.jpg" })
    );
    assert_eq!(send(&app, request(Method::GET, &wallpaper_path, &guest, None)).await.0, StatusCode::NOT_FOUND);

    assert_eq!(
        send(&app, request(Method::PUT, "/api/appearance", &admin, Some(json!({
            "backgroundUrl": "",
        })))).await.0,
        StatusCode::OK
    );
    let (_, _, bytes) = send(&app, request(Method::GET, &state_path, &guest, None)).await;
    assert_eq!(parse(bytes)["wallpaper"], json!({ "kind": "none" }));

    // Untrusted guests cannot search Discover or download; the old queue-download route is gone.
    assert_eq!(send(&app, request(Method::GET, &discover, &guest, None)).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        send(&app, request(Method::POST, &discover_download, &guest, Some(json!({
            "source": "youtube", "url": "https://www.youtube.com/watch?v=K0HSD_i2DvA", "title": "Song",
        })))).await.0,
        StatusCode::FORBIDDEN
    );
    let removed = format!("{guest_base}/tracks/{track_id}/download");
    assert_eq!(send(&app, request(Method::GET, &removed, &admin, None)).await.0, StatusCode::NOT_FOUND);

    assert_eq!(
        send(&app, request(Method::PATCH, &role, &admin, Some(json!({"trusted": true})))).await.0,
        StatusCode::OK
    );
    let (status, _, bytes) = send(&app, request(Method::GET, &discover, &guest, None)).await;
    assert!(
        status == StatusCode::OK || status == StatusCode::SERVICE_UNAVAILABLE,
        "unexpected discover status {status}"
    );
    if status == StatusCode::OK {
        assert!(parse(bytes)["results"].is_array());
    }
    assert_eq!(
        send(&app, request(Method::GET, &format!("{guest_base}/discover?q=test&type=playlists"), &guest, None)).await.0,
        StatusCode::BAD_REQUEST
    );

    // Downloads reuse host validation; invalid attempts count against the per-hour rate limit.
    let invalid = || json!({
        "source": "bogus", "url": "https://www.youtube.com/watch?v=K0HSD_i2DvA", "title": "Song",
    });
    for _ in 0..20 {
        assert_eq!(
            send(&app, request(Method::POST, &discover_download, &guest, Some(invalid()))).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        send(&app, request(Method::POST, &discover_download, &guest, Some(invalid()))).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        send(&app, request(Method::GET, &format!("{guest_base}/downloads/not-owned"), &guest, None)).await.0,
        StatusCode::NOT_FOUND
    );

    // A second trusted guest cannot read another guest's job IDs.
    let (_, second) = call(&app, Method::POST, "/api/listening/join", Some(json!({
        "inviteCode": invite, "displayName": "Second",
    }))).await;
    let second_id = second["guestId"].as_str().unwrap().to_string();
    let second_guest = format!("Bearer {}", second["guestToken"].as_str().unwrap());
    assert_eq!(
        send(&app, request(Method::PATCH, &format!("{host}/guests/{second_id}"), &admin, Some(json!({"trusted": true})))).await.0,
        StatusCode::OK
    );
    assert_eq!(
        send(&app, request(Method::GET, &format!("{guest_base}/downloads/not-owned"), &second_guest, None)).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn listening_guest_download_job_ownership_and_status() {
    use std::os::unix::fs::PermissionsExt;

    let data = tempfile::tempdir().unwrap();
    let lib = tempfile::tempdir().unwrap();
    let downloader = data.path().join("yt-dlp");
    let mut cfg = Config::for_paths(data.path().to_path_buf(), lib.path().to_path_buf());
    cfg.ytdlp_bin = downloader.to_string_lossy().into_owned();
    cfg.auth_setup_code = Some(TEST_SETUP_CODE.into());
    std::fs::write(
        &downloader,
        "#!/bin/sh\ncase \"$1\" in\n  --version) echo 2026.11.23;;\n  *) sleep 5; exit 1;;\nesac\n",
    )
    .unwrap();
    std::fs::set_permissions(&downloader, std::fs::Permissions::from_mode(0o755)).unwrap();

    let conn = db::open(&cfg.db_path()).unwrap();
    let parked_track = insert_track(
        &conn, "completed.mp3", "Completed", "Artist", "Album", 2024, "Pop", "mp3", 180.0, 1, 0,
    );
    let state = AppState::new(std::sync::Arc::new(std::sync::Mutex::new(conn)), cfg);
    let app = hitori::api::router(state.clone());
    let (_, _, bytes) = send(&app, auth_post("/api/auth/setup", json!({
        "setupCode": TEST_SETUP_CODE, "username": "admin", "password": TEST_PASSWORD,
    }), &[("X-Hitori-Auth-Mode", "bearer")])).await;
    let admin = format!(
        "Bearer {}",
        serde_json::from_slice::<Value>(&bytes).unwrap()["token"].as_str().unwrap()
    );
    let request = |method, uri: &str, token: &str, body: Option<Value>| {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, token);
        let body = if let Some(json) = body {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        } else {
            Body::empty()
        };
        req.body(body).unwrap()
    };
    let parse = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();

    let (_, _, bytes) = send(&app, request(Method::POST, "/api/listening/rooms", &admin, None)).await;
    let created = parse(bytes);
    let room_id = created["roomId"].as_str().unwrap().to_string();
    let invite = created["inviteCode"].as_str().unwrap().to_string();
    let host = format!("/api/listening/rooms/{room_id}");
    let guest_base = format!("/api/listening/guest/{room_id}");

    let (_, grant) = call(&app, Method::POST, "/api/listening/join", Some(json!({
        "inviteCode": invite, "displayName": "DJ Guest",
    }))).await;
    let guest_id = grant["guestId"].as_str().unwrap().to_string();
    let guest = format!("Bearer {}", grant["guestToken"].as_str().unwrap());
    assert_eq!(
        send(&app, request(Method::PATCH, &format!("{host}/guests/{guest_id}"), &admin, Some(json!({"trusted": true})))).await.0,
        StatusCode::OK
    );

    let download_path = format!("{guest_base}/discover/download");
    let (status, _, bytes) = send(&app, request(Method::POST, &download_path, &guest, Some(json!({
        "source": "youtube",
        "url": "https://www.youtube.com/watch?v=K0HSD_i2DvA",
        "title": "Song",
        "artist": "Artist",
    })))).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let queued = parse(bytes);
    let job_id = queued["id"].as_str().unwrap().to_string();
    assert!(queued["status"].is_string());
    {
        let conn = state.db.lock().unwrap();
        conn.execute(
            "UPDATE download_jobs SET status='completed', track_id=?1, updated_at=?2 WHERE id=?3",
            params![parked_track, db::now_secs(), job_id],
        )
        .unwrap();
    }

    let status_path = format!("{guest_base}/downloads/{job_id}");
    let (status, _, bytes) = send(&app, request(Method::GET, &status_path, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    let job = parse(bytes);
    assert_eq!(job["id"], job_id);
    assert_eq!(job["title"], "Song");
    assert_eq!(job["status"], "completed");
    assert_eq!(job["trackId"], parked_track);
    assert!(job.get("error").is_some());

    let (_, second) = call(&app, Method::POST, "/api/listening/join", Some(json!({
        "inviteCode": invite, "displayName": "Other",
    }))).await;
    let second_id = second["guestId"].as_str().unwrap().to_string();
    let second_guest = format!("Bearer {}", second["guestToken"].as_str().unwrap());
    assert_eq!(
        send(&app, request(Method::PATCH, &format!("{host}/guests/{second_id}"), &admin, Some(json!({"trusted": true})))).await.0,
        StatusCode::OK
    );
    assert_eq!(send(&app, request(Method::GET, &status_path, &second_guest, None)).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn listening_guest_lyrics_are_queue_scoped() {
    let e = scanned_env().await;
    let app = hitori::api::router(e.state.clone());
    let (_, _, bytes) = send(&app, auth_post("/api/auth/setup", json!({
        "setupCode": TEST_SETUP_CODE, "username": "admin", "password": TEST_PASSWORD,
    }), &[("X-Hitori-Auth-Mode", "bearer")])).await;
    let admin = format!(
        "Bearer {}",
        serde_json::from_slice::<Value>(&bytes).unwrap()["token"].as_str().unwrap()
    );
    let request = |method, uri: &str, token: &str, body: Option<Value>| {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, token);
        let body = if let Some(json) = body {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(json.to_string())
        } else {
            Body::empty()
        };
        req.body(body).unwrap()
    };
    let parse = |bytes: Vec<u8>| serde_json::from_slice::<Value>(&bytes).unwrap();
    let (lyrics_track, plain_track): (i64, i64) = {
        let conn = e.state.db.lock().unwrap();
        let lyrics = conn.query_row("SELECT id FROM tracks LIMIT 1", [], |r| r.get(0)).unwrap();
        let plain = insert_track(
            &conn, "No Lyrics.mp3", "No Lyrics", "Artist", "Album", 2024, "Pop", "mp3", 120.0, 1, 0,
        );
        (lyrics, plain)
    };

    let (_, _, bytes) = send(&app, request(Method::POST, "/api/listening/rooms", &admin, None)).await;
    let created = parse(bytes);
    let room_id = created["roomId"].as_str().unwrap().to_string();
    let invite = created["inviteCode"].as_str().unwrap().to_string();
    let host = format!("/api/listening/rooms/{room_id}");
    let (_, grant) = call(&app, Method::POST, "/api/listening/join", Some(json!({
        "inviteCode": invite, "displayName": "Guest",
    }))).await;
    let guest = format!("Bearer {}", grant["guestToken"].as_str().unwrap());
    let lyrics_path = format!("/api/listening/guest/{room_id}/tracks/{lyrics_track}/lyrics");
    let plain_path = format!("/api/listening/guest/{room_id}/tracks/{plain_track}/lyrics");

    let publish = |track_id: i64| json!({
        "queue": [track_id], "trackId": track_id, "queueIndex": 0, "positionSecs": 0.0, "playing": false,
    });
    assert_eq!(send(&app, request(Method::PUT, &format!("{host}/state"), &admin, Some(publish(lyrics_track)))).await.0, StatusCode::OK);
    let (status, headers, bytes) = send(&app, request(Method::GET, &lyrics_path, &guest, None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert!(headers[header::CONTENT_TYPE].to_str().unwrap().starts_with("application/json"));
    let lyrics = parse(bytes);
    assert!(lyrics["synced"].is_string());
    assert!(lyrics["plain"].is_string());
    assert_eq!(lyrics["source"], "sidecar");
    assert_eq!(call(&app, Method::GET, &lyrics_path, None).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(send(&app, request(Method::GET, &plain_path, &guest, None)).await.0, StatusCode::NOT_FOUND);

    assert_eq!(send(&app, request(Method::PUT, &format!("{host}/state"), &admin, Some(publish(plain_track)))).await.0, StatusCode::OK);
    assert_eq!(send(&app, request(Method::GET, &plain_path, &guest, None)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(send(&app, request(Method::GET, &lyrics_path, &guest, None)).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn cookie_pairing_token_bypasses_session_only_for_extension_cookie_writes() {
    let e = scanned_env().await;
    let app = hitori::api::router(e.state.clone());
    let (status, headers, _) = send(&app, auth_post("/api/auth/setup", json!({
        "setupCode": TEST_SETUP_CODE, "username": "admin", "password": TEST_PASSWORD,
    }), &[("Origin", "https://music.example")])).await;
    assert_eq!(status, StatusCode::CREATED);
    let cookie = headers[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_string();

    let status_req = Request::builder()
        .uri("/api/downloads/cookies")
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .unwrap();
    let (status, _, bytes) = send(&app, status_req).await;
    assert_eq!(status, StatusCode::OK);
    let pairing = serde_json::from_slice::<Value>(&bytes).unwrap()["pairingToken"]
        .as_str()
        .unwrap()
        .to_string();

    let netscape = "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t1900000000\tSID\tabc\n";
    let write = |method: Method, path: &str, token: Option<&str>, cookie: Option<&str>, csrf: bool, body: Value| {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = token {
            req = req.header("x-hitori-cookie-token", token);
        }
        if let Some(cookie) = cookie {
            req = req.header(header::COOKIE, cookie);
        }
        if csrf {
            req = req.header("x-hitori-csrf", "1");
        }
        req.body(Body::from(body.to_string())).unwrap()
    };

    // Extension-style requests: no session cookie, no CSRF, pairing token only.
    let (status, headers, _) = send(&app, write(
        Method::PUT,
        "/api/downloads/cookies",
        Some(&pairing),
        None,
        false,
        json!({ "content": netscape }),
    )).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    let (status, headers, _) = send(&app, write(
        Method::PUT,
        "/api/downloads/spotify-cookies",
        Some(&pairing),
        None,
        false,
        json!({ "cookies": [{ "name": "sp_dc", "value": "value", "domain": "spotify.com" }] }),
    )).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");

    // Invalid token reaches the handler and is rejected; missing token stays session-gated.
    assert_eq!(
        send(&app, write(Method::PUT, "/api/downloads/cookies", Some("invalid"), None, false, json!({ "content": netscape }))).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&app, write(Method::PUT, "/api/downloads/cookies", None, None, false, json!({ "content": netscape }))).await.0,
        StatusCode::UNAUTHORIZED
    );
    // Pairing token is not an auth bypass on other routes.
    assert_eq!(
        send(&app, write(Method::PUT, "/api/settings", Some(&pairing), None, false, json!({}))).await.0,
        StatusCode::UNAUTHORIZED
    );

    // Normal session writes still require the CSRF header. The cookie write is rejected before
    // the pairing-token check; a regular settings write succeeds only with CSRF.
    assert_eq!(
        send(&app, write(Method::PUT, "/api/downloads/cookies", None, Some(&cookie), false, json!({ "content": netscape }))).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(&app, write(Method::PUT, "/api/downloads/cookies", None, Some(&cookie), true, json!({ "content": netscape }))).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&app, write(Method::PUT, "/api/settings", None, Some(&cookie), false, json!({}))).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(&app, write(Method::PUT, "/api/settings", None, Some(&cookie), true, json!({}))).await.0,
        StatusCode::OK
    );

    // Pairing-only DELETE is covered by the same narrow bypass.
    assert_eq!(
        send(&app, write(Method::DELETE, "/api/downloads/spotify-cookies", Some(&pairing), None, false, json!({}))).await.0,
        StatusCode::OK
    );
}
