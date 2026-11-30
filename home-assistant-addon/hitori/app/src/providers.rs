use crate::{
    config::Config,
    db,
    error::{ApiError, ApiResult},
    obscura::probe_tool,
    state::AppState,
};
use axum::{
    extract::{Path, State},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Provider metadata exposed to the web UI.
#[derive(Debug, Clone, Serialize)]
pub struct ProviderInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: &'static str, // "library" | "metadata" | "lyrics" | "acquisition" | "downloader"
    pub status: &'static str, // "active" | "unavailable" | "planned"
    pub capabilities: Vec<&'static str>,
    pub enabled: bool,
    pub configurable: bool,
    pub version: Option<String>,
    pub description: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderResult {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_secs: Option<f64>,
}

pub const CONFIGURABLE_PROVIDERS: &[&str] = &[
    "musicbrainz",
    "itunes",
    "deezer",
    "lrclib",
    "obscura-browser",
    "yt-dlp",
    "spotdl",
];

pub fn is_enabled(conn: &rusqlite::Connection, id: &str) -> bool {
    match id {
        "local-library" => true,
        other if CONFIGURABLE_PROVIDERS.contains(&other) => {
            db::get_bool(conn, &format!("provider.{other}.enabled"), true)
        }
        _ => false,
    }
}

/// Future search / download plugins implement this trait.
pub trait MusicProvider: Send + Sync {
    fn info(&self) -> ProviderInfo;
    fn search(&self, _query: &str) -> anyhow::Result<Vec<ProviderResult>> {
        anyhow::bail!("search is not implemented for provider '{}'", self.info().id)
    }
    fn download(&self, _result_id: &str) -> anyhow::Result<()> {
        anyhow::bail!("downloads are disabled")
    }
}

struct RegisteredProvider(ProviderInfo);

impl MusicProvider for RegisteredProvider {
    fn info(&self) -> ProviderInfo {
        self.0.clone()
    }
}

fn build_registry(
    enabled_fn: impl Fn(&str) -> bool,
    cfg: Option<&Config>,
) -> Vec<Box<dyn MusicProvider>> {
    let active = |id, name, kind, caps: Vec<&'static str>, configurable, description| {
        Box::new(RegisteredProvider(ProviderInfo {
            id,
            name,
            kind,
            status: "active",
            capabilities: caps,
            enabled: enabled_fn(id),
            configurable,
            version: None,
            description,
        })) as Box<dyn MusicProvider>
    };
    let tool = |id, name, kind, caps: Vec<&'static str>, bin: Option<(&str, &[&str])>, description| {
        let probed = bin.map(|(c, a)| probe_tool(c, a));
        let available = probed.as_ref().map(|p| p.available).unwrap_or(false);
        let version = probed.and_then(|p| p.version);
        Box::new(RegisteredProvider(ProviderInfo {
            id,
            name,
            kind,
            status: if available { "active" } else { "unavailable" },
            capabilities: caps,
            enabled: enabled_fn(id),
            configurable: true,
            version,
            description,
        })) as Box<dyn MusicProvider>
    };

    vec![
        active(
            "local-library",
            "Local library",
            "library",
            vec!["browse", "stream"],
            false,
            "Scans mounted audio folders, serves lossless/transcoded streams, and stores embedded tags and sidecars.",
        ),
        active(
            "musicbrainz",
            "MusicBrainz",
            "metadata",
            vec!["recognition", "metadata", "artwork"],
            true,
            "Open music encyclopedia for track matching, release dates, and Cover Art Archive.",
        ),
        active(
            "itunes",
            "iTunes",
            "metadata",
            vec!["recognition", "metadata", "artwork"],
            true,
            "Fast catalog lookup and high-resolution square album artwork.",
        ),
        active(
            "deezer",
            "Deezer",
            "metadata",
            vec!["recognition", "metadata", "artwork"],
            true,
            "Rich track, album, and artist metadata with duration matching.",
        ),
        active(
            "lrclib",
            "LRCLIB",
            "lyrics",
            vec!["lyrics"],
            true,
            "Synced LRC and plain-text lyrics matched by track, artist, album, and duration.",
        ),
        tool(
            "obscura-browser",
            "Obscura (Headless Browser)",
            "acquisition",
            vec!["youtube-search", "spotify-search", "web-metadata"],
            cfg.map(|c| (c.obscura_bin.as_str(), &["--version"][..])),
            "Headless browser runner for searching YouTube and Spotify web catalogs with live thumbnails and track metadata.",
        ),
        tool(
            "yt-dlp",
            "yt-dlp",
            "downloader",
            vec!["youtube-download", "metadata", "thumbnail"],
            cfg.map(|c| (c.ytdlp_bin.as_str(), &["--version"][..])),
            "Server-side YouTube audio & metadata extractor that feeds directly into Hitori's recognition matcher.",
        ),
        tool(
            "spotdl",
            "spotDL",
            "downloader",
            vec!["spotify-download", "metadata", "cover-art"],
            cfg.map(|c| (c.spotdl_bin.as_str(), &["--version"][..])),
            "Server-side Spotify track downloader & tagger paired with Hitori's recognition matcher.",
        ),
    ]
}

pub fn registry() -> Vec<Box<dyn MusicProvider>> {
    build_registry(|_| true, None)
}

pub fn registry_with_db_and_cfg(
    conn: &rusqlite::Connection,
    cfg: &Config,
    library_writable: bool,
) -> (Vec<ProviderInfo>, bool) {
    let list: Vec<ProviderInfo> = build_registry(|id| is_enabled(conn, id), Some(cfg))
        .into_iter()
        .map(|p| p.info())
        .collect();
    let has_dl = list
        .iter()
        .any(|p| p.kind == "downloader" && p.status == "active" && p.enabled);
    (list, library_writable && has_dl)
}

pub async fn list(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    let st = app.clone();
    let writable = app.storage.is_writable(&app).await;
    let (providers, downloads_enabled) = tokio::task::spawn_blocking(move || {
        let conn = st.db.lock().unwrap();
        registry_with_db_and_cfg(&conn, &st.cfg, writable)
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(json!({ "downloadsEnabled": downloads_enabled, "providers": providers })))
}

#[derive(Deserialize)]
pub struct ToggleBody {
    pub enabled: bool,
}

pub async fn toggle(
    State(app): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ToggleBody>,
) -> ApiResult<Json<Value>> {
    let enabled_val = body.enabled;
    let st = app.clone();
    let writable = app.storage.is_writable(&app).await;
    let (updated, providers, downloads_enabled) = tokio::task::spawn_blocking(move || -> ApiResult<_> {
        let conn = st.db.lock().unwrap();
        let (current, _) = registry_with_db_and_cfg(&conn, &st.cfg, writable);
        let Some(info) = current.iter().find(|p| p.id == id) else {
            return Err(ApiError::not_found(format!("Unknown provider: {id}")));
        };
        if !info.configurable {
            return Err(ApiError::bad_request(format!("Provider '{id}' cannot be toggled")));
        }
        db::set_setting(&conn, &format!("provider.{id}.enabled"), &enabled_val.to_string())?;
        let (providers, dl) = registry_with_db_and_cfg(&conn, &st.cfg, writable);
        let updated = providers.iter().find(|p| p.id == id).cloned();
        Ok((updated, providers, dl))
    })
    .await
    .map_err(|e| ApiError::internal(e.to_string()))??;
    Ok(Json(json!({
        "provider": updated,
        "downloadsEnabled": downloads_enabled,
        "providers": providers
    })))
}
