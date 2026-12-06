//! Read-only catalog for AudioMuse's Navidrome adapter.
//! Upstream verified: NeptuneHub/AudioMuse-AI, tasks/mediaserver/navidrome.py.
//! Set HITORI_AUDIOMUSE_CATALOG_TOKEN before startup. AudioMuse: MEDIASERVER_TYPE=
//! navidrome, NAVIDROME_URL=<mounted router base>, NAVIDROME_API_KEY=<that token>.
//! No administrator credentials, password auth, playlist writes, or transcoding.

use crate::{state::AppState, stream};
use axum::{
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Extension, Json, Router,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use subtle::ConstantTimeEq;

type Params = HashMap<String, String>;
const ARTIST: &str = "CASE WHEN trim(album_artist) = '' THEN artist ELSE album_artist END";

#[derive(Clone)]
struct CatalogAuth(Option<[u8; 32]>);

/// Mount outside Hitori's normal session guard; every route has its own apiKey gate.
pub(crate) fn router() -> Router<AppState> {
    router_with_token(
        std::env::var("HITORI_AUDIOMUSE_CATALOG_TOKEN")
            .ok()
            .filter(|t| !t.trim().is_empty())
            .as_deref(),
    )
}

fn router_with_token(token: Option<&str>) -> Router<AppState> {
    let auth = CatalogAuth(token.map(|t| Sha256::digest(t.as_bytes()).into()));
    Router::new()
        .route("/rest/{endpoint}", get(dispatch))
        .fallback(|| async {
            failure(StatusCode::NOT_FOUND, 70, "Catalog operation not supported")
        })
        .layer(middleware::from_fn(authorize))
        .layer(Extension(auth))
}

fn envelope(payload: Value) -> Response {
    let mut body = json!({"status":"ok", "version":"1.16.1", "type":"hitori", "serverVersion":env!("CARGO_PKG_VERSION"), "openSubsonic":true});
    body.as_object_mut()
        .unwrap()
        .extend(payload.as_object().unwrap().clone());
    Json(json!({"subsonic-response":body})).into_response()
}

fn failure(status: StatusCode, code: u32, message: &str) -> Response {
    (status, Json(json!({"subsonic-response":{"status":"failed", "version":"1.16.1", "error":{"code":code,"message":message}}}))).into_response()
}

async fn authorize(
    Extension(auth): Extension<CatalogAuth>,
    request: Request,
    next: Next,
) -> Response {
    let mut response = match auth.0 {
        None => failure(StatusCode::NOT_FOUND, 40, "AudioMuse catalog is disabled"),
        Some(expected) => {
            let query = Query::<Params>::try_from_uri(request.uri());
            let supplied = query
                .as_ref()
                .ok()
                .and_then(|q| q.get("apiKey"))
                .map(String::as_str)
                .unwrap_or("");
            let actual: [u8; 32] = Sha256::digest(supplied.as_bytes()).into();
            if !bool::from(expected.ct_eq(&actual)) || supplied.is_empty() {
                failure(StatusCode::UNAUTHORIZED, 40, "Catalog API key required")
            } else {
                next.run(request).await
            }
        }
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

fn number(q: &Params, name: &str, default: i64, max: i64) -> Result<i64, Response> {
    q.get(name)
        .map(|v| {
            v.parse::<i64>()
                .ok()
                .filter(|v| (0..=max).contains(v))
                .ok_or_else(|| failure(StatusCode::BAD_REQUEST, 10, "Invalid pagination parameter"))
        })
        .unwrap_or(Ok(default))
}

fn track_id(q: &Params) -> Result<i64, Response> {
    let raw = q.get("id").and_then(|v| v.strip_prefix("hitori-"));
    raw.and_then(|id| {
        id.parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && id.to_string() == raw.unwrap())
    })
    .ok_or_else(|| failure(StatusCode::BAD_REQUEST, 10, "Invalid catalog track ID"))
}

fn album_id(artist: &str, album: &str) -> String {
    let key = serde_json::to_vec(&(artist, album)).unwrap();
    format!("hitori-album-{:x}", Sha256::digest(key))
}

fn song(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let id: i64 = row.get(0)?;
    let artist: String = row.get(3)?;
    let album: String = row.get(4)?;
    let album_artist: String = row.get(5)?;
    let format: String = row.get(7)?;
    let duration: f64 = row.get(6)?;
    Ok(
        json!({"id":format!("hitori-{id}"),"isDir":false,"type":"music", "title":row.get::<_,String>(1)?,
        "path":row.get::<_,String>(2)?,"artist":artist,"albumArtist":album_artist,"displayAlbumArtist":album_artist,
        "album":if album.is_empty() {"Unalbumed"} else {&album},"albumId":album_id(&album_artist,&album),
        "duration":if duration.is_finite() && duration >= 0.0 {duration.floor() as u64} else {0},
        "suffix":format,"contentType":stream::mime_for(&format),"size":row.get::<_,i64>(8)?,
        "year":row.get::<_,Option<i64>>(9)?,"genre":row.get::<_,Option<String>>(10)?,
        "track":row.get::<_,Option<i64>>(11)?,"discNumber":row.get::<_,Option<i64>>(12)?,
        "playCount":row.get::<_,i64>(13)?,"played":row.get::<_,Option<i64>>(14)?.and_then(|t|chrono::DateTime::from_timestamp(t,0)).map(|t|t.to_rfc3339())}),
    )
}

fn songs(
    conn: &Connection,
    condition: &str,
    args: &[&dyn rusqlite::ToSql],
    order: &str,
) -> rusqlite::Result<Vec<Value>> {
    let sql = format!("SELECT id,title,path,artist,trim(album),{ARTIST},duration_secs,format,size_bytes,year,genre,track_no,disc_no,play_count,last_played_at FROM tracks WHERE {condition} ORDER BY {order}");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(args, song)?;
    rows.collect()
}

struct Album {
    artist: String,
    album: String,
    count: i64,
    duration: f64,
    added: i64,
    plays: i64,
    year: Option<i64>,
}
impl Album {
    fn json(&self) -> Value {
        json!({"id":album_id(&self.artist,&self.album),"name":if self.album.is_empty(){"Unalbumed"}else{&self.album},
            "artist":self.artist,"songCount":self.count,"duration":self.duration.max(0.0).floor() as u64,
            "created":chrono::DateTime::from_timestamp(self.added,0).map(|t|t.to_rfc3339()).unwrap_or_else(||"1970-01-01T00:00:00Z".into()),
            "playCount":self.plays,"year":self.year})
    }
}

fn albums(
    conn: &Connection,
    kind: &str,
    limit: i64,
    offset: i64,
    query: &str,
) -> rusqlite::Result<Vec<Album>> {
    let order = match kind {
        "newest" => "added DESC,artist COLLATE BINARY,album COLLATE BINARY",
        "frequent" => "plays DESC,artist COLLATE BINARY,album COLLATE BINARY",
        "alphabeticalByArtist" => "artist COLLATE BINARY,album COLLATE BINARY",
        _ => "album COLLATE BINARY,artist COLLATE BINARY",
    };
    let sql = format!("SELECT {ARTIST} AS artist,trim(album) AS album,count(*),sum(duration_secs),max(added_at) AS added,sum(play_count) AS plays,min(year) FROM tracks GROUP BY {ARTIST},trim(album) HAVING instr(lower(trim(album)),lower(?3)) > 0 OR instr(lower({ARTIST}),lower(?3)) > 0 ORDER BY {order} LIMIT ?1 OFFSET ?2");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![limit, offset, query], |r| {
        Ok(Album {
            artist: r.get(0)?,
            album: r.get(1)?,
            count: r.get(2)?,
            duration: r.get(3)?,
            added: r.get(4)?,
            plays: r.get(5)?,
            year: r.get(6)?,
        })
    })?;
    rows.collect()
}

fn browse(app: &AppState, endpoint: &str, q: &Params) -> Result<Value, Response> {
    if q.get("f").is_some_and(|f| f != "json") {
        return Err(failure(
            StatusCode::BAD_REQUEST,
            10,
            "Only JSON catalog responses are supported",
        ));
    }
    if q.get("musicFolderId")
        .is_some_and(|id| id != "hitori-library")
    {
        return Err(failure(StatusCode::NOT_FOUND, 70, "Music folder not found"));
    }
    let db = app.db.lock().unwrap();
    let result = (|| -> Result<Value, Response> {
        match endpoint {
            "ping" => Ok(json!({})),
            "getOpenSubsonicExtensions" => Ok(
                json!({"openSubsonicExtensions":[{"name":"apiKeyAuthentication","versions":[1]}]}),
            ),
            "getMusicFolders" => Ok(
                json!({"musicFolders":{"musicFolder":[{"id":"hitori-library","name":"Hitori"}]}}),
            ),
            "getAlbumList2" => {
                let size = number(q, "size", 10, 500)?;
                let offset = number(q, "offset", 0, i64::MAX)?;
                let kind = q.get("type").map(String::as_str).unwrap_or("newest");
                if !matches!(
                    kind,
                    "newest" | "frequent" | "alphabeticalByName" | "alphabeticalByArtist"
                ) {
                    return Err(failure(
                        StatusCode::BAD_REQUEST,
                        10,
                        "Album list type not supported",
                    ));
                }
                let list = albums(&db, kind, size, offset, "").map_err(|_| {
                    failure(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        0,
                        "Catalog database error",
                    )
                })?;
                Ok(json!({"albumList2":{"album":list.iter().map(Album::json).collect::<Vec<_>>()}}))
            }
            "search3" => {
                let query = q.get("query").map(String::as_str).unwrap_or("");
                if query.len() > 1024 {
                    return Err(failure(
                        StatusCode::BAD_REQUEST,
                        10,
                        "Catalog search query too long",
                    ));
                }
                let count = number(q, "songCount", 20, 500)?;
                let offset = number(q, "songOffset", 0, i64::MAX)?;
                let album_count = number(q, "albumCount", 20, 500)?;
                let album_offset = number(q, "albumOffset", 0, i64::MAX)?;
                let tracks=songs(&db,"instr(lower(title),lower(?1))>0 OR instr(lower(artist),lower(?1))>0 OR instr(lower(album),lower(?1))>0",&[&query],&format!("id LIMIT {count} OFFSET {offset}")).map_err(|_|failure(StatusCode::INTERNAL_SERVER_ERROR,0,"Catalog database error"))?;
                let list = albums(&db, "alphabeticalByName", album_count, album_offset, query)
                    .map_err(|_| {
                        failure(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            0,
                            "Catalog database error",
                        )
                    })?;
                Ok(
                    json!({"searchResult3":{"song":tracks,"album":list.iter().map(Album::json).collect::<Vec<_>>(),"artist":[]}}),
                )
            }
            "getSong" => {
                let id = track_id(q)?;
                let tracks = songs(&db, "id=?1", &[&id], "id").map_err(|_| {
                    failure(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        0,
                        "Catalog database error",
                    )
                })?;
                let track = tracks
                    .into_iter()
                    .next()
                    .ok_or_else(|| failure(StatusCode::NOT_FOUND, 70, "Track not found"))?;
                Ok(json!({"song":track}))
            }
            "getAlbum" => {
                let id = q
                    .get("id")
                    .ok_or_else(|| failure(StatusCode::BAD_REQUEST, 10, "Album ID required"))?;
                let album = albums(&db, "alphabeticalByName", -1, 0, "")
                    .map_err(|_| {
                        failure(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            0,
                            "Catalog database error",
                        )
                    })?
                    .into_iter()
                    .find(|a| album_id(&a.artist, &a.album) == *id)
                    .ok_or_else(|| failure(StatusCode::NOT_FOUND, 70, "Album not found"))?;
                let tracks = songs(
                    &db,
                    &format!("{ARTIST}=?1 AND trim(album)=?2"),
                    &[&album.artist, &album.album],
                    "coalesce(disc_no,0),coalesce(track_no,0),id",
                )
                .map_err(|_| {
                    failure(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        0,
                        "Catalog database error",
                    )
                })?;
                let mut value = album.json();
                value["song"] = json!(tracks);
                Ok(json!({"album":value}))
            }
            _ => Err(failure(
                StatusCode::NOT_FOUND,
                70,
                "Catalog operation not supported",
            )),
        }
    })();
    result
}

async fn dispatch(
    State(app): State<AppState>,
    Path(endpoint): Path<String>,
    Query(q): Query<Params>,
    headers: HeaderMap,
) -> Response {
    let endpoint = endpoint.strip_suffix(".view").unwrap_or(&endpoint);
    if matches!(endpoint, "stream" | "download") {
        let id = match track_id(&q) {
            Ok(id) => id,
            Err(response) => return response,
        };
        // Never pass caller-controlled transcode/format/bitrate options to the stream layer.
        return match stream::serve_track(&app, id, None, &headers).await {
            Ok(response) => response,
            Err(error) => failure(
                error.status,
                if error.status == StatusCode::NOT_FOUND {
                    70
                } else {
                    0
                },
                "Indexed audio could not be read",
            ),
        };
    }
    match browse(&app, endpoint, &q) {
        Ok(payload) => envelope(payload),
        Err(response) => response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;
    const TOKEN: &str = "catalog-test-secret";

    fn fixture() -> (tempfile::TempDir, AppState) {
        let root = tempfile::tempdir().unwrap();
        let cfg =
            crate::config::Config::for_paths(root.path().join("data"), root.path().join("music"));
        std::fs::create_dir_all(&cfg.library_dir).unwrap();
        std::fs::write(
            cfg.library_dir.join("original.flac"),
            b"original-indexed-audio",
        )
        .unwrap();
        let db = crate::db::open_memory().unwrap();
        for (id, path, artist, album, added) in [
            (1, "original.flac", "Artist", "Album", 10),
            (2, "missing.flac", "Artist", "Album", 10),
            (3, "single.mp3", "Solo", "", 20),
            (4, "other.mp3", "Other", "Album", 10),
        ] {
            db.execute("INSERT INTO tracks(id,path,title,artist,album_artist,album,format,size_bytes,mtime_secs,added_at,duration_secs) VALUES(?1,?2,?3,?4,?4,?5,'flac',22,0,?6,120)",params![id,path,format!("Song {id}"),artist,album,added]).unwrap();
        }
        (root, AppState::new(Arc::new(Mutex::new(db)), cfg))
    }

    async fn send(router: &Router, method: &str, path: &str) -> Response {
        router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }
    async fn body(response: Response) -> Value {
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
    }
    fn uri(endpoint: &str, params: &str) -> String {
        format!("/rest/{endpoint}.view?apiKey={TOKEN}&v=1.16.1&c=AudioMuse-AI&f=json&{params}")
    }

    #[tokio::test]
    async fn audiomuse_catalog_auth_and_read_only_scope() {
        let (_root, app) = fixture();
        let router = router_with_token(Some(TOKEN)).with_state(app.clone());
        for path in [
            "/rest/search3.view",
            "/rest/search3.view?apiKey=wrong",
            "/rest/search3.view?u=admin&p=catalog-test-secret",
            "/rest/download.view?id=hitori-1",
            "/not-a-route",
        ] {
            let response = send(&router, "GET", path).await;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            let value = body(response).await;
            assert_eq!(value["subsonic-response"]["error"]["code"], 40);
            assert!(!value.to_string().contains(TOKEN));
        }
        let response = send(&router, "GET", &uri("ping", "")).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body(response).await["subsonic-response"]["status"], "ok");
        for endpoint in [
            "createPlaylist",
            "deletePlaylist",
            "getPlaylists",
            "getLyricsBySongId",
            "getSettings",
        ] {
            assert_eq!(
                send(&router, "GET", &uri(endpoint, "")).await.status(),
                StatusCode::NOT_FOUND
            );
        }
        assert_eq!(
            send(&router, "POST", &uri("search3", "")).await.status(),
            StatusCode::METHOD_NOT_ALLOWED
        );
        let disabled = router_with_token(None).with_state(app);
        assert_eq!(
            send(&disabled, "GET", &uri("search3", "")).await.status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn audiomuse_catalog_browse_pagination_and_unalbumed() {
        let (_root, app) = fixture();
        let router = router_with_token(Some(TOKEN)).with_state(app);
        let folders = body(send(&router, "GET", &uri("getMusicFolders", "")).await).await;
        assert_eq!(
            folders["subsonic-response"]["musicFolders"]["musicFolder"][0]["name"],
            "Hitori"
        );
        let mut ids = Vec::new();
        for offset in 0..3 {
            let page = body(
                send(
                    &router,
                    "GET",
                    &uri(
                        "getAlbumList2",
                        &format!("type=newest&size=1&offset={offset}"),
                    ),
                )
                .await,
            )
            .await;
            let album = &page["subsonic-response"]["albumList2"]["album"][0];
            ids.push(album["id"].as_str().unwrap().to_owned());
            let detail = body(
                send(
                    &router,
                    "GET",
                    &uri("getAlbum", &format!("id={}", ids.last().unwrap())),
                )
                .await,
            )
            .await;
            assert_eq!(detail["subsonic-response"]["album"]["id"], album["id"]);
            assert!(!detail["subsonic-response"]["album"]["song"]
                .as_array()
                .unwrap()
                .is_empty());
            if offset == 0 {
                assert_eq!(album["name"], "Unalbumed");
                assert_eq!(
                    detail["subsonic-response"]["album"]["song"][0]["id"],
                    "hitori-3"
                );
            }
        }
        assert_eq!(
            ids.iter().collect::<std::collections::HashSet<_>>().len(),
            3
        );
        let end = body(send(&router, "GET", &uri("getAlbumList2", "size=1&offset=3")).await).await;
        assert!(end["subsonic-response"]["albumList2"]["album"]
            .as_array()
            .unwrap()
            .is_empty());
        let page = body(
            send(
                &router,
                "GET",
                &uri(
                    "search3",
                    "query=&songCount=2&songOffset=1&albumCount=0&artistCount=0",
                ),
            )
            .await,
        )
        .await;
        let songs = page["subsonic-response"]["searchResult3"]["song"]
            .as_array()
            .unwrap();
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0]["id"], "hitori-2");
        assert_eq!(songs[1]["id"], "hitori-3");
        let detail = body(send(&router, "GET", &uri("getSong", "id=hitori-1")).await).await;
        assert_eq!(detail["subsonic-response"]["song"]["suffix"], "flac");
        assert_eq!(detail["subsonic-response"]["song"]["duration"], 120);
        for (endpoint, params, status) in [
            ("search3", "songCount=501", StatusCode::BAD_REQUEST),
            ("search3", "songOffset=-1", StatusCode::BAD_REQUEST),
            ("getAlbum", "id=unknown", StatusCode::NOT_FOUND),
            ("getSong", "id=hitori-999", StatusCode::NOT_FOUND),
            ("getSong", "id=../original.flac", StatusCode::BAD_REQUEST),
            (
                "getMusicFolders",
                "musicFolderId=other",
                StatusCode::NOT_FOUND,
            ),
        ] {
            assert_eq!(
                send(&router, "GET", &uri(endpoint, params)).await.status(),
                status
            );
        }
    }

    #[tokio::test]
    async fn audiomuse_catalog_original_bytes_ranges_and_failures() {
        let (_root, app) = fixture();
        let router = router_with_token(Some(TOKEN)).with_state(app);
        for endpoint in ["stream", "download"] {
            let response = send(
                &router,
                "GET",
                &uri(
                    endpoint,
                    "id=hitori-1&transcode=mp3&format=mp3&maxBitRate=1",
                ),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()[header::CONTENT_TYPE], "audio/flac");
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "private, no-store"
            );
            assert_eq!(
                to_bytes(response.into_body(), 100).await.unwrap(),
                "original-indexed-audio"
            );
        }
        let req = Request::builder()
            .uri(uri("stream", "id=hitori-1"))
            .header(header::RANGE, "bytes=0-7")
            .body(Body::empty())
            .unwrap();
        let response = router.clone().oneshot(req).await.unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            to_bytes(response.into_body(), 100).await.unwrap(),
            "original"
        );
        for params in ["id=hitori-999", "id=hitori-2"] {
            let response = send(&router, "GET", &uri("stream", params)).await;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            let value = body(response).await;
            assert!(!value.to_string().contains("missing.flac"));
        }
        assert_eq!(
            send(&router, "GET", &uri("download", "id=hitori-01"))
                .await
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
}
