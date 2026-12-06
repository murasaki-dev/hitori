use crate::{cast::Bridge, config::Config, db::Db, storage::LibraryStorage};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{atomic::AtomicBool, Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

/// Politely spaces out requests to external services.
pub struct Limiter {
    next: tokio::sync::Mutex<Instant>,
    interval: Duration,
}

impl Limiter {
    pub fn new(interval: Duration) -> Self {
        Self {
            next: tokio::sync::Mutex::new(Instant::now()),
            interval,
        }
    }
    pub async fn wait(&self) {
        let mut next = self.next.lock().await;
        let now = Instant::now();
        if *next > now {
            tokio::time::sleep(*next - now).await;
        }
        *next = Instant::now() + self.interval;
    }
}

// Allow two retries, with at most eight seconds after the initial response.
const MUSICBRAINZ_RETRY_BUDGET: Duration = Duration::from_secs(8);
const MUSICBRAINZ_BACKOFF: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(2)];

fn musicbrainz_retry_after(response: &reqwest::Response) -> Option<Duration> {
    let value = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        (date.to_utc() - chrono::Utc::now())
            .to_std()
            .unwrap_or_default(),
    )
}

async fn send_musicbrainz(
    limiter: &Limiter,
    request: impl Fn() -> reqwest::RequestBuilder,
) -> reqwest::Result<reqwest::Response> {
    use reqwest::StatusCode;
    use tokio::time::{sleep, timeout_at, Instant};

    limiter.wait().await;
    let mut response = request().send().await?;
    let deadline = Instant::now() + MUSICBRAINZ_RETRY_BUDGET;
    for backoff in MUSICBRAINZ_BACKOFF {
        if !matches!(
            response.status(),
            StatusCode::TOO_MANY_REQUESTS
                | StatusCode::INTERNAL_SERVER_ERROR
                | StatusCode::BAD_GATEWAY
                | StatusCode::SERVICE_UNAVAILABLE
                | StatusCode::GATEWAY_TIMEOUT
        ) {
            break;
        }
        let delay = backoff.max(musicbrainz_retry_after(&response).unwrap_or_default());
        if delay >= deadline.saturating_duration_since(Instant::now()) {
            break;
        }
        let attempt = timeout_at(deadline, async {
            sleep(delay).await;
            limiter.wait().await;
            request().send().await
        })
        .await;
        match attempt {
            Ok(result) => response = result?,
            Err(_) => break,
        }
    }
    Ok(response)
}

#[derive(Default)]
pub struct ScanState {
    pub running: AtomicBool,
    pub last: Mutex<Option<Value>>,
    /// Serialises scans (watcher, manual, startup).
    pub guard: tokio::sync::Mutex<()>,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoRecognitionSnapshot {
    pub running: bool,
    pub processed: usize,
    pub total: usize,
    pub matched: usize,
    pub needs_review: usize,
    pub failed: usize,
}

#[derive(Default)]
pub struct RecognitionState {
    pub cancel: AtomicBool,
    pub snapshot: Mutex<AutoRecognitionSnapshot>,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecommendationsStatus {
    pub configured: bool,
    pub reachable: bool,
    pub analyzing: bool,
    pub refreshing: bool,
    pub last_refreshed_at: Option<i64>,
    pub last_analysis_signature: Option<String>,
    pub last_error: Option<String>,
}

pub struct RecommendationsState {
    pub status: Mutex<RecommendationsStatus>,
    pub wake: tokio::sync::Notify,
    pub guard: tokio::sync::Mutex<()>,
}

impl Default for RecommendationsState {
    fn default() -> Self {
        Self {
            status: Mutex::new(RecommendationsStatus::default()),
            wake: tokio::sync::Notify::new(),
            guard: tokio::sync::Mutex::new(()),
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub cfg: Arc<Config>,
    pub http: reqwest::Client,
    pub limiter: Arc<Limiter>,
    pub scan: Arc<ScanState>,
    pub cast: Arc<Bridge>,
    pub recognition: Arc<RecognitionState>,
    pub recommendations: Arc<RecommendationsState>,
    pub obscura_sem: Arc<Semaphore>,
    pub download_sem: Arc<Semaphore>,
    pub storage: Arc<LibraryStorage>,
    pub web_search_cache: Arc<Mutex<HashMap<String, (Instant, Value)>>>,
}

impl AppState {
    pub(crate) async fn musicbrainz_get<U: reqwest::IntoUrl + Clone>(
        &self,
        url: U,
    ) -> reqwest::Result<reqwest::Response> {
        send_musicbrainz(&self.limiter, || self.http.get(url.clone())).await
    }

    pub fn new(db: Db, cfg: Config) -> Self {
        let http = reqwest::Client::builder()
            .user_agent("Hitori/0.1 (self-hosted music player)")
            .timeout(Duration::from_secs(20))
            .build()
            .expect("http client");
        let storage = Arc::new(LibraryStorage::new(&cfg, &db));
        Self {
            db,
            cfg: Arc::new(cfg),
            storage,
            http,
            limiter: Arc::new(Limiter::new(Duration::from_millis(1200))),
            scan: Arc::new(ScanState::default()),
            cast: Arc::new(Bridge::default()),
            recognition: Arc::new(RecognitionState::default()),
            recommendations: Arc::new(RecommendationsState::default()),
            obscura_sem: Arc::new(Semaphore::new(2)),
            download_sem: Arc::new(Semaphore::new(2)),
            web_search_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::StatusCode, response::IntoResponse, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn musicbrainz_fake(
        replies: &[(StatusCode, Option<&str>)],
        expected_requests: usize,
    ) -> (reqwest::Response, Duration) {
        let replies: Vec<_> = replies
            .iter()
            .map(|&(status, retry_after)| (status, retry_after.map(str::to_owned)))
            .collect();
        let requests = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&requests);
        let app = Router::new().fallback(move || {
            let index = count.fetch_add(1, Ordering::SeqCst);
            let (status, retry_after) = replies
                .get(index)
                .cloned()
                .unwrap_or((StatusCode::IM_A_TEAPOT, None));
            async move {
                let mut response = (status, "fake MusicBrainz").into_response();
                if let Some(value) = retry_after {
                    response
                        .headers_mut()
                        .insert(axum::http::header::RETRY_AFTER, value.parse().unwrap());
                }
                response
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let limiter = Limiter::new(Duration::from_millis(1200));
        let started = Instant::now();
        let response = send_musicbrainz(&limiter, || client.get(&url))
            .await
            .unwrap();
        server.abort();
        assert_eq!(requests.load(Ordering::SeqCst), expected_requests);
        (response, started.elapsed())
    }

    #[tokio::test]
    async fn musicbrainz_retries_then_succeeds_with_retry_after() {
        let (response, elapsed) = musicbrainz_fake(
            &[
                (StatusCode::SERVICE_UNAVAILABLE, Some("2")),
                (StatusCode::OK, None),
            ],
            2,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(elapsed >= Duration::from_secs(2));
    }

    #[tokio::test]
    async fn musicbrainz_returns_final_status_after_exhaustion() {
        let (response, elapsed) = musicbrainz_fake(
            &[
                (StatusCode::INTERNAL_SERVER_ERROR, None),
                (StatusCode::BAD_GATEWAY, None),
                (StatusCode::GATEWAY_TIMEOUT, None),
            ],
            3,
        )
        .await;
        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
        assert!(elapsed >= Duration::from_millis(3200));
    }

    #[tokio::test]
    async fn musicbrainz_returns_permanent_failure_immediately() {
        let (response, _) = musicbrainz_fake(&[(StatusCode::NOT_FOUND, None)], 1).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn musicbrainz_skips_retry_after_beyond_budget() {
        let date = (chrono::Utc::now() + chrono::Duration::minutes(1))
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        let (response, _) =
            musicbrainz_fake(&[(StatusCode::TOO_MANY_REQUESTS, Some(&date))], 1).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }
}
