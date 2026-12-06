use crate::{
    error::{ApiError, ApiResult},
    state::AppState,
    storage::{api_err, TempPathGuard},
};
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::Response,
};
use std::{collections::HashMap, process::Stdio};
use tokio_util::io::ReaderStream;

pub fn mime_for(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" | "oga" => "audio/ogg",
        "opus" => "audio/ogg; codecs=opus",
        "m4a" | "mp4" | "alac" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "aiff" | "aif" => "audio/aiff",
        "wv" => "audio/x-wavpack",
        "wma" => "audio/x-ms-wma",
        "webm" => "audio/webm",
        _ => "application/octet-stream",
    }
}

/// Formats most browsers (and Chromecast) can play without transcoding.
pub fn browser_native(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp3" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "mp4" | "aac" | "wav" | "webm"
    )
}

#[derive(Debug, PartialEq, Eq)]
pub enum RangeSpec {
    Full,
    Partial(u64, u64), // inclusive start..=end
    Unsatisfiable,
}

pub fn parse_range(header: Option<&str>, len: u64) -> RangeSpec {
    let Some(h) = header else { return RangeSpec::Full };
    let Some(spec) = h.trim().strip_prefix("bytes=") else { return RangeSpec::Full };
    if spec.contains(',') {
        return RangeSpec::Full; // multi-range not supported; serve whole file
    }
    let Some((a, b)) = spec.split_once('-') else { return RangeSpec::Full };
    let (a, b) = (a.trim(), b.trim());
    if len == 0 {
        return RangeSpec::Unsatisfiable;
    }
    if a.is_empty() {
        let Ok(n) = b.parse::<u64>() else { return RangeSpec::Full };
        if n == 0 {
            return RangeSpec::Unsatisfiable;
        }
        return RangeSpec::Partial(len.saturating_sub(n), len - 1);
    }
    let Ok(start) = a.parse::<u64>() else { return RangeSpec::Full };
    let end = if b.is_empty() {
        len - 1
    } else {
        match b.parse::<u64>() {
            Ok(e) => e.min(len - 1),
            Err(_) => return RangeSpec::Full,
        }
    };
    if start >= len || start > end {
        return RangeSpec::Unsatisfiable;
    }
    RangeSpec::Partial(start, end)
}

pub async fn stream_track(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    serve_track(&app, id, q.get("transcode").map(String::as_str), &headers).await
}

pub(crate) async fn serve_track(
    app: &AppState,
    id: i64,
    transcode: Option<&str>,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    let (rel, format): (String, String) = {
        let conn = app.db.lock().unwrap();
        conn.query_row("SELECT path, format FROM tracks WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => ApiError::not_found("Track not found"),
                o => o.into(),
            })?
    };
    let ext = rel.rsplit_once('.').map(|(_, e)| e.to_string()).unwrap_or_default();

    if let Some(t) = transcode {
        if t != "mp3" {
            return Err(ApiError::bad_request("Unsupported transcode target (use transcode=mp3)"));
        }
        // Local: the real file. SMB: a short-lived temp copy removed once ffmpeg exits.
        let guard = app.storage.download_to_temp(app, &rel, &ext).await.map_err(api_err)?;
        return transcode_mp3(&app.cfg.ffmpeg_bin, guard);
    }

    let source = app.storage.open_stream_reader(app, &rel).await.map_err(api_err)?;
    let len = source.len();
    let range = parse_range(headers.get(header::RANGE).and_then(|v| v.to_str().ok()), len);
    let mime = mime_for(&format);

    let mut resp = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "private, max-age=3600");
    match range {
        RangeSpec::Unsatisfiable => {
            let mut r = axum::response::IntoResponse::into_response(ApiError::new(
                StatusCode::RANGE_NOT_SATISFIABLE,
                "Range not satisfiable",
            ));
            r.headers_mut()
                .insert(header::CONTENT_RANGE, HeaderValue::from_str(&format!("bytes */{len}")).unwrap());
            Ok(r)
        }
        RangeSpec::Full => {
            let reader = source.into_reader(0, len).await?;
            let body = Body::from_stream(ReaderStream::with_capacity(reader, 64 * 1024));
            Ok(resp
                .status(StatusCode::OK)
                .header(header::CONTENT_LENGTH, len)
                .body(body)
                .unwrap())
        }
        RangeSpec::Partial(start, end) => {
            let n = end - start + 1;
            let reader = source.into_reader(start, n).await?;
            resp = resp
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_LENGTH, n)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"));
            let body = Body::from_stream(ReaderStream::with_capacity(reader, 64 * 1024));
            Ok(resp.body(body).unwrap())
        }
    }
}

fn transcode_mp3(ffmpeg: &str, guard: TempPathGuard) -> ApiResult<Response> {
    let mut child = tokio::process::Command::new(ffmpeg)
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(guard.path())
        .args(["-vn", "-c:a", "libmp3lame", "-b:a", "256k", "-f", "mp3", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| ApiError::new(StatusCode::NOT_IMPLEMENTED, "ffmpeg is not available for transcoding"))?;
    let stdout = child.stdout.take().ok_or_else(|| ApiError::internal("ffmpeg produced no output pipe"))?;
    // Reap the child when ffmpeg exits (it exits on SIGPIPE if the client disconnects), then
    // drop the guard, which deletes the temp copy of an SMB file.
    tokio::spawn(async move {
        let _ = child.wait().await;
        drop(guard);
    });
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "audio/mpeg")
        .header(header::ACCEPT_RANGES, "none")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(ReaderStream::new(stdout)))
        .unwrap())
}
