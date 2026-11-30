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
        Self { next: tokio::sync::Mutex::new(Instant::now()), interval }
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

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub cfg: Arc<Config>,
    pub http: reqwest::Client,
    pub limiter: Arc<Limiter>,
    pub scan: Arc<ScanState>,
    pub cast: Arc<Bridge>,
    pub recognition: Arc<RecognitionState>,
    pub obscura_sem: Arc<Semaphore>,
    pub download_sem: Arc<Semaphore>,
    pub storage: Arc<LibraryStorage>,
    pub web_search_cache: Arc<Mutex<HashMap<String, (Instant, Value)>>>,
}

impl AppState {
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
            obscura_sem: Arc::new(Semaphore::new(2)),
            download_sem: Arc::new(Semaphore::new(2)),
            web_search_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}
