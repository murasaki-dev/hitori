use crate::{
    appearance, cast, devices, downloads, file_ops, library, metadata, obscura, playlists, providers, radio,
    recognition, romaji, state::AppState, stats, storage, stream,
};
use axum::{
    body::{to_bytes, Body},
    extract::{DefaultBodyLimit, Request},
    http::{header, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, patch, post, put},
    Json, Router,
};
use rust_embed::RustEmbed;
use serde_json::json;
use tower_http::{cors::CorsLayer, trace::TraceLayer};

#[derive(RustEmbed)]
#[folder = "web/build/"]
struct Assets;

/// Turn framework-generated plain-text rejections (bad path/query/JSON, 405, ...) into `{ "error": ... }`.
async fn json_errors(req: Request, next: Next) -> Response {
    let resp = next.run(req).await;
    let status = resp.status();
    if !(status.is_client_error() || status.is_server_error()) {
        return resp;
    }
    let ct = resp.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    if ct.starts_with("application/json") {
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

fn asset_response(path: &str, cache: &'static str) -> Option<Response> {
    let file = Assets::get(path)?;
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let mut r = Response::new(Body::from(file.data.into_owned()));
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_str(mime.as_ref()).unwrap());
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Some(r)
}

/// Serve embedded SvelteKit build; unknown routes fall back to index.html (client-side routing).
async fn spa(method: Method, uri: Uri) -> Response {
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
        if let Some(r) = asset_response(path, cache) {
            return r;
        }
        for candidate in [format!("{path}.html"), format!("{}/index.html", path.trim_end_matches('/'))] {
            if let Some(r) = asset_response(&candidate, revalidate) {
                return r;
            }
        }
        // A missing file with an extension is a real 404, not a client route.
        if path.rsplit('/').next().map(|s| s.contains('.')).unwrap_or(false) {
            return api_not_found().await;
        }
    }
    for index in ["index.html", "200.html"] {
        if let Some(r) = asset_response(index, revalidate) {
            return r;
        }
    }
    (StatusCode::NOT_FOUND, Json(json!({ "error": "Web UI is not built into this binary" }))).into_response()
}

pub fn router(state: AppState) -> Router {
    Router::new()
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
        .route("/api/tracks/{id}/stream", get(stream::stream_track))
        .route(
            "/api/tracks/{id}/artwork",
            post(library::upload_track_artwork).delete(library::delete_track_artwork),
        )
        .route("/api/tracks/{id}/lyrics", get(library::get_lyrics).put(library::put_lyrics))
        .route("/api/lyrics/romaji", post(romaji::convert_handler))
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
        .route("/uploads/{name}", get(appearance::serve_upload))
        .route("/artwork/{name}", get(appearance::serve_artwork))
        // devices / companion
        .route("/api/devices", get(devices::list))
        .route("/api/devices/register", post(devices::register))
        .route("/api/devices/{id}/heartbeat", post(devices::heartbeat))
        .route("/api/devices/{id}/command", post(devices::command))
        // cast
        .route("/api/cast/discover", get(cast::discover))
        .route("/api/cast/pair", post(cast::pair))
        .route("/api/cast/unpair", post(cast::unpair))
        .route("/api/cast/status", get(cast::status))
        .route("/api/cast/play", post(cast::play))
        .route("/api/cast/command", post(cast::command))
        // providers
        .route("/api/providers", get(providers::list))
        .route("/api/providers/{id}", put(providers::toggle))
        // web search (Obscura) & downloads (yt-dlp / spotdl)
        .route("/api/web-search", get(obscura::web_search_handler))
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
        .layer(DefaultBodyLimit::max(12 * 1024 * 1024))
        .layer(middleware::from_fn(json_errors))
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
