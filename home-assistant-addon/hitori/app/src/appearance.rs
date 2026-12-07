use crate::{
    db::{get_setting, set_setting},
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{
    body::Bytes,
    extract::{FromRequest, Multipart, Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

pub const MAX_UPLOAD: usize = 10 * 1024 * 1024;
pub const UPLOAD_KINDS: &[&str] = &["background", "banner", "logo", "favicon", "playlist", "radio"];
const URL_KEYS: &[&str] = &["backgroundUrl", "bannerUrl", "logoUrl", "faviconUrl"];

/// Detect image type from magic bytes (png, jpg, gif, webp, ico).
pub fn image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(&[0, 0, 1, 0]) {
        Some("ico")
    } else {
        None
    }
}

pub fn mime_for_image(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

pub fn default_appearance() -> Map<String, Value> {
    let v = json!({
        "siteName": "Hitori",
        "tagline": "",
        "theme": "dark",
        "accentColor": "#b6a0ff",
        "uiOpacity": 94,
        "glassBlur": 16,
        "backgroundDim": 35,
        "nowPlayingOpacity": 88,
        "sidebarSide": "left",
        "sidebarCollapsed": false,
        "sidebarWidth": 220,
        "defaultView": "grid",
        "backgroundUrl": "",
        "bannerUrl": "",
        "logoUrl": "",
        "faviconUrl": "",
        "publicBaseUrl": "",
    });
    v.as_object().unwrap().clone()
}

pub fn load_appearance(conn: &rusqlite::Connection) -> Map<String, Value> {
    let mut out = default_appearance();
    if let Some(Value::Object(saved)) = get_setting(conn, "appearance").and_then(|s| serde_json::from_str(&s).ok()) {
        for (k, v) in saved {
            if out.contains_key(&k) {
                out.insert(k, v);
            }
        }
    }
    out
}

fn valid_url_value(v: &str) -> bool {
    v.is_empty()
        || (v.starts_with("/uploads/") && !v.contains(".."))
        || v.starts_with("http://")
        || v.starts_with("https://")
}

/// Validate a patch and merge into `current`. Unknown keys are rejected.
pub fn merge_appearance(current: &mut Map<String, Value>, patch: &Map<String, Value>) -> ApiResult<()> {
    let defaults = default_appearance();
    for (k, v) in patch {
        let Some(def) = defaults.get(k) else {
            return Err(ApiError::bad_request(format!("Unknown appearance field: {k}")));
        };
        match (def, v) {
            (Value::String(_), Value::String(s)) => {
                if s.chars().count() > 500 || s.chars().any(char::is_control) {
                    return Err(ApiError::bad_request(format!("{k} is too long or has control characters")));
                }
                if (URL_KEYS.contains(&k.as_str())) && !valid_url_value(s) {
                    return Err(ApiError::bad_request(format!("{k} must be empty, /uploads/..., or http(s)://")));
                }
                if k == "publicBaseUrl" && !s.is_empty() && !(s.starts_with("http://") || s.starts_with("https://")) {
                    return Err(ApiError::bad_request("publicBaseUrl must start with http:// or https://"));
                }
                let s = if k == "publicBaseUrl" { s.trim_end_matches('/').to_string() } else { s.clone() };
                let allowed: Option<&[&str]> = match k.as_str() {
                    "theme" => Some(&["dark", "light", "system"]),
                    "sidebarSide" => Some(&["left", "right"]),
                    "defaultView" => Some(&["grid", "list"]),
                    _ => None,
                };
                if let Some(a) = allowed {
                    if !a.contains(&s.as_str()) {
                        return Err(ApiError::bad_request(format!("{k} must be one of: {}", a.join(", "))));
                    }
                }
                current.insert(k.clone(), Value::String(s));
            }
            (Value::Bool(_), Value::Bool(_)) => {
                current.insert(k.clone(), v.clone());
            }
            (Value::Number(_), Value::Number(n)) => {
                let (lo, hi) = match k.as_str() {
                    "uiOpacity" | "nowPlayingOpacity" => (40.0, 100.0),
                    "glassBlur" => (0.0, 40.0),
                    "backgroundDim" => (0.0, 85.0),
                    "sidebarWidth" => (180.0, 340.0),
                    _ => (0.0, 100.0),
                };
                let f = n.as_f64().unwrap_or(f64::NAN);
                if !f.is_finite() || f < lo || f > hi {
                    return Err(ApiError::bad_request(format!("{k} must be a number between {lo} and {hi}")));
                }
                current.insert(k.clone(), v.clone());
            }
            _ => return Err(ApiError::bad_request(format!("{k} has the wrong type"))),
        }
    }
    Ok(())
}

fn save(conn: &rusqlite::Connection, a: &Map<String, Value>) -> ApiResult<()> {
    set_setting(conn, "appearance", &Value::Object(a.clone()).to_string())?;
    Ok(())
}

pub async fn get_appearance(State(app): State<AppState>) -> Json<Value> {
    let conn = app.db.lock().unwrap();
    Json(Value::Object(load_appearance(&conn)))
}

pub async fn put_appearance(State(app): State<AppState>, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let patch = body.as_object().ok_or_else(|| ApiError::bad_request("Expected a JSON object"))?;
    let conn = app.db.lock().unwrap();
    let mut cur = load_appearance(&conn);
    merge_appearance(&mut cur, patch)?;
    save(&conn, &cur)?;
    Ok(Json(Value::Object(cur)))
}

pub async fn reset_appearance(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let conn = app.db.lock().unwrap();
    let d = default_appearance();
    save(&conn, &d)?;
    Ok(Json(Value::Object(d)))
}

pub async fn export_appearance(State(app): State<AppState>) -> Response {
    let conn = app.db.lock().unwrap();
    let body = json!({ "hitori": "appearance", "version": 1, "appearance": load_appearance(&conn) });
    let mut resp = Json(body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"hitori-appearance.json\""),
    );
    resp
}

pub async fn import_appearance(State(app): State<AppState>, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let obj = body
        .get("appearance")
        .and_then(|a| a.as_object())
        .or_else(|| body.as_object())
        .ok_or_else(|| ApiError::bad_request("Expected an appearance export object"))?;
    let conn = app.db.lock().unwrap();
    let mut next = default_appearance();
    merge_appearance(&mut next, obj)?;
    save(&conn, &next)?;
    Ok(Json(Value::Object(next)))
}

/// Validate and persist an uploaded image; returns (file name, size).
pub fn save_upload(dir: &std::path::Path, bytes: &[u8]) -> ApiResult<(String, usize)> {
    if bytes.is_empty() {
        return Err(ApiError::bad_request("Empty upload"));
    }
    if bytes.len() > MAX_UPLOAD {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "Image must be 10 MiB or smaller"));
    }
    let ext = image_ext(bytes).ok_or_else(|| {
        ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Upload a PNG, JPEG, WebP, GIF or ICO image")
    })?;
    std::fs::create_dir_all(dir)?;
    let name = format!("{}.{ext}", uuid::Uuid::new_v4());
    std::fs::write(dir.join(&name), bytes)?;
    Ok((name, bytes.len()))
}

pub async fn upload(
    State(app): State<AppState>,
    Path(kind): Path<String>,
    req: Request,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if !UPLOAD_KINDS.contains(&kind.as_str()) {
        return Err(ApiError::bad_request("Unknown upload kind (background|banner|logo|favicon|playlist|radio)"));
    }
    let is_multipart = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_ascii_lowercase().starts_with("multipart/form-data"))
        .unwrap_or(false);
    let bytes: Bytes = if is_multipart {
        let mut mp = Multipart::from_request(req, &())
            .await
            .map_err(|e| ApiError::bad_request(e.body_text()))?;
        let mut found = None;
        while let Some(field) = mp.next_field().await.map_err(|e| ApiError::bad_request(e.body_text()))? {
            if field.file_name().is_some() || field.name() == Some("file") {
                found = Some(field.bytes().await.map_err(|e| ApiError::bad_request(e.body_text()))?);
                break;
            }
        }
        found.ok_or_else(|| ApiError::bad_request("Multipart body has no file field"))?
    } else {
        Bytes::from_request(req, &())
            .await
            .map_err(|e| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, e.body_text()))?
    };
    let (name, size) = save_upload(&app.cfg.uploads_dir(), &bytes)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "kind": kind, "name": name, "url": format!("/uploads/{name}"), "size": size })),
    ))
}

fn valid_upload_name(name: &str) -> bool {
    let Some((id, ext)) = name.rsplit_once('.') else { return false };
    uuid::Uuid::parse_str(id).is_ok() && ["png", "jpg", "gif", "webp", "ico"].contains(&ext)
}

pub async fn serve_upload(State(app): State<AppState>, Path(name): Path<String>) -> ApiResult<Response> {
    upload_response(&app, &name, None).await
}

pub(crate) async fn serve_session_upload(
    State(app): State<AppState>,
    Path(name): Path<String>,
    method: Method,
    headers: HeaderMap,
    session: Option<Extension<crate::auth::SessionImage>>,
) -> ApiResult<Response> {
    upload_response(&app, &name, session.map(|_| (&method, &headers))).await
}

async fn upload_response(
    app: &AppState,
    name: &str,
    conditional: Option<(&Method, &HeaderMap)>,
) -> ApiResult<Response> {
    if !valid_upload_name(name) {
        return Err(ApiError::not_found("Upload not found"));
    }
    let bytes = Bytes::from(tokio::fs::read(app.cfg.uploads_dir().join(name)).await?);
    let ext = name.rsplit('.').next().unwrap_or("");
    Ok(image_response(bytes, ext, conditional))
}

pub async fn serve_artwork(State(app): State<AppState>, Path(name): Path<String>) -> ApiResult<Response> {
    artwork_response(&app, &name, None, None).await
}

pub(crate) async fn serve_session_artwork(
    State(app): State<AppState>,
    Path(name): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    method: Method,
    headers: HeaderMap,
    session: Option<Extension<crate::auth::SessionImage>>,
) -> ApiResult<Response> {
    artwork_response(
        &app,
        &name,
        q.get("size").map(String::as_str),
        session.map(|_| (&method, &headers)),
    )
    .await
}

/// Resize an image to fit within `max_dim × max_dim` and encode as JPEG (quality `q`),
/// caching the result under `artwork/cache/{sha}_{max_dim}.jpg` while keeping the original intact.
fn resize_and_cache_artwork(
    orig_path: std::path::PathBuf,
    cache_path: std::path::PathBuf,
    max_dim: u32,
    quality: u8,
) -> Option<Vec<u8>> {
    let raw = std::fs::read(&orig_path).ok()?;
    let img = image::load_from_memory(&raw).ok()?;
    let (w, h) = (img.width(), img.height());
    // Skip re-encoding if it's already small enough in both dimensions and byte size.
    if w <= max_dim && h <= max_dim && raw.len() <= 160 * 1024 {
        return None;
    }
    let resized = if w > max_dim || h > max_dim {
        img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgb = resized.to_rgb8();
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
    enc.encode_image(&rgb).ok()?;
    if let Some(parent) = cache_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = cache_path.with_extension(format!("tmp.{}", uuid::Uuid::new_v4()));
    if std::fs::write(&tmp, &out).is_ok() {
        let _ = std::fs::rename(&tmp, &cache_path);
    }
    Some(out)
}

async fn artwork_response(
    app: &AppState,
    name: &str,
    size_param: Option<&str>,
    conditional: Option<(&Method, &HeaderMap)>,
) -> ApiResult<Response> {
    let Some((sha, ext)) = name.rsplit_once('.') else {
        return Err(ApiError::not_found("Artwork not found"));
    };
    if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) || !["png", "jpg", "gif", "webp"].contains(&ext) {
        return Err(ApiError::not_found("Artwork not found"));
    }
    let orig_path = app.cfg.artwork_dir().join(name);
    let size_mode = size_param.unwrap_or("medium").trim().to_ascii_lowercase();

    // Explicit `?size=original` / `full` always serves the untouched original file.
    if matches!(size_mode.as_str(), "original" | "full") {
        let bytes = Bytes::from(tokio::fs::read(&orig_path).await?);
        return Ok(image_response(bytes, ext, conditional));
    }

    // Keep small GIFs intact so animated artwork is preserved.
    if ext == "gif" {
        if let Ok(meta) = tokio::fs::metadata(&orig_path).await {
            if meta.len() <= 512 * 1024 {
                let bytes = Bytes::from(tokio::fs::read(&orig_path).await?);
                return Ok(image_response(bytes, ext, conditional));
            }
        }
    }

    let (max_dim, quality) = match size_mode.as_str() {
        "thumb" | "sm" | "small" => (256u32, 82u8),
        _ => (600u32, 84u8),
    };

    let cache_path = app
        .cfg
        .artwork_dir()
        .join("cache")
        .join(format!("{sha}_{max_dim}.jpg"));

    if let Ok(cached) = tokio::fs::read(&cache_path).await {
        return Ok(image_response(Bytes::from(cached), "jpg", conditional));
    }

    // Ensure the original exists before spawning the resize task.
    if !orig_path.exists() {
        return Err(ApiError::not_found("Artwork not found"));
    }

    let orig_clone = orig_path.clone();
    let cache_clone = cache_path.clone();
    if let Ok(Some(resized)) = tokio::task::spawn_blocking(move || {
        resize_and_cache_artwork(orig_clone, cache_clone, max_dim, quality)
    })
    .await
    {
        return Ok(image_response(Bytes::from(resized), "jpg", conditional));
    }

    let bytes = Bytes::from(tokio::fs::read(&orig_path).await?);
    Ok(image_response(bytes, ext, conditional))
}

fn image_response(bytes: Bytes, ext: &str, conditional: Option<(&Method, &HeaderMap)>) -> Response {
    let mime = mime_for_image(ext);
    let mut response = if let Some((method, headers)) = conditional {
        use sha2::{Digest, Sha256};
        let etag = crate::api::content_etag(Sha256::digest(&bytes).into());
        let mut response = crate::api::cached_bytes(method, headers, mime, "private, no-cache", Some(etag), bytes);
        response.headers_mut().insert(header::VARY, HeaderValue::from_static("Cookie, Authorization, Sec-Fetch-Site"));
        response
    } else {
        ([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "private, no-store")], bytes).into_response()
    };
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}
