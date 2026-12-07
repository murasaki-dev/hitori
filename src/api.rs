use crate::{
    appearance, auth, cast, devices, downloads, file_ops, library, listening, metadata, obscura, playlists, providers, radio,
    recognition, romaji, state::AppState, stats, storage, stream,
};
use axum::{
    body::{to_bytes, Body, Bytes},
    extract::{DefaultBodyLimit, Request},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post, put},
    Extension, Json, Router,
};
use rust_embed::RustEmbed;
use serde_json::json;
use tower_http::trace::TraceLayer;

#[derive(RustEmbed)]
#[folder = "web/build/"]
struct Assets;

/// Turn framework-generated plain-text rejections (bad path/query/JSON, 405, ...) into `{ "error": ... }`.
async fn json_errors(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let status = resp.status();
    let json = resp.headers().get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("application/json"));
    if json || status.is_client_error() || status.is_server_error() {
        resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    }
    if !(status.is_client_error() || status.is_server_error()) {
        return resp;
    }
    if json {
        return resp;
    }
    let (mut parts, body) = resp.into_parts();
    let bytes = to_bytes(body, 64 * 1024).await.unwrap_or_default();
    let mut msg = String::from_utf8_lossy(&bytes).trim().to_string();
    if msg.is_empty() {
        msg = status.canonical_reason().unwrap_or("Error").to_string();
    }
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.remove(header::CONTENT_TYPE);
    let mut r = (status, Json(json!({ "error": msg }))).into_response();
    for (k, v) in parts.headers.iter() {
        r.headers_mut().insert(k.clone(), v.clone());
    }
    r
}

async fn api_not_found() -> Response {
    (StatusCode::NOT_FOUND, Json(json!({ "error": "Not found" }))).into_response()
}

pub(crate) fn content_etag(hash: [u8; 32]) -> String {
    format!("\"{}\"", hash.iter().map(|byte| format!("{byte:02x}")).collect::<String>())
}

fn matches_etag(headers: &HeaderMap, etag: &str) -> bool {
    headers.get_all(header::IF_NONE_MATCH).iter().any(|value| {
        let Ok(value) = value.to_str() else { return false };
        let mut quoted = false;
        value.split(|ch| {
            if ch == '"' {
                quoted = !quoted;
            }
            ch == ',' && !quoted
        }).any(|tag| {
            let tag = tag.trim();
            tag == "*" || tag.strip_prefix("W/").unwrap_or(tag) == etag
        })
    })
}

pub(crate) fn cached_bytes(
    method: &Method,
    headers: &HeaderMap,
    mime: &str,
    cache: &'static str,
    etag: Option<String>,
    bytes: Bytes,
) -> Response {
    let mut response = Response::builder().header(header::CACHE_CONTROL, cache);
    if let Some(etag) = etag {
        response = response.header(header::ETAG, &etag);
        if matches_etag(headers, &etag) {
            return response.status(StatusCode::NOT_MODIFIED).body(Body::empty()).unwrap();
        }
    }
    response = response.header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, bytes.len());
    response.body(if *method == Method::HEAD { Body::empty() } else { Body::from(bytes) }).unwrap()
}

fn asset_response(path: &str, cache: &'static str, method: &Method, headers: &HeaderMap) -> Option<Response> {
    let file = Assets::get(path)?;
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let (cache, etag) = if mime.essence_str() == "application/json" {
        ("private, no-store", None)
    } else {
        (cache, Some(content_etag(file.metadata.sha256_hash())))
    };
    Some(cached_bytes(
        method, headers, mime.as_ref(), cache, etag,
        Bytes::from(file.data.into_owned()),
    ))
}

/// Serve embedded SvelteKit build; unknown routes fall back to index.html (client-side routing).
async fn spa(method: Method, uri: Uri, headers: HeaderMap) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return (StatusCode::METHOD_NOT_ALLOWED, Json(json!({ "error": "Method not allowed" }))).into_response();
    }
    let path = uri.path().trim_start_matches('/');
    if path == "api" || path.starts_with("api/") {
        return api_not_found().await;
    }
    let immutable = "public, max-age=31536000, immutable";
    let revalidate = "no-cache";
    if !path.is_empty() {
        let cache = if path.starts_with("_app/immutable/") { immutable } else { revalidate };
        if let Some(r) = asset_response(path, cache, &method, &headers) {
            return r;
        }
        for candidate in [format!("{path}.html"), format!("{}/index.html", path.trim_end_matches('/'))] {
            if let Some(r) = asset_response(&candidate, revalidate, &method, &headers) {
                return r;
            }
        }
        // A missing file with an extension is a real 404, not a client route.
        if path.rsplit('/').next().map(|s| s.contains('.')).unwrap_or(false) {
            return api_not_found().await;
        }
    }
    for index in ["index.html", "200.html"] {
        if let Some(r) = asset_response(index, revalidate, &method, &headers) {
            return r;
        }
    }
    (StatusCode::NOT_FOUND, Json(json!({ "error": "Web UI is not built into this binary" }))).into_response()
}

pub fn router(state: AppState) -> Router {
    let auth = auth::Auth::new(state.clone());
    let auth_routes = Router::new()
        .route("/api/auth/status", get(auth::status))
        .route("/api/auth/setup", post(auth::setup))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .layer(DefaultBodyLimit::max(4096));
    // These exact routes perform their own invite or room-token authorization.
    let guest_routes = Router::new()
        .route("/api/listening/join", post(listening::join))
        .route("/api/listening/guest/{room_id}/state", get(listening::guest_state))
        .route("/api/listening/guest/{room_id}/search", get(listening::guest_search))
        .route("/api/listening/guest/{room_id}/requests", get(listening::guest_requests).post(listening::request_track))
        .route("/api/listening/guest/{room_id}/control", post(listening::guest_control))
        .route("/api/listening/guest/{room_id}/discover", get(listening::guest_discover))
        .route(
            "/api/listening/guest/{room_id}/discover/download",
            post(listening::guest_discover_download),
        )
        .route(
            "/api/listening/guest/{room_id}/downloads/{job_id}",
            get(listening::guest_download_status),
        )
        .route("/api/listening/guest/{room_id}/wallpaper", get(listening::guest_wallpaper))
        .route("/api/listening/guest/{room_id}/background", get(listening::guest_background))
        .route("/api/listening/guest/{room_id}/artwork", get(listening::guest_background))
        .route("/api/listening/guest/{room_id}/tracks/{track_id}/stream", get(listening::guest_audio))
        .route("/api/listening/guest/{room_id}/tracks/{track_id}/lyrics", get(listening::guest_lyrics))
        .route("/api/listening/guest/{room_id}/tracks/{track_id}/artwork", get(listening::guest_artwork))
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn(listening::uncached));
    Router::new()
        .merge(auth_routes)
        .route("/api/listening/rooms", post(listening::create))
        .route("/api/listening/saved-rooms", get(listening::list_saved_rooms).post(listening::create_saved_room))
        .route("/api/listening/saved-rooms/artwork", get(listening::list_saved_room_artworks))
        .route("/api/listening/saved-rooms/artwork/{id}", get(listening::host_saved_room_artwork))
        .route(
            "/api/listening/saved-rooms/{id}",
            patch(listening::update_saved_room).delete(listening::delete_saved_room),
        )
        .route("/api/listening/saved-rooms/{id}/start", post(listening::start_saved_room))
        .route("/api/listening/rooms/{room_id}", axum::routing::delete(listening::close))
        .route("/api/listening/rooms/{room_id}/state", get(listening::host_state).put(listening::publish))
        .route(
            "/api/listening/rooms/{room_id}/background",
            patch(listening::update_room_background),
        )
        .route("/api/listening/rooms/{room_id}/invite", post(listening::rotate_invite).delete(listening::revoke_invite))
        .route("/api/listening/rooms/{room_id}/guests", get(listening::list_guests))
        .route(
            "/api/listening/rooms/{room_id}/guests/{guest_id}",
            axum::routing::delete(listening::kick_guest).patch(listening::set_guest_role),
        )
        .route("/api/listening/rooms/{room_id}/commands", get(listening::list_commands))
        .route(
            "/api/listening/rooms/{room_id}/commands/ack",
            post(listening::ack_commands),
        )
        .route("/api/listening/rooms/{room_id}/requests", get(listening::list_requests))
        .route("/api/listening/rooms/{room_id}/requests/{request_id}/approve", post(listening::approve_request))
        .route("/api/listening/rooms/{room_id}/requests/{request_id}/dismiss", post(listening::dismiss_request))
        .route("/api/health", get(library::health))
        // library
        .route("/api/tracks", get(library::list_tracks))
        .route("/api/tags", get(library::list_tags))
        .route("/api/tracks/tags/batch", post(library::batch_track_tags))
        .route("/api/tracks/delete/batch", post(library::batch_delete_tracks))
        .route("/api/tracks/organize/batch", post(file_ops::batch_organize_handler))
        .route(
            "/api/tracks/{id}",
            get(library::track_detail)
                .patch(library::patch_track)
                .delete(library::delete_track),
        )
        .route("/api/tracks/{id}/tags", put(library::put_track_tags))
        .route("/api/tracks/{id}/playlists", get(playlists::track_playlists))
        .route("/api/tracks/{id}/save-for-later", post(playlists::save_for_later))
        .route("/api/tracks/{id}/stream", get(stream::stream_track))
        .route(
            "/api/tracks/{id}/artwork",
            post(library::upload_track_artwork).delete(library::delete_track_artwork),
        )
        .route("/api/tracks/{id}/lyrics", get(library::get_lyrics).put(library::put_lyrics))
        .route("/api/lyrics/romaji", post(romaji::convert_handler))
        .route("/api/lyrics/translate", post(romaji::translate_handler))
        .route("/api/lyrics/search", get(metadata::search_lyrics_handler))
        .route("/api/tracks/{id}/refresh/lyrics", post(metadata::refresh_lyrics_handler))
        .route("/api/tracks/{id}/refresh/artwork", post(metadata::refresh_artwork_handler))
        .route("/api/tracks/{id}/recognize", post(recognition::recognize_track_handler))
        .route("/api/tracks/{id}/match", post(recognition::match_track_handler))
        .route("/api/tracks/{id}/organize/preview", post(file_ops::preview_handler))
        .route("/api/tracks/{id}/organize", post(file_ops::organize_handler))
        .route("/api/recognition/search", get(recognition::search_handler))
        .route("/api/recognition/lookup", get(recognition::lookup_url_handler))
        .route("/api/recognition/auto", post(recognition::auto_recognize_handler))
        .route("/api/recognition/status", get(recognition::auto_status_handler))
        .route("/api/recognition/cancel", post(recognition::auto_cancel_handler))
        .route("/api/albums", get(library::albums))
        .route("/api/artists", get(library::artists))
        .route("/api/library", get(library::library_status))
        .route("/api/library/duplicates", get(library::find_duplicates))
        .route(
            "/api/library/source",
            get(storage::get_source).put(storage::put_source),
        )
        .route("/api/library/smb/test", post(storage::smb_test))
        .route("/api/library/smb/browse", post(storage::smb_browse))
        .route("/api/folders", get(library::folders))
        .route("/api/metadata/enrich", post(library::start_enrich))
        .route("/api/library/scan", post(library::start_scan))
        .route("/api/settings", get(library::get_settings).put(library::put_settings))
        .route("/api/automatic-playlists/status", get(crate::audiomuse::status))
        .route("/api/automatic-playlists/generate", post(crate::audiomuse::generate))
        .route("/api/recommendations", get(crate::audiomuse::get_recommendations))
        .route("/api/recommendations/refresh", post(crate::audiomuse::trigger_refresh))
        .route(
            "/api/recommendations/playlists/{id}",
            get(crate::audiomuse::get_recommendation_playlist),
        )
        .route(
            "/api/recommendations/playlists/{id}/save",
            post(crate::audiomuse::save_recommendation_playlist),
        )
        // playlists
        .route("/api/playlists", get(playlists::list).post(playlists::create))
        .route(
            "/api/playlists/{id}",
            get(playlists::get).patch(playlists::patch).delete(playlists::delete),
        )
        .route("/api/playlists/{id}/tracks", post(playlists::add_tracks))
        .route("/api/playlists/{id}/tracks/{entry_id}", axum::routing::delete(playlists::remove_entry))
        .route("/api/playlists/{id}/reorder", put(playlists::reorder))
        // internet radio
        .route("/api/radio", get(radio::list).post(radio::create))
        .route("/api/radio/import", post(radio::import))
        .route("/api/radio/{id}", patch(radio::patch).delete(radio::delete))
        .route("/api/radio/{id}/played", post(radio::played))
        .route("/api/radio/{id}/metadata", get(radio::metadata))
        // stats
        .route("/api/stats/play", post(stats::post_play))
        .route("/api/stats", get(stats::get_stats))
        // appearance
        .route("/api/appearance", get(appearance::get_appearance).put(appearance::put_appearance))
        .route("/api/appearance/reset", post(appearance::reset_appearance))
        .route("/api/appearance/export", get(appearance::export_appearance))
        .route("/api/appearance/import", post(appearance::import_appearance))
        .route("/api/uploads/{kind}", post(appearance::upload))
        .route("/uploads/{name}", get(appearance::serve_session_upload))
        .route("/artwork/{name}", get(appearance::serve_session_artwork))
        // devices / companion
        .route("/api/devices", get(devices::list))
        .route("/api/devices/register", post(devices::register))
        .route("/api/devices/{id}/heartbeat", post(devices::heartbeat))
        .route("/api/devices/{id}/command", post(devices::command))
        .route("/api/mediabridge/status", get(crate::mediabridge::client_status))
        .route("/api/mediabridge/play", post(crate::mediabridge::client_play))
        .route("/api/mediabridge/command", post(crate::mediabridge::client_command))
        .route("/api/mediabridge/clients", get(crate::mediabridge::clients).post(crate::mediabridge::create_client))
        .route("/api/mediabridge/clients/{id}", put(crate::mediabridge::update_client).delete(crate::mediabridge::delete_client))
        // cast
        .route("/api/cast/discover", get(cast::discover))
        .route("/api/cast/pair", post(cast::pair))
        .route("/api/cast/unpair", post(cast::unpair))
        .route("/api/cast/status", get(cast::status))
        .route("/api/cast/media", post(cast::media))
        .route("/api/cast/play", post(cast::play))
        .route("/api/cast/command", post(cast::command))
        // providers
        .route("/api/providers", get(providers::list))
        .route("/api/providers/{id}", put(providers::toggle))
        // web search (Obscura) & downloads (yt-dlp / spotdl)
        .route("/api/web-search", get(obscura::web_search_handler))
        .route("/api/discover/spotify-home", get(downloads::spotify_home_handler))
        .route("/api/acquisition/tools", get(obscura::tools_handler))
        .route(
            "/api/downloads",
            get(downloads::list_downloads_handler).post(downloads::create_download_handler),
        )
        .route(
            "/api/downloads/playlist",
            post(downloads::create_playlist_download_handler),
        )
        .route(
            "/api/downloads/playlist/preview",
            post(downloads::preview_playlist_handler),
        )
        .route(
            "/api/downloads/cancel-queued",
            post(downloads::cancel_queued_downloads_handler),
        )
        .route(
            "/api/downloads/cookies",
            get(downloads::get_cookies_handler)
                .put(downloads::put_cookies_handler)
                .delete(downloads::delete_cookies_handler),
        )
        .route(
            "/api/downloads/spotify-cookies",
            get(downloads::get_spotify_cookies_handler)
                .put(downloads::put_spotify_cookies_handler)
                .delete(downloads::delete_spotify_cookies_handler),
        )
        .route(
            "/api/downloads/{id}",
            get(downloads::get_download_handler).delete(downloads::delete_download_handler),
        )
        .fallback(spa)
        .layer(middleware::from_fn(auth::guard))
        .merge(guest_routes)
        .nest("/audiomuse/catalog", crate::audiomuse_catalog::router())
        .layer(DefaultBodyLimit::max(12 * 1024 * 1024))
        .layer(middleware::from_fn(json_errors))
        .layer(Extension(crate::mediabridge::MediaBridge::new(&state.cfg)))
        .layer(Extension(auth))
        .layer(Extension(listening::Listening::default()))
        .layer(TraceLayer::new_for_http().make_span_with(|req: &Request| {
            tracing::debug_span!("http", method = %req.method(), path = %req.uri().path())
        }))
        .with_state(state)
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;

    async fn send(router: &Router, request: Request) -> Response {
        router.clone().oneshot(request).await.unwrap()
    }

    #[tokio::test]
    async fn phone_cast_signs_media_without_a_receiver() {
        let directory = tempfile::tempdir().unwrap();
        let mut cfg = crate::config::Config::for_paths(directory.path().into(), directory.path().into());
        cfg.auth_setup_code = Some("cast-test-code".into());
        let conn = crate::db::open_memory().unwrap();
        conn.execute(
            "INSERT INTO tracks(id,path,title,artist,album_artist,album,format,duration_secs,size_bytes,mtime_secs,added_at)
             VALUES (1,'fixture.mp3','Fixture','Artist','Artist','Album','mp3',30,0,0,0)",
            [],
        ).unwrap();
        let app = AppState::new(Arc::new(Mutex::new(conn)), cfg);
        let router = router(app);
        let setup = Request::builder().method(Method::POST).uri("/api/auth/setup")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"setupCode":"cast-test-code","username":"admin","password":"test-password"}"#))
            .unwrap();
        let setup = send(&router, setup).await;
        assert_eq!(setup.status(), StatusCode::CREATED);
        let cookie = setup.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap();
        let request = |cookie: Option<&str>, id| {
            let mut builder = Request::builder().method(Method::POST).uri("/api/cast/media")
                .header(header::HOST, "hitori.test")
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(cookie) = cookie {
                builder = builder.header(header::COOKIE, cookie).header("x-hitori-csrf", "1");
            }
            builder.body(Body::from(format!(r#"{{"trackId":{id}}}"#))).unwrap()
        };
        assert_eq!(send(&router, request(None, 1)).await.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(send(&router, request(Some(cookie), 0)).await.status(), StatusCode::BAD_REQUEST);
        let response = send(&router, request(Some(cookie), 1)).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "private, no-store");
        let media: serde_json::Value = serde_json::from_slice(
            &to_bytes(response.into_body(), 2048).await.unwrap()
        ).unwrap();
        assert_eq!(media["trackId"], 1);
        assert_eq!(media["contentType"], "audio/mpeg");
        assert_eq!(media["durationSecs"], 30.0);
        let token = media["url"].as_str().unwrap()
            .strip_prefix("http://hitori.test/api/tracks/1/stream?castToken=").unwrap();
        assert!(!token.is_empty());
        let wrong_track = Request::builder().uri(format!("/api/tracks/2/stream?castToken={token}"))
            .body(Body::empty()).unwrap();
        assert_eq!(send(&router, wrong_track).await.status(), StatusCode::UNAUTHORIZED);
    }


    #[tokio::test]
    async fn cache_embedded_assets_and_keep_shell_fresh() {
        let directory = tempfile::tempdir().unwrap();
        let cfg = crate::config::Config::for_paths(directory.path().into(), directory.path().into());
        let app = AppState::new(Arc::new(Mutex::new(crate::db::open_memory().unwrap())), cfg);
        let router = router(app);
        let request = |method, path: &str, tag: Option<&str>| {
            let mut req = Request::builder().method(method).uri(path);
            if let Some(tag) = tag {
                req = req.header(header::IF_NONE_MATCH, tag);
            }
            req.body(Body::empty()).unwrap()
        };

        let asset = send(&router, request(Method::GET, "/favicon.svg", None)).await;
        assert_eq!(asset.status(), StatusCode::OK);
        assert_eq!(asset.headers()[header::CACHE_CONTROL], "no-cache");
        let etag = asset.headers()[header::ETAG].to_str().unwrap().to_owned();
        assert!(etag.starts_with('"') && etag.ends_with('"'));
        let unchanged = send(&router, request(Method::GET, "/favicon.svg", Some(&format!("\"other,tag\", W/{etag}")))).await;
        assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(unchanged.headers()[header::ETAG], etag);
        assert!(to_bytes(unchanged.into_body(), 0).await.unwrap().is_empty());
        let head = send(&router, request(Method::HEAD, "/favicon.svg", None)).await;
        assert_eq!(head.headers()[header::ETAG], etag);
        assert!(to_bytes(head.into_body(), 0).await.unwrap().is_empty());

        let shell = send(&router, request(Method::GET, "/", Some(&etag))).await;
        assert_eq!(shell.status(), StatusCode::OK);
        assert_eq!(shell.headers()[header::CACHE_CONTROL], "no-cache");
        assert_ne!(shell.headers()[header::ETAG], etag);

        let bundle = Assets::iter().find(|name| name.starts_with("_app/immutable/")).unwrap();
        let bundle = send(&router, request(Method::GET, &format!("/{bundle}"), None)).await;
        assert_eq!(bundle.headers()[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
        let missing = send(&router, request(Method::GET, "/missing.svg", Some("*"))).await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        assert_eq!(missing.headers()[header::CACHE_CONTROL], "private, no-store");

        let json = send(&router, request(Method::GET, "/_app/version.json", Some("*"))).await;
        assert_eq!(json.status(), StatusCode::OK);
        assert_eq!(json.headers()[header::CACHE_CONTROL], "private, no-store");
    }

    #[tokio::test]
    async fn cache_images_only_after_session_authentication() {
        let directory = tempfile::tempdir().unwrap();
        let mut cfg = crate::config::Config::for_paths(directory.path().into(), directory.path().into());
        cfg.auth_setup_code = Some("cache-test-code".into());
        tokio::fs::create_dir_all(cfg.artwork_dir()).await.unwrap();
        let name = format!("{}.png", "a".repeat(64));
        let file = cfg.artwork_dir().join(&name);
        tokio::fs::write(&file, b"original").await.unwrap();
        let app = AppState::new(Arc::new(Mutex::new(crate::db::open_memory().unwrap())), cfg);
        let router = router(app.clone());
        let setup = Request::builder()
            .method(Method::POST)
            .uri("/api/auth/setup")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"setupCode":"cache-test-code","username":"admin","password":"test-password"}"#))
            .unwrap();
        let setup = send(&router, setup).await;
        assert_eq!(setup.status(), StatusCode::CREATED);
        assert_eq!(setup.headers()[header::CACHE_CONTROL], "private, no-store");
        let cookie = setup.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
        let path = format!("/artwork/{name}");
        let request = |uri: &str, authenticated: bool, etag: &str| {
            let mut req = Request::builder().uri(uri).header(header::IF_NONE_MATCH, etag);
            if authenticated {
                req = req.header(header::COOKIE, &cookie);
            }
            req.body(Body::empty()).unwrap()
        };
        let original = send(&router, request(&path, true, "\"miss\"")).await;
        assert_eq!(original.status(), StatusCode::OK);
        assert_eq!(original.headers()[header::CACHE_CONTROL], "private, no-cache");
        let etag = original.headers()[header::ETAG].to_str().unwrap().to_owned();
        assert_eq!(to_bytes(original.into_body(), 100).await.unwrap(), "original");

        let unchanged = send(&router, request(&path, true, &etag)).await;
        assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(unchanged.headers()[header::ETAG], etag);
        assert_eq!(unchanged.headers()[header::CACHE_CONTROL], "private, no-cache");
        assert!(to_bytes(unchanged.into_body(), 0).await.unwrap().is_empty());
        let unauthorized = send(&router, request(&path, false, &etag)).await;
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(unauthorized.headers()[header::CACHE_CONTROL], "private, no-store");
        assert!(!unauthorized.headers().contains_key(header::ETAG));

        tokio::fs::write(&file, b"changed").await.unwrap();
        let changed = send(&router, request(&path, true, &etag)).await;
        assert_eq!(changed.status(), StatusCode::OK);
        assert_ne!(changed.headers()[header::ETAG], etag);
        assert_eq!(to_bytes(changed.into_body(), 100).await.unwrap(), "changed");

        let upload = Request::builder()
            .method(Method::POST)
            .uri("/api/uploads/logo")
            .header(header::COOKIE, &cookie)
            .header("x-hitori-csrf", "1")
            .header(header::CONTENT_TYPE, "image/png")
            .body(Body::from(&b"\x89PNG\r\n\x1a\nfixture"[..]))
            .unwrap();
        let upload = send(&router, upload).await;
        assert_eq!(upload.status(), StatusCode::CREATED);
        assert_eq!(upload.headers()[header::CACHE_CONTROL], "private, no-store");
        let payload: serde_json::Value = serde_json::from_slice(
            &to_bytes(upload.into_body(), 1024).await.unwrap()
        ).unwrap();
        let upload_path = payload["url"].as_str().unwrap();
        let uploaded = send(&router, request(upload_path, true, "\"miss\"")).await;
        assert_eq!(uploaded.status(), StatusCode::OK);
        assert_eq!(uploaded.headers()[header::CACHE_CONTROL], "private, no-cache");
        let upload_tag = uploaded.headers()[header::ETAG].to_str().unwrap().to_owned();
        let unchanged_upload = send(&router, request(upload_path, true, &upload_tag)).await;
        assert_eq!(unchanged_upload.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(unchanged_upload.headers()[header::ETAG], upload_tag);
        assert_eq!(unchanged_upload.headers()[header::VARY], "Cookie, Authorization, Sec-Fetch-Site");
        let mut cross_site = request(upload_path, true, &upload_tag);
        cross_site.headers_mut().insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        let cross_site = send(&router, cross_site).await;
        assert_eq!(cross_site.status(), StatusCode::OK);
        assert_eq!(cross_site.headers()[header::CACHE_CONTROL], "private, no-store");
        assert!(!cross_site.headers().contains_key(header::ETAG));

        let logout = Request::builder()
            .method(Method::POST)
            .uri("/api/auth/logout")
            .header(header::COOKIE, &cookie)
            .header("x-hitori-csrf", "1")
            .body(Body::empty())
            .unwrap();
        assert!(send(&router, logout).await.status().is_success());
        let logged_out = send(&router, request(&path, true, "*")).await;
        assert_eq!(logged_out.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(logged_out.headers()[header::CACHE_CONTROL], "private, no-store");

        let logged_out_upload = send(&router, request(upload_path, true, &upload_tag)).await;
        assert_eq!(logged_out_upload.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(logged_out_upload.headers()[header::CACHE_CONTROL], "private, no-store");

        let auth = auth::Auth::new(app.clone());
        let signed_path = format!("{path}?castToken={}", auth.cast_token(&path));
        let signed_router = Router::new()
            .route("/artwork/{name}", get(appearance::serve_session_artwork))
            .layer(middleware::from_fn(auth::guard))
            .layer(Extension(auth))
            .with_state(app);
        let signed = send(&signed_router, request(&signed_path, false, "*")).await;
        assert_eq!(signed.status(), StatusCode::OK);
        assert_eq!(signed.headers()[header::CACHE_CONTROL], "private, no-store");
        assert!(!signed.headers().contains_key(header::ETAG));
    }
}



