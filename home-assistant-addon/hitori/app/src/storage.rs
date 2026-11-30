//! Library storage abstraction: a local directory or a share reached directly over SMB2/SMB3
//! (pure-Rust `smb2` client: no OS mounts, no `mount.cifs`, no extra container privileges).

use crate::{
    config::Config,
    db::{self, Db},
    error::{ApiError, ApiResult},
    scanner,
    state::AppState,
};
use anyhow::{anyhow, Result};
use axum::{extract::State, Json};
use serde::Serialize;
use serde_json::{json, Value};
use smb2::{ClientConfig, ErrorKind, FileReader, SmbClient, Tree};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, RwLock,
    },
    time::{Duration, Instant, UNIX_EPOCH},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use uuid::Uuid;

pub const DEFAULT_POLL_INTERVAL_SECS: u64 = 300;
const STATUS_TTL: Duration = Duration::from_secs(30);
const SOURCE_KEY: &str = "librarySource";
const PASSWORD_KEY: &str = "librarySmbPassword";
const IO_CHUNK: usize = 1024 * 1024;
const STREAM_CHUNK: u64 = 128 * 1024;

// ───────────────────────────── errors ─────────────────────────────

/// Marker error: the requested file/directory does not exist in the library.
#[derive(Debug)]
pub struct NotFoundError(pub String);

impl std::fmt::Display for NotFoundError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for NotFoundError {}

pub fn is_not_found(e: &anyhow::Error) -> bool {
    e.downcast_ref::<NotFoundError>().is_some()
}

/// Map a storage error onto an HTTP error (missing file -> 404).
pub fn api_err(e: anyhow::Error) -> ApiError {
    if is_not_found(&e) {
        ApiError::not_found("File not found in library")
    } else {
        tracing::warn!("storage error: {e:#}");
        ApiError::internal(format!("Library storage error: {e}"))
    }
}

fn not_found(what: &str) -> anyhow::Error {
    anyhow::Error::new(NotFoundError(format!("{what} not found")))
}

fn from_smb(e: smb2::Error) -> anyhow::Error {
    if e.kind() == ErrorKind::NotFound {
        return not_found("Path");
    }
    anyhow!("{e}")
}

fn is_transport(e: &smb2::Error) -> bool {
    matches!(e.kind(), ErrorKind::ConnectionLost | ErrorKind::TimedOut | ErrorKind::SessionExpired)
}

// ───────────────────────────── paths ─────────────────────────────

/// Normalise a user-supplied SMB sub-path: `\` -> `/`, trim separators, drop empty / `.` segments,
/// reject `..` traversal and control characters.
pub fn normalize_smb_path(raw: &str) -> std::result::Result<String, String> {
    let unified = raw.replace('\\', "/");
    let mut out: Vec<&str> = Vec::new();
    for seg in unified.split('/') {
        let seg = seg.trim();
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err("Path must not contain '..'".into());
        }
        if seg.chars().any(char::is_control) {
            return Err("Path contains control characters".into());
        }
        out.push(seg);
    }
    Ok(out.join("/"))
}

/// Normalise a library-relative track path (forward slashes only, no traversal, never absolute).
pub fn normalize_rel(raw: &str) -> Result<String> {
    let t = raw.trim();
    if t.is_empty() || t.starts_with('/') || t.contains('\\') || t.as_bytes().get(1) == Some(&b':') {
        return Err(anyhow!("Invalid library path"));
    }
    let mut out = Vec::new();
    for seg in t.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.chars().any(char::is_control) {
            return Err(anyhow!("Invalid library path"));
        }
        out.push(seg);
    }
    Ok(out.join("/"))
}

/// Validate a library-relative path for SMB2/3 (`/` separator only). Unlike local Windows
/// paths, `smb2` treats literal `\` and trailing spaces inside a segment as filename
/// characters (mapped via SFM PUA on the wire), so only `/` traversal and control chars
/// are rejected.
pub fn normalize_smb_rel(raw: &str) -> Result<String> {
    if raw.is_empty() || raw.starts_with('/') || raw.ends_with('/') {
        return Err(anyhow!("Invalid library path"));
    }
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.chars().any(char::is_control) {
            return Err(anyhow!("Invalid library path"));
        }
    }
    Ok(raw.to_string())
}

/// Convert a `/`-separated path to the SMB wire format (`\`).
pub fn to_wire(path: &str) -> String {
    path.replace('/', "\\")
}

fn parent_of(rel: &str) -> &str {
    rel.rsplit_once('/').map(|(p, _)| p).unwrap_or("")
}

fn filetime_to_unix(ticks: u64) -> i64 {
    (ticks / 10_000_000) as i64 - 11_644_473_600
}

// ───────────────────────────── configuration ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LibraryMode {
    Local,
    Smb,
}

impl LibraryMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            LibraryMode::Local => "local",
            LibraryMode::Smb => "smb",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmbParams {
    pub host: String,
    pub port: u16,
    pub share: String,
    /// Sub-directory inside the share, `/`-separated, no leading/trailing separators.
    pub path: String,
    pub username: String,
    pub password: String,
    pub domain: String,
    pub guest: bool,
    /// Incremental poll interval for the scanner (0 = manual only).
    pub poll_interval_secs: u64,
}

impl Default for SmbParams {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 445,
            share: String::new(),
            path: String::new(),
            username: String::new(),
            password: String::new(),
            domain: String::new(),
            guest: false,
            poll_interval_secs: DEFAULT_POLL_INTERVAL_SECS,
        }
    }
}

impl SmbParams {
    fn fingerprint(&self) -> String {
        format!(
            "{}:{}|{}|{}|{}|{}|{}",
            self.host, self.port, self.share, self.username, self.domain, self.guest, self.password
        )
    }
    pub fn display(&self) -> String {
        let port = if self.port == 445 { String::new() } else { format!(":{}", self.port) };
        let mut s = format!("smb://{}{}/{}", self.host, port, self.share);
        if !self.path.is_empty() {
            s.push('/');
            s.push_str(&self.path);
        }
        s
    }
    /// JSON without the password (never include secrets in API responses).
    pub fn public_json(&self) -> Value {
        json!({
            "host": self.host,
            "port": self.port,
            "share": self.share,
            "path": self.path,
            "username": self.username,
            "domain": self.domain,
            "guest": self.guest,
            "hasPassword": !self.password.is_empty(),
            "pollIntervalSecs": self.poll_interval_secs,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub mode: LibraryMode,
    pub smb: SmbParams,
}

fn source_json(src: &Source) -> Value {
    json!({
        "mode": src.mode.as_str(),
        "smb": {
            "host": src.smb.host, "port": src.smb.port, "share": src.smb.share, "path": src.smb.path,
            "username": src.smb.username, "domain": src.smb.domain, "guest": src.smb.guest,
            "pollIntervalSecs": src.smb.poll_interval_secs,
        }
    })
}

fn parse_source(v: &Value, password: String) -> Option<Source> {
    let mode = match v.get("mode")?.as_str()? {
        "smb" => LibraryMode::Smb,
        _ => LibraryMode::Local,
    };
    let s = v.get("smb").cloned().unwrap_or(json!({}));
    let get = |k: &str| s.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    Some(Source {
        mode,
        smb: SmbParams {
            host: get("host"),
            port: s.get("port").and_then(|p| p.as_u64()).filter(|p| (1..=65535).contains(p)).unwrap_or(445) as u16,
            share: get("share"),
            path: normalize_smb_path(&get("path")).unwrap_or_default(),
            username: get("username"),
            password,
            domain: get("domain"),
            guest: s.get("guest").and_then(|g| g.as_bool()).unwrap_or(false),
            poll_interval_secs: s
                .get("pollIntervalSecs")
                .and_then(|p| p.as_u64())
                .unwrap_or(DEFAULT_POLL_INTERVAL_SECS),
        },
    })
}

fn env_configured(cfg: &Config) -> bool {
    cfg.smb_host.is_some() && cfg.smb_share.is_some()
}

fn env_source(cfg: &Config) -> Source {
    if env_configured(cfg) {
        Source {
            mode: LibraryMode::Smb,
            smb: SmbParams {
                host: cfg.smb_host.clone().unwrap_or_default(),
                port: cfg.smb_port,
                share: cfg.smb_share.clone().unwrap_or_default(),
                path: normalize_smb_path(&cfg.smb_path).unwrap_or_default(),
                username: cfg.smb_username.clone(),
                password: cfg.smb_password.clone(),
                domain: cfg.smb_domain.clone(),
                guest: cfg.smb_guest,
                poll_interval_secs: DEFAULT_POLL_INTERVAL_SECS,
            },
        }
    } else {
        Source { mode: LibraryMode::Local, smb: SmbParams::default() }
    }
}

// ───────────────────────────── guards & results ─────────────────────────────

/// A local path that is removed on drop when it is a temporary copy of an SMB file.
pub struct TempPathGuard {
    path: PathBuf,
    delete: bool,
}

impl TempPathGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn persistent(path: PathBuf) -> Self {
        Self { path, delete: false }
    }
    pub fn temporary(path: PathBuf) -> Self {
        Self { path, delete: true }
    }
    pub fn is_temporary(&self) -> bool {
        self.delete
    }
}

impl Drop for TempPathGuard {
    fn drop(&mut self) {
        if self.delete {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub enum StreamSource {
    Local { file: tokio::fs::File, len: u64 },
    Smb { reader: FileReader, len: u64 },
}

impl StreamSource {
    pub fn len(&self) -> u64 {
        match self {
            StreamSource::Local { len, .. } | StreamSource::Smb { len, .. } => *len,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reader over `count` bytes starting at `start`. SMB reads are pumped in 128 KiB chunks
    /// through a bounded in-memory pipe (backpressure; the pump stops when the client goes away).
    pub async fn into_reader(self, start: u64, count: u64) -> std::io::Result<Box<dyn AsyncRead + Send + Unpin>> {
        match self {
            StreamSource::Local { mut file, .. } => {
                file.seek(std::io::SeekFrom::Start(start)).await?;
                Ok(Box::new(file.take(count)))
            }
            StreamSource::Smb { reader, .. } => {
                let (mut tx, rx) = tokio::io::duplex(256 * 1024);
                tokio::spawn(async move {
                    let end = start + count;
                    let mut off = start;
                    while off < end {
                        let n = STREAM_CHUNK.min(end - off);
                        match reader.read_at(off, n).await {
                            Ok(buf) if buf.is_empty() => break,
                            Ok(buf) => {
                                if tx.write_all(&buf).await.is_err() {
                                    break; // client disconnected / seeked away
                                }
                                off += buf.len() as u64;
                            }
                            Err(e) => {
                                tracing::warn!("smb stream read failed: {e}");
                                break;
                            }
                        }
                    }
                    let _ = tx.shutdown().await;
                    let _ = reader.close().await;
                });
                Ok(Box::new(rx))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct AudioEntry {
    pub rel: String,
    pub size: i64,
    pub mtime: i64,
}

/// Result of walking the library once.
#[derive(Debug, Default)]
pub struct Walk {
    /// The library root could be listed.
    pub available: bool,
    /// Every directory could be listed (only then is it safe to delete rows for missing files).
    pub complete: bool,
    pub error: Option<String>,
    pub files: Vec<AudioEntry>,
    /// Relative paths of `.lrc` / `.txt` files.
    pub sidecars: HashSet<String>,
    /// Directory (relative, "" = root) -> best folder cover image (relative path).
    pub covers: HashMap<String, String>,
}

const COVER_NAMES: [&str; 4] = ["cover", "folder", "front", "album"];
const COVER_EXTS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

struct WalkBuilder {
    walk: Walk,
    cover_rank: HashMap<String, usize>,
}

impl WalkBuilder {
    fn new() -> Self {
        Self { walk: Walk { available: true, complete: true, ..Default::default() }, cover_rank: HashMap::new() }
    }
    fn add_file(&mut self, dir: &str, name: &str, size: i64, mtime: i64) {
        let rel = if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") };
        let lower = name.to_ascii_lowercase();
        let (stem, ext) = lower.rsplit_once('.').unwrap_or((lower.as_str(), ""));
        if scanner::AUDIO_EXTS.contains(&ext) {
            self.walk.files.push(AudioEntry { rel, size, mtime });
        } else if name.ends_with(".lrc") || name.ends_with(".txt") {
            self.walk.sidecars.insert(rel);
        } else if COVER_EXTS.contains(&ext) {
            if let Some(rank) = COVER_NAMES.iter().position(|n| *n == stem) {
                let better = self.cover_rank.get(dir).map(|r| rank < *r).unwrap_or(true);
                if better {
                    self.cover_rank.insert(dir.to_string(), rank);
                    self.walk.covers.insert(dir.to_string(), rel);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StorageStatus {
    pub mode: &'static str,
    pub display_path: String,
    pub available: bool,
    pub writable: bool,
    pub last_error: Option<String>,
}

#[derive(Clone)]
struct CachedStatus {
    available: bool,
    writable: bool,
    last_error: Option<String>,
}

struct Pooled {
    fingerprint: String,
    client: SmbClient,
    tree: Tree,
}

// ───────────────────────────── SMB connection helpers ─────────────────────────────

fn client_config(p: &SmbParams, username: String, password: String) -> ClientConfig {
    ClientConfig {
        addr: format!("{}:{}", p.host, p.port),
        timeout: Duration::from_secs(10),
        username,
        password,
        domain: p.domain.clone(),
        auto_reconnect: true,
        response_timeout: Some(Duration::from_secs(30)),
        ..Default::default()
    }
}

/// Connect (and authenticate) without selecting a share. Guest mode tries anonymous first,
/// then the named `Guest` account.
async fn connect_client(p: &SmbParams) -> smb2::Result<SmbClient> {
    let creds: Vec<(String, String)> = if p.guest {
        vec![(String::new(), String::new()), ("Guest".into(), String::new())]
    } else {
        vec![(p.username.clone(), p.password.clone())]
    };
    let mut last = None;
    for (u, pw) in creds {
        match SmbClient::connect(client_config(p, u, pw)).await {
            Ok(c) => return Ok(c),
            Err(e) => last = Some(e),
        }
    }
    Err(last.expect("at least one credential attempt"))
}

async fn connect_pooled(p: &SmbParams) -> smb2::Result<Pooled> {
    let mut client = connect_client(p).await?;
    let tree = client.connect_share(&p.share).await?;
    Ok(Pooled { fingerprint: p.fingerprint(), client, tree })
}

macro_rules! smb_call {
    ($self:expr, $p:expr, |$c:ident, $t:ident| $body:expr) => {{
        let mut attempt = 0u8;
        loop {
            let mut guard = match $self.lease($p).await {
                Ok(g) => g,
                Err(e) => break Err(e),
            };
            let pooled = guard.as_mut().expect("leased connection");
            let $c: &mut SmbClient = &mut pooled.client;
            let $t: &mut Tree = &mut pooled.tree;
            match $body.await {
                Ok(v) => break Ok(v),
                Err(e) if attempt == 0 && is_transport(&e) => {
                    attempt += 1;
                    *guard = None; // drop the dead connection and retry once on a fresh one
                    continue;
                }
                Err(e) => break Err(e),
            }
        }
    }};
}

/// Join an SMB base sub-path and a relative path using `/`, which `smb2` expects and
/// translates to wire `\` internally via `smb2::encode_path` (preserving literal `\` in names).
pub fn smb_join(base: &str, rel: &str) -> String {
    match (base.is_empty(), rel.is_empty()) {
        (true, true) => String::new(),
        (false, true) => base.to_string(),
        (true, false) => rel.to_string(),
        (false, false) => format!("{base}/{rel}"),
    }
}

fn wire_join(p: &SmbParams, rel: &str) -> String {
    smb_join(&p.path, rel)
}

// ───────────────────────────── storage ─────────────────────────────

pub struct LibraryStorage {
    source: RwLock<Source>,
    pool: tokio::sync::Mutex<Option<Pooled>>,
    status_cache: Mutex<Option<(Instant, CachedStatus)>>,
    probe_inflight: AtomicBool,
    /// Woken when the library source changes so the watcher re-arms immediately.
    pub changed: tokio::sync::Notify,
    local_root: PathBuf,
    tmp_dir: PathBuf,
    env_configured: bool,
}

struct ProbeInflightGuard<'a>(&'a AtomicBool);
impl Drop for ProbeInflightGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl LibraryStorage {
    pub fn new(cfg: &Config, db: &Db) -> Self {
        let source = {
            let conn = db.lock().unwrap();
            match db::get_setting(&conn, SOURCE_KEY).and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
                Some(v) => {
                    let pw = db::get_setting(&conn, PASSWORD_KEY).unwrap_or_default();
                    parse_source(&v, pw).unwrap_or_else(|| env_source(cfg))
                }
                None => env_source(cfg),
            }
        };
        Self {
            source: RwLock::new(source),
            pool: tokio::sync::Mutex::new(None),
            status_cache: Mutex::new(None),
            probe_inflight: AtomicBool::new(false),
            changed: tokio::sync::Notify::new(),
            local_root: cfg.library_dir.clone(),
            tmp_dir: cfg.smb_tmp_dir(),
            env_configured: env_configured(cfg),
        }
    }

    pub fn source(&self) -> Source {
        self.source.read().unwrap().clone()
    }
    pub fn mode(&self) -> LibraryMode {
        self.source.read().unwrap().mode
    }
    pub fn env_configured(&self) -> bool {
        self.env_configured
    }
    pub fn local_root(&self) -> &Path {
        &self.local_root
    }
    fn smb_params(&self) -> SmbParams {
        self.source.read().unwrap().smb.clone()
    }
    pub fn invalidate_status(&self) {
        *self.status_cache.lock().unwrap() = None;
    }

    pub fn display_path(&self) -> String {
        let s = self.source();
        match s.mode {
            LibraryMode::Local => self.local_root.to_string_lossy().into_owned(),
            LibraryMode::Smb => s.smb.display(),
        }
    }

    /// Persist and activate a new source. Resets the connection pool and status cache.
    pub async fn set_source(&self, db: &Db, src: Source) -> Result<()> {
        {
            let conn = db.lock().unwrap();
            db::set_setting(&conn, SOURCE_KEY, &source_json(&src).to_string())?;
            db::set_setting(&conn, PASSWORD_KEY, &src.smb.password)?;
        }
        *self.source.write().unwrap() = src;
        *self.pool.lock().await = None;
        self.invalidate_status();
        self.changed.notify_one();
        Ok(())
    }

    async fn lease(&self, p: &SmbParams) -> smb2::Result<tokio::sync::MutexGuard<'_, Option<Pooled>>> {
        let mut g = self.pool.lock().await;
        let fp = p.fingerprint();
        let stale = match g.as_ref() {
            Some(x) => x.fingerprint != fp || x.client.is_disconnected(),
            None => true,
        };
        if stale {
            *g = None;
            *g = Some(connect_pooled(p).await?);
        }
        Ok(g)
    }

    // ───── status ─────

    pub async fn status(&self, app: &AppState) -> StorageStatus {
        let src = self.source();
        match src.mode {
            LibraryMode::Local => {
                let root = self.local_root.clone();
                let (available, writable) = tokio::task::spawn_blocking(move || {
                    let a = root.is_dir();
                    (a, a && local_writable(&root))
                })
                .await
                .unwrap_or((false, false));
                StorageStatus {
                    mode: "local",
                    display_path: self.display_path(),
                    available,
                    writable,
                    last_error: if available { None } else { Some("Library directory is not available".into()) },
                }
            }
            LibraryMode::Smb => {
                let cached = {
                    let c = self.status_cache.lock().unwrap();
                    c.as_ref().map(|(at, s)| (*at, s.clone()))
                };
                if let Some((at, s)) = &cached {
                    if at.elapsed() < STATUS_TTL {
                        return StorageStatus {
                            mode: "smb",
                            display_path: src.smb.display(),
                            available: s.available,
                            writable: s.writable,
                            last_error: s.last_error.clone(),
                        };
                    }
                }
                let scan_running = app.scan.running.load(Ordering::SeqCst);
                if let Some((_, s)) = &cached {
                    if scan_running || self.probe_inflight.swap(true, Ordering::AcqRel) {
                        return StorageStatus {
                            mode: "smb",
                            display_path: src.smb.display(),
                            available: s.available,
                            writable: s.writable,
                            last_error: s.last_error.clone(),
                        };
                    }
                } else if self.probe_inflight.swap(true, Ordering::AcqRel) {
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    if let Some((_, s)) = self
                        .status_cache
                        .lock()
                        .unwrap()
                        .as_ref()
                        .map(|(at, s)| (*at, s.clone()))
                    {
                        return StorageStatus {
                            mode: "smb",
                            display_path: src.smb.display(),
                            available: s.available,
                            writable: s.writable,
                            last_error: s.last_error,
                        };
                    }
                    return StorageStatus {
                        mode: "smb",
                        display_path: src.smb.display(),
                        available: true,
                        writable: false,
                        last_error: None,
                    };
                }
                let _probe_guard = ProbeInflightGuard(&self.probe_inflight);
                let s = match tokio::time::timeout(Duration::from_secs(8), self.probe_smb(&src.smb)).await {
                    Ok(fresh) => {
                        *self.status_cache.lock().unwrap() = Some((Instant::now(), fresh.clone()));
                        fresh
                    }
                    Err(_) => {
                        if let Some((_, stale)) = cached {
                            stale
                        } else {
                            CachedStatus {
                                available: false,
                                writable: false,
                                last_error: Some("Timed out checking SMB library availability".into()),
                            }
                        }
                    }
                };
                StorageStatus {
                    mode: "smb",
                    display_path: src.smb.display(),
                    available: s.available,
                    writable: s.writable,
                    last_error: s.last_error,
                }
            }
        }
    }

    async fn probe_smb(&self, p: &SmbParams) -> CachedStatus {
        if p.host.is_empty() || p.share.is_empty() {
            return CachedStatus { available: false, writable: false, last_error: Some("SMB host and share are required".into()) };
        }
        let base = wire_join(p, "");
        let listing = smb_call!(self, p, |c, t| c.list_directory(t, &base));
        if let Err(e) = listing {
            return CachedStatus { available: false, writable: false, last_error: Some(e.to_string()) };
        }
        let probe = wire_join(p, &format!(".hitori-write-probe-{}", Uuid::new_v4()));
        let wrote = smb_call!(self, p, |c, t| c.write_file(t, &probe, b"hitori"));
        match wrote {
            Ok(_) => {
                let _ = smb_call!(self, p, |c, t| c.delete_file(t, &probe));
                CachedStatus { available: true, writable: true, last_error: None }
            }
            Err(_) => CachedStatus { available: true, writable: false, last_error: None },
        }
    }

    pub async fn is_writable(&self, app: &AppState) -> bool {
        self.status(app).await.writable
    }

    // ───── path-level operations ─────

    fn local_abs(&self, rel: &str) -> Result<PathBuf> {
        let rel = normalize_rel(rel)?;
        scanner::safe_resolve(&self.local_root, &rel).ok_or_else(|| not_found("File"))
    }

    pub async fn exists(&self, _app: &AppState, rel: &str) -> Result<bool> {
        match self.mode() {
            LibraryMode::Local => {
                let rel = normalize_rel(rel)?;
                Ok(self.local_root.join(&rel).exists())
            }
            LibraryMode::Smb => {
                let rel = normalize_smb_rel(rel)?;
                let p = self.smb_params();
                let path = wire_join(&p, &rel);
                match smb_call!(self, &p, |c, t| c.stat(t, &path)) {
                    Ok(_) => Ok(true),
                    Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
                    Err(e) => Err(anyhow!("{e}")),
                }
            }
        }
    }

    /// `(size_bytes, mtime_secs)`.
    pub async fn stat(&self, _app: &AppState, rel: &str) -> Result<(i64, i64)> {
        match self.mode() {
            LibraryMode::Local => {
                let abs = self.local_abs(rel)?;
                let meta = tokio::fs::metadata(&abs).await?;
                Ok((meta.len() as i64, meta_mtime(&meta)))
            }
            LibraryMode::Smb => {
                let rel = normalize_smb_rel(rel)?;
                let p = self.smb_params();
                let path = wire_join(&p, &rel);
                let info = smb_call!(self, &p, |c, t| c.stat(t, &path)).map_err(from_smb)?;
                Ok((info.size as i64, filetime_to_unix(info.modified.0)))
            }
        }
    }

    pub async fn read_bytes(&self, _app: &AppState, rel: &str) -> Result<Vec<u8>> {
        match self.mode() {
            LibraryMode::Local => Ok(tokio::fs::read(self.local_abs(rel)?).await?),
            LibraryMode::Smb => {
                let rel = normalize_smb_rel(rel)?;
                let p = self.smb_params();
                let path = wire_join(&p, &rel);
                smb_call!(self, &p, |c, t| c.read_file(t, &path)).map_err(from_smb)
            }
        }
    }

    /// Local path for tools that need a real file (lofty, ffmpeg). Local mode returns the actual
    /// file; SMB mode streams it into `<data>/smb-tmp/` (removed when the guard drops).
    pub async fn download_to_temp(&self, app: &AppState, rel: &str, ext: &str) -> Result<TempPathGuard> {
        match self.mode() {
            LibraryMode::Local => Ok(TempPathGuard::persistent(self.local_abs(rel)?)),
            LibraryMode::Smb => {
                let rel = normalize_smb_rel(rel)?;
                tokio::fs::create_dir_all(&self.tmp_dir).await?;
                let ext: String = ext.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
                let name = if ext.is_empty() { Uuid::new_v4().to_string() } else { format!("{}.{ext}", Uuid::new_v4()) };
                let guard = TempPathGuard::temporary(self.tmp_dir.join(name));
                let reader = match self.open_stream_reader(app, &rel).await? {
                    StreamSource::Smb { reader, .. } => reader,
                    StreamSource::Local { .. } => return Err(anyhow!("unexpected local source")),
                };
                let size = reader.size();
                let mut out = tokio::fs::File::create(guard.path()).await?;
                let mut off = 0u64;
                while off < size {
                    let buf = reader.read_at(off, IO_CHUNK as u64).await.map_err(from_smb)?;
                    if buf.is_empty() {
                        break;
                    }
                    out.write_all(&buf).await?;
                    off += buf.len() as u64;
                }
                out.flush().await?;
                let _ = reader.close().await;
                Ok(guard)
            }
        }
    }

    /// Open a file for streaming. The SMB reader is owned, so no connection lock is held
    /// while the file is being played.
    pub async fn open_stream_reader(&self, _app: &AppState, rel: &str) -> Result<StreamSource> {
        match self.mode() {
            LibraryMode::Local => {
                let abs = self.local_abs(rel)?;
                let file = tokio::fs::File::open(&abs).await?;
                let len = file.metadata().await?.len();
                Ok(StreamSource::Local { file, len })
            }
            LibraryMode::Smb => {
                let rel = normalize_smb_rel(rel)?;
                let p = self.smb_params();
                let path = wire_join(&p, &rel);
                let reader = smb_call!(self, &p, |c, t| c.open_file_reader(t, &path)).map_err(from_smb)?;
                let len = reader.size();
                Ok(StreamSource::Smb { reader, len })
            }
        }
    }

    async fn mkdir_all(&self, p: &SmbParams, dir_rel: &str) -> Result<()> {
        let mut cur = String::new();
        for seg in dir_rel.split('/').filter(|s| !s.is_empty()) {
            if !cur.is_empty() {
                cur.push('/');
            }
            cur.push_str(seg);
            let path = wire_join(p, &cur);
            if let Err(e) = smb_call!(self, p, |c, t| c.create_directory(t, &path)) {
                if e.kind() == ErrorKind::AlreadyExists {
                    continue;
                }
                // Some servers report a different status for an existing directory.
                let is_dir = smb_call!(self, p, |c, t| c.stat(t, &path)).map(|i| i.is_directory).unwrap_or(false);
                if !is_dir {
                    return Err(anyhow!("cannot create directory '{cur}': {e}"));
                }
            }
        }
        Ok(())
    }

    /// Move a local file into the library at `dst_rel` (creating parent directories). The local
    /// source is consumed (renamed, or copied then removed). Returns the final `(size, mtime)`.
    pub async fn put_file_from_local(&self, app: &AppState, local_src: &Path, dst_rel: &str) -> Result<(i64, i64)> {
        match self.mode() {
            LibraryMode::Local => {
                let (_, dst) = crate::file_ops::resolve_destination(&self.local_root, dst_rel).map_err(|e| anyhow!(e.message))?;
                let src = local_src.to_path_buf();
                let dst2 = dst.clone();
                tokio::task::spawn_blocking(move || move_file_robust(&src, &dst2)).await??;
                let meta = tokio::fs::metadata(&dst).await?;
                Ok((meta.len() as i64, meta_mtime(&meta)))
            }
            LibraryMode::Smb => {
                let rel = normalize_smb_rel(dst_rel)?;
                let p = self.smb_params();
                self.mkdir_all(&p, parent_of(&rel)).await?;
                let path = wire_join(&p, &rel);
                let mut writer = smb_call!(self, &p, |c, t| c.create_file_writer(t, &path)).map_err(from_smb)?;
                let mut f = tokio::fs::File::open(local_src).await?;
                let mut buf = vec![0u8; IO_CHUNK];
                let copy: Result<()> = async {
                    loop {
                        let n = f.read(&mut buf).await?;
                        if n == 0 {
                            break;
                        }
                        writer.write_chunk(&buf[..n]).await.map_err(from_smb)?;
                    }
                    Ok(())
                }
                .await;
                match copy {
                    Ok(()) => {
                        writer.finish().await.map_err(from_smb)?;
                    }
                    Err(e) => {
                        let _ = writer.abort().await;
                        self.invalidate_status();
                        return Err(e);
                    }
                }
                drop(f);
                let _ = tokio::fs::remove_file(local_src).await;
                self.stat(app, &rel).await
            }
        }
    }

    /// Server-side rename / local move, creating the target's parent directories.
    pub async fn rename(&self, _app: &AppState, from_rel: &str, to_rel: &str) -> Result<()> {
        match self.mode() {
            LibraryMode::Local => {
                let from = normalize_rel(from_rel)?;
                let to = normalize_rel(to_rel)?;
                let src = self.local_abs(&from)?;
                let (_, dst) = crate::file_ops::resolve_destination(&self.local_root, &to).map_err(|e| anyhow!(e.message))?;
                tokio::task::spawn_blocking(move || move_file_robust(&src, &dst)).await??;
                Ok(())
            }
            LibraryMode::Smb => {
                let from = normalize_smb_rel(from_rel)?;
                let to = normalize_smb_rel(to_rel)?;
                let p = self.smb_params();
                self.mkdir_all(&p, parent_of(&to)).await?;
                let (a, b) = (wire_join(&p, &from), wire_join(&p, &to));
                smb_call!(self, &p, |c, t| c.rename(t, &a, &b)).map_err(from_smb)
            }
        }
    }

    pub async fn remove_file(&self, _app: &AppState, rel: &str) -> Result<()> {
        match self.mode() {
            LibraryMode::Local => {
                let rel = normalize_rel(rel)?;
                let abs = self.local_abs(&rel)?;
                match tokio::fs::remove_file(&abs).await {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(not_found(&rel)),
                    Err(e) => Err(e.into()),
                }
            }
            LibraryMode::Smb => {
                let rel = normalize_smb_rel(rel)?;
                let p = self.smb_params();
                let path = wire_join(&p, &rel);
                smb_call!(self, &p, |c, t| c.delete_file(t, &path)).map_err(from_smb)
            }
        }
    }

    /// Delete now-empty parent directories of `from_rel`, stopping at the library root.
    pub async fn prune_empty_parents(&self, _app: &AppState, from_rel: &str) {
        match self.mode() {
            LibraryMode::Local => {
                let Ok(rel) = normalize_rel(from_rel) else { return };
                let mut dir = parent_of(&rel).to_string();
                let root = self.local_root.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let Ok(canon) = root.canonicalize() else { return };
                    while !dir.is_empty() {
                        let abs = canon.join(&dir);
                        if !abs.starts_with(&canon) || std::fs::remove_dir(&abs).is_err() {
                            break;
                        }
                        dir = parent_of(&dir).to_string();
                    }
                })
                .await;
            }
            LibraryMode::Smb => {
                let Ok(rel) = normalize_smb_rel(from_rel) else { return };
                let mut dir = parent_of(&rel).to_string();
                let p = self.smb_params();
                while !dir.is_empty() {
                    let path = wire_join(&p, &dir);
                    let Ok(entries) = smb_call!(self, &p, |c, t| c.list_directory(t, &path)) else { break };
                    if entries.iter().any(|e| e.name != "." && e.name != "..") {
                        break;
                    }
                    if smb_call!(self, &p, |c, t| c.delete_directory(t, &path)).is_err() {
                        break;
                    }
                    dir = parent_of(&dir).to_string();
                }
            }
        }
    }

    /// Walk the whole library once, collecting audio files plus sidecar / cover lookup tables.
    pub async fn walk_audio_files(&self, _app: &AppState) -> Walk {
        match self.mode() {
            LibraryMode::Local => {
                let root = self.local_root.clone();
                tokio::task::spawn_blocking(move || walk_local(&root)).await.unwrap_or_default()
            }
            LibraryMode::Smb => self.walk_smb().await,
        }
    }

    async fn walk_smb(&self) -> Walk {
        let p = self.smb_params();
        if p.host.is_empty() || p.share.is_empty() {
            return Walk { error: Some("SMB host and share are required".into()), ..Default::default() };
        }
        let mut b = WalkBuilder::new();
        let mut stack = vec![String::new()];
        let mut first = true;
        while let Some(dir) = stack.pop() {
            let path = wire_join(&p, &dir);
            match smb_call!(self, &p, |c, t| c.list_directory(t, &path)) {
                Ok(entries) => {
                    for e in entries {
                        if e.name == "." || e.name == ".." {
                            continue;
                        }
                        if e.is_directory {
                            stack.push(if dir.is_empty() { e.name } else { format!("{dir}/{}", e.name) });
                        } else {
                            b.add_file(&dir, &e.name, e.size as i64, filetime_to_unix(e.modified.0));
                        }
                    }
                }
                Err(e) => {
                    if first {
                        self.invalidate_status();
                        return Walk { error: Some(e.to_string()), ..Default::default() };
                    }
                    tracing::warn!("smb scan: cannot list '{dir}': {e}");
                    b.walk.complete = false;
                }
            }
            first = false;
        }
        b.walk
    }
}

fn meta_mtime(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn local_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".hitori-write-probe-{}", Uuid::new_v4()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(f) => {
            drop(f);
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

pub fn move_file_robust(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(src, dst)?;
            std::fs::remove_file(src)?;
            Ok(())
        }
    }
}

fn walk_local(root: &Path) -> Walk {
    let Ok(canon) = root.canonicalize() else {
        return Walk { error: Some("Library directory is not available".into()), ..Default::default() };
    };
    if !canon.is_dir() {
        return Walk { error: Some("Library directory is not available".into()), ..Default::default() };
    }
    let mut b = WalkBuilder::new();
    for entry in walkdir::WalkDir::new(&canon).follow_links(false) {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                tracing::warn!("scan: walk error: {e}");
                b.walk.complete = false;
                continue;
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            b.walk.complete = false;
            continue;
        };
        let rel = entry
            .path()
            .strip_prefix(&canon)
            .unwrap_or(entry.path())
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let dir = parent_of(&rel).to_string();
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        b.add_file(&dir, &name, meta.len() as i64, meta_mtime(&meta));
    }
    b.walk
}

// ───────────────────────────── API: source / test / browse ─────────────────────────────

fn status_json(st: &StorageStatus) -> Value {
    json!({
        "mode": st.mode,
        "displayPath": st.display_path,
        "available": st.available,
        "writable": st.writable,
        "lastError": st.last_error,
    })
}

pub async fn source_payload(app: &AppState) -> Value {
    let st = app.storage.status(app).await;
    let src = app.storage.source();
    json!({
        "mode": st.mode,
        "localPath": app.cfg.library_dir.to_string_lossy(),
        "displayPath": st.display_path,
        "available": st.available,
        "writable": st.writable,
        "lastError": st.last_error,
        "envConfigured": app.storage.env_configured(),
        "smb": src.smb.public_json(),
    })
}

pub async fn get_source(State(app): State<AppState>) -> ApiResult<Json<Value>> {
    Ok(Json(source_payload(&app).await))
}

fn str_field<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(|x| x.as_str())
}

/// Validate a posted `smb` object on top of `base`. Passwords are handled by the caller.
fn apply_smb_fields(base: &SmbParams, v: &Value) -> ApiResult<SmbParams> {
    let mut p = base.clone();
    if let Some(h) = str_field(v, "host") {
        let h = h.trim();
        if h.is_empty() || h.contains(['/', '\\', ' ']) || h.chars().any(char::is_control) {
            return Err(ApiError::bad_request("host must be a hostname or IP address"));
        }
        p.host = h.to_string();
    }
    if let Some(port) = v.get("port") {
        let n = port.as_u64().filter(|n| (1..=65535).contains(n));
        p.port = n.ok_or_else(|| ApiError::bad_request("port must be 1-65535"))? as u16;
    }
    if let Some(s) = str_field(v, "share") {
        let s = s.trim();
        if s.contains(['/', '\\']) || s.chars().any(char::is_control) {
            return Err(ApiError::bad_request("share must be a plain share name (no slashes)"));
        }
        p.share = s.to_string();
    }
    if let Some(path) = str_field(v, "path") {
        p.path = normalize_smb_path(path).map_err(ApiError::bad_request)?;
    }
    if let Some(u) = str_field(v, "username") {
        p.username = u.trim().to_string();
    }
    if let Some(d) = str_field(v, "domain") {
        p.domain = d.trim().to_string();
    }
    if let Some(g) = v.get("guest") {
        p.guest = g.as_bool().ok_or_else(|| ApiError::bad_request("guest must be a boolean"))?;
    }
    if let Some(i) = v.get("pollIntervalSecs") {
        let n = i.as_u64().filter(|n| *n == 0 || (10..=86_400).contains(n));
        p.poll_interval_secs = n.ok_or_else(|| ApiError::bad_request("pollIntervalSecs must be 0 or 10-86400"))?;
    }
    // Password: explicit value wins; clearPassword / guest clear it; otherwise keep the saved one.
    let clear = v.get("clearPassword").and_then(|c| c.as_bool()).unwrap_or(false);
    match str_field(v, "password").filter(|s| !s.is_empty()) {
        Some(pw) => p.password = pw.to_string(),
        None if clear => p.password.clear(),
        None => {}
    }
    if p.guest {
        p.password.clear();
        p.username.clear();
    }
    Ok(p)
}

pub async fn put_source(State(app): State<AppState>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let mode = match str_field(&b, "mode") {
        Some("local") => LibraryMode::Local,
        Some("smb") => LibraryMode::Smb,
        _ => return Err(ApiError::bad_request("mode must be 'local' or 'smb'")),
    };
    let current = app.storage.source();
    let smb = match b.get("smb") {
        Some(v) if v.is_object() => apply_smb_fields(&current.smb, v)?,
        Some(Value::Null) | None => current.smb.clone(),
        Some(_) => return Err(ApiError::bad_request("smb must be an object")),
    };
    if mode == LibraryMode::Smb && (smb.host.is_empty() || smb.share.is_empty()) {
        return Err(ApiError::bad_request("SMB host and share are required"));
    }
    app.storage
        .set_source(&app.db, Source { mode, smb })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let payload = source_payload(&app).await;
    let auto_scan = b.get("autoScan").and_then(|a| a.as_bool()).unwrap_or(true);
    let mut out = payload;
    out["scanStarted"] = json!(false);
    if auto_scan {
        let st = app.clone();
        tokio::spawn(async move {
            if let Err(e) = scanner::run_scan(&st).await {
                tracing::warn!("scan after source change failed: {e}");
            }
        });
        out["scanStarted"] = json!(true);
    }
    Ok(Json(out))
}

/// Params for test / browse: posted fields over defaults, falling back to the saved password.
fn request_params(app: &AppState, b: &Value) -> ApiResult<SmbParams> {
    let mut base = SmbParams::default();
    let saved = app.storage.source().smb;
    // Reuse the saved password only when the caller did not supply credentials of their own
    // and targets the same server/account.
    let target_host = str_field(b, "host").map(str::trim).unwrap_or("");
    if target_host.is_empty() {
        return Err(ApiError::bad_request("host is required"));
    }
    let same_target = saved.host.eq_ignore_ascii_case(target_host)
        && str_field(b, "username").map(str::trim).unwrap_or(&saved.username) == saved.username;
    if same_target {
        base.password = saved.password.clone();
    }
    let mut p = apply_smb_fields(&base, b)?;
    if p.host.is_empty() {
        return Err(ApiError::bad_request("host is required"));
    }
    if p.guest {
        p.password.clear();
    }
    Ok(p)
}

fn share_is_disk(s: &smb2::ShareInfo) -> bool {
    let n = s.name.to_ascii_uppercase();
    s.share_type & 0x0FFF_FFFF == 0 && !n.ends_with('$') && n != "IPC$" && n != "PRINT$" && n != "ADMIN$"
}

async fn list_disk_shares(client: &mut SmbClient) -> Vec<Value> {
    client
        .list_shares()
        .await
        .map(|v| {
            v.into_iter()
                .filter(share_is_disk)
                .map(|s| json!({ "name": s.name, "comment": s.comment }))
                .collect()
        })
        .unwrap_or_default()
}

pub async fn smb_test(State(app): State<AppState>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let p = request_params(&app, &b)?;
    let display = p.display();
    let fail = |err: String, shares: Vec<Value>| {
        Json(json!({
            "ok": false, "displayPath": display, "writable": false,
            "folderCount": 0, "audioCount": 0, "shares": shares, "error": err,
        }))
    };
    let mut client = match connect_client(&p).await {
        Ok(c) => c,
        Err(e) => return Ok(fail(e.to_string(), vec![])),
    };
    let shares = list_disk_shares(&mut client).await;
    if p.share.is_empty() {
        return Ok(Json(json!({
            "ok": true, "displayPath": display, "writable": false,
            "folderCount": 0, "audioCount": 0, "shares": shares, "error": Value::Null,
        })));
    }
    let mut tree = match client.connect_share(&p.share).await {
        Ok(t) => t,
        Err(e) => return Ok(fail(e.to_string(), shares)),
    };
    let base = wire_join(&p, "");
    let entries = match client.list_directory(&mut tree, &base).await {
        Ok(e) => e,
        Err(e) => return Ok(fail(e.to_string(), shares)),
    };
    let folder_count = entries.iter().filter(|e| e.is_directory && e.name != "." && e.name != "..").count();
    let audio_count = entries
        .iter()
        .filter(|e| !e.is_directory && scanner::is_audio(Path::new(&e.name)))
        .count();
    let probe = wire_join(&p, &format!(".hitori-write-probe-{}", Uuid::new_v4()));
    let writable = client.write_file(&tree, &probe, b"hitori").await.is_ok();
    if writable {
        let _ = client.delete_file(&tree, &probe).await;
    }
    Ok(Json(json!({
        "ok": true, "displayPath": display, "writable": writable,
        "folderCount": folder_count, "audioCount": audio_count, "shares": shares, "error": Value::Null,
    })))
}

pub async fn smb_browse(State(app): State<AppState>, Json(b): Json<Value>) -> ApiResult<Json<Value>> {
    let p = request_params(&app, &b)?;
    let mut client = connect_client(&p)
        .await
        .map_err(|e| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, format!("SMB connection failed: {e}")))?;
    if p.share.is_empty() {
        let shares = list_disk_shares(&mut client).await;
        return Ok(Json(json!({ "kind": "shares", "host": p.host, "port": p.port, "shares": shares })));
    }
    let mut tree = client
        .connect_share(&p.share)
        .await
        .map_err(|e| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, format!("Cannot open share '{}': {e}", p.share)))?;
    let wire = wire_join(&p, "");
    let entries = client
        .list_directory(&mut tree, &wire)
        .await
        .map_err(|e| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, format!("Cannot list directory: {e}")))?;
    let mut dirs: Vec<String> = entries
        .iter()
        .filter(|e| e.is_directory && e.name != "." && e.name != ".." && !e.name.starts_with('$'))
        .map(|e| e.name.clone())
        .collect();
    dirs.sort_by_key(|n| n.to_lowercase());
    let audio_count = entries
        .iter()
        .filter(|e| !e.is_directory && scanner::is_audio(Path::new(&e.name)))
        .count();
    let join = |name: &str| if p.path.is_empty() { name.to_string() } else { format!("{}/{name}", p.path) };
    let parent: Value = if p.path.is_empty() { Value::Null } else { json!(parent_of(&p.path)) };
    Ok(Json(json!({
        "kind": "directory",
        "host": p.host,
        "port": p.port,
        "share": p.share,
        "path": p.path,
        "parentPath": parent,
        "audioCount": audio_count,
        "directories": dirs.iter().map(|n| json!({ "name": n, "path": join(n) })).collect::<Vec<_>>(),
    })))
}

/// Used by `GET /api/library`: mode / error summary.
pub async fn library_summary(app: &AppState) -> (StorageStatus, Value) {
    let st = app.storage.status(app).await;
    let v = status_json(&st);
    (st, v)
}
