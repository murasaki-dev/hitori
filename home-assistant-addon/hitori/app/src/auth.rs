use crate::{db::now_secs, error::{ApiError, ApiResult}, state::AppState};
use axum::{
    extract::Request,
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Extension, Json,
};
use ring::{digest, hmac, pbkdf2, rand::{SecureRandom, SystemRandom}};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::json;
use subtle::ConstantTimeEq;
use std::{
    collections::HashMap,
    num::NonZeroU32,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const COOKIE: &str = "hitori_session";
const SESSION_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const CAST_TTL_SECS: i64 = 12 * 60 * 60;
const ATTEMPT_WINDOW: Duration = Duration::from_secs(60);
const HASH_ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

#[derive(Clone)]
pub(crate) struct Auth(Arc<AuthInner>);

struct AuthInner {
    app: AppState,
    setup_code_hash: [u8; 32],
    cast_key: hmac::Key,
    sessions: Mutex<HashMap<[u8; 32], Instant>>,
    attempts: Mutex<[(Instant, u8); 2]>,
}

impl Auth {
    pub(crate) fn new(app: AppState) -> Self {
        app.db.lock().unwrap().execute_batch(
            "CREATE TABLE IF NOT EXISTS auth_admin (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                username TEXT NOT NULL,
                password_salt BLOB NOT NULL,
                password_hash BLOB NOT NULL
            )",
        ).expect("initialize authentication schema");

        let needs_setup = admin(&app).expect("read authentication state").is_none();
        let setup_code_hash = if needs_setup {
            let code = app.cfg.auth_setup_code.clone().unwrap_or_else(|| {
                let code = encode_hex(&random_bytes::<24>());
                tracing::warn!("Hitori first-run setup code: {code}");
                code
            });
            token_hash(&code)
        } else {
            random_bytes()
        };
        Self(Arc::new(AuthInner {
            app,
            setup_code_hash,
            cast_key: hmac::Key::new(hmac::HMAC_SHA256, &random_bytes::<32>()),
            sessions: Mutex::new(HashMap::new()),
            attempts: Mutex::new([(Instant::now(), 0); 2]),
        }))
    }

    fn limit(&self, setup: bool) -> ApiResult<()> {
        let mut attempts = self.0.attempts.lock().unwrap();
        let (start, count) = &mut attempts[usize::from(setup)];
        if start.elapsed() >= ATTEMPT_WINDOW {
            *start = Instant::now();
            *count = 0;
        }
        if *count >= if setup { 5 } else { 10 } {
            return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "Too many attempts. Try again in a minute."));
        }
        *count += 1;
        Ok(())
    }

    fn session(&self, headers: &HeaderMap) -> Option<([u8; 32], bool)> {
        let (token, cookie) = if let Some(auth) = headers.get(header::AUTHORIZATION) {
            let (scheme, token) = auth.to_str().ok()?.split_once(' ')?;
            if !scheme.eq_ignore_ascii_case("Bearer") {
                return None;
            }
            (token, false)
        } else {
            let token = headers.get_all(header::COOKIE).iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .filter_map(|v| v.trim().split_once('='))
                .find_map(|(name, token)| (name == COOKIE).then_some(token))?;
            (token, true)
        };
        if token.len() != 64 {
            return None;
        }
        let key = token_hash(token);
        let mut sessions = self.0.sessions.lock().unwrap();
        let valid = *sessions.get(&key)? > Instant::now();
        if !valid {
            sessions.remove(&key);
        }
        valid.then_some((key, cookie))
    }

    fn issue_session(&self, headers: &HeaderMap) -> Response {
        let token = encode_hex(&random_bytes::<32>());
        let now = Instant::now();
        let expires_at = now_secs() + SESSION_TTL.as_secs() as i64;
        let previous = self.session(headers).map(|(key, _)| key);
        let mut sessions = self.0.sessions.lock().unwrap();
        sessions.retain(|key, expires| *expires > now && Some(*key) != previous);
        sessions.insert(token_hash(&token), now + SESSION_TTL);
        let bearer = header_equals(headers, "x-hitori-auth-mode", "bearer");
        let mut response = if bearer {
            Json(json!({ "authenticated": true, "token": token, "expiresAt": expires_at })).into_response()
        } else {
            Json(json!({ "authenticated": true, "expiresAt": expires_at })).into_response()
        };
        if !bearer {
            self.set_cookie(&mut response, headers, &token, SESSION_TTL.as_secs());
        }
        response
    }

    fn set_cookie(&self, response: &mut Response, headers: &HeaderMap, token: &str, max_age: u64) {
        let https_origin = headers.get(header::ORIGIN)
            .and_then(|origin| origin.to_str().ok())
            .is_some_and(|origin| origin.starts_with("https://"));
        let secure = if self.0.app.cfg.auth_secure_cookie || https_origin { "; Secure" } else { "" };
        let value = format!("{COOKIE}={token}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}");
        response.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&value).unwrap());
    }

    /// A Cast receiver receives a signed capability for one exact media path.
    pub(crate) fn cast_token(&self, path: &str) -> String {
        let expires = now_secs() + CAST_TTL_SECS;
        let signature = hmac::sign(&self.0.cast_key, format!("{expires}:{path}").as_bytes());
        format!("{expires}.{}", encode_hex(signature.as_ref()))
    }

    fn accepts_cast(&self, req: &Request) -> bool {
        let path = req.uri().path();
        let stream = path.strip_prefix("/api/tracks/")
            .and_then(|tail| tail.strip_suffix("/stream"))
            .is_some_and(|id| id.parse::<i64>().is_ok());
        let artwork = path.strip_prefix("/artwork/")
            .is_some_and(|name| !name.is_empty() && !name.contains('/'));
        if !(stream || artwork) || !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
            return false;
        }
        let Some((expiry, signature)) = req.uri().query()
            .and_then(|query| query.split('&').find_map(|field| field.strip_prefix("castToken=")))
            .and_then(|token| token.split_once('.'))
        else {
            return false;
        };
        let Ok(expires) = expiry.parse::<i64>() else { return false };
        let now = now_secs();
        if expires <= now || expires > now + CAST_TTL_SECS {
            return false;
        }
        decode_hex(signature).is_some_and(|signature| {
            hmac::verify(&self.0.cast_key, format!("{expires}:{path}").as_bytes(), &signature).is_ok()
        })
    }
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).expect("read operating-system randomness");
    bytes
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_hex(value: &str) -> Option<[u8; 32]> {
    let bytes = value.as_bytes();
    if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut output = [0; 32];
    for (out, pair) in output.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
        *out = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(output)
}

fn token_hash(token: &str) -> [u8; 32] {
    digest::digest(&digest::SHA256, token.as_bytes()).as_ref().try_into().unwrap()
}

struct Admin {
    username: String,
    salt: Vec<u8>,
    hash: Vec<u8>,
}

fn admin(app: &AppState) -> ApiResult<Option<Admin>> {
    let conn = app.db.lock().unwrap();
    Ok(conn.query_row(
        "SELECT username, password_salt, password_hash FROM auth_admin WHERE id = 1",
        [],
        |row| Ok(Admin { username: row.get(0)?, salt: row.get(1)?, hash: row.get(2)? }),
    ).optional()?)
}

fn header_equals(headers: &HeaderMap, name: &'static str, expected: &str) -> bool {
    headers.get(name).is_some_and(|value| value == expected)
}

fn unauthorized() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "Authentication required")
}

fn csrf_error() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "Cross-site request or missing X-Hitori-CSRF header")
}

#[derive(Clone)]
pub(crate) struct SessionImage;

pub(crate) async fn guard(Extension(auth): Extension<Auth>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if !(path == "/api" || path.starts_with("/api/") || path.starts_with("/artwork/") || path.starts_with("/uploads/")) {
        return next.run(req).await;
    }

    // The browser extension is cross-site and cannot send the SameSite=Lax session cookie.
    // Only the two cookie-write endpoints, and only when the pairing-token header is present,
    // bypass session/CSRF; the request handler still validates the pairing token.
    let pairing_cookie_write = matches!(*req.method(), Method::PUT | Method::DELETE)
        && matches!(
            path,
            "/api/downloads/cookies" | "/api/downloads/spotify-cookies"
        )
        && req.headers().contains_key("x-hitori-cookie-token");
    if pairing_cookie_write {
        let mut response = next.run(req).await;
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
        return response;
    }

    if auth.accepts_cast(&req) {
        let mut response = if req.method() == Method::OPTIONS {
            StatusCode::NO_CONTENT.into_response()
        } else {
            next.run(req).await
        };
        let headers = response.headers_mut();
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
        headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, HEAD, OPTIONS"));
        headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("Range"));
        headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static("Accept-Ranges, Content-Range"));
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
        return response;
    }

    let read = matches!(*req.method(), Method::GET | Method::HEAD);
    let public = (read && path == "/api/auth/status")
        || (req.method() == Method::POST && matches!(path, "/api/auth/setup" | "/api/auth/login"));
    let cross_site = header_equals(req.headers(), "sec-fetch-site", "cross-site");
    if public {
        if cross_site && !read {
            return csrf_error().into_response();
        }
    } else {
        let Some((_, cookie)) = auth.session(req.headers()) else {
            return unauthorized().into_response();
        };
        // The custom header requires same-origin script access. API routes do not allow CORS.
        if cookie && !read && (cross_site || !header_equals(req.headers(), "x-hitori-csrf", "1")) {
            return csrf_error().into_response();
        }
    }

    let session_image = read && !cross_site && path.strip_prefix("/artwork/")
        .or_else(|| path.strip_prefix("/uploads/"))
        .is_some_and(|name| !name.is_empty() && !name.contains('/'))
        && !req.uri().query().is_some_and(|query| {
            query.split('&').any(|field| field.starts_with("castToken="))
        });
    if session_image {
        req.extensions_mut().insert(SessionImage);
    }
    let mut response = next.run(req).await;
    if !(session_image
        && matches!(response.status(), StatusCode::OK | StatusCode::NOT_MODIFIED)
        && response.headers().contains_key(header::ETAG))
    {
        response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    }
    response
}

pub(crate) async fn status(Extension(auth): Extension<Auth>, headers: HeaderMap) -> ApiResult<impl IntoResponse> {
    Ok(Json(json!({
        "needsSetup": admin(&auth.0.app)?.is_none(),
        "authenticated": auth.session(&headers).is_some(),
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Setup {
    setup_code: String,
    username: String,
    password: String,
}

pub(crate) async fn setup(
    Extension(auth): Extension<Auth>,
    headers: HeaderMap,
    Json(body): Json<Setup>,
) -> ApiResult<Response> {
    if admin(&auth.0.app)?.is_some() {
        return Err(ApiError::conflict("Administrator already configured"));
    }
    auth.limit(true)?;
    if !bool::from(token_hash(&body.setup_code).ct_eq(&auth.0.setup_code_hash)) {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "Invalid setup code"));
    }
    let username = body.username.trim().to_owned();
    if username.is_empty() || username.len() > 128 || username.chars().any(char::is_control) {
        return Err(ApiError::bad_request("Username must be 1 to 128 bytes without control characters"));
    }
    if body.password.chars().count() < 12 || body.password.len() > 1024 {
        return Err(ApiError::bad_request("Password must have at least 12 characters and at most 1024 bytes"));
    }
    let (salt, hash) = tokio::task::spawn_blocking(move || {
        let salt = random_bytes::<32>();
        let mut hash = [0; 32];
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, HASH_ROUNDS, &salt, body.password.as_bytes(), &mut hash);
        (salt, hash)
    }).await.map_err(|_| ApiError::internal("Password hashing failed"))?;
    let inserted = auth.0.app.db.lock().unwrap().execute(
        "INSERT INTO auth_admin (id, username, password_salt, password_hash) VALUES (1, ?1, ?2, ?3)
         ON CONFLICT (id) DO NOTHING",
        params![username, &salt[..], &hash[..]],
    )?;
    if inserted == 0 {
        return Err(ApiError::conflict("Administrator already configured"));
    }
    let mut response = auth.issue_session(&headers);
    *response.status_mut() = StatusCode::CREATED;
    Ok(response)
}

#[derive(Deserialize)]
pub(crate) struct Login {
    username: String,
    password: String,
}

pub(crate) async fn login(
    Extension(auth): Extension<Auth>,
    headers: HeaderMap,
    Json(body): Json<Login>,
) -> ApiResult<Response> {
    auth.limit(false)?;
    let invalid = || ApiError::new(StatusCode::UNAUTHORIZED, "Invalid username or password");
    let existing = admin(&auth.0.app)?.ok_or_else(invalid)?;
    if body.password.len() > 1024 {
        return Err(invalid());
    }
    let valid = tokio::task::spawn_blocking(move || {
        let accepted = pbkdf2::verify(
            pbkdf2::PBKDF2_HMAC_SHA256, HASH_ROUNDS, &existing.salt, body.password.as_bytes(), &existing.hash,
        ).is_ok();
        accepted && existing.username == body.username.trim()
    }).await.map_err(|_| ApiError::internal("Password verification failed"))?;
    if !valid {
        return Err(invalid());
    }
    Ok(auth.issue_session(&headers))
}

pub(crate) async fn logout(Extension(auth): Extension<Auth>, headers: HeaderMap) -> ApiResult<Response> {
    let (key, cookie) = auth.session(&headers).ok_or_else(unauthorized)?;
    auth.0.sessions.lock().unwrap().remove(&key);
    let mut response = Json(json!({ "authenticated": false })).into_response();
    if cookie {
        auth.set_cookie(&mut response, &headers, "", 0);
    }
    Ok(response)
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, db};

    #[test]
    fn sessions_expire_and_cast_tokens_are_scoped() {
        let data = tempfile::tempdir().unwrap();
        let mut cfg = Config::for_paths(data.path().into(), data.path().into());
        cfg.auth_setup_code = Some("test-setup-code".into());
        let app = AppState::new(Arc::new(Mutex::new(db::open_memory().unwrap())), cfg);
        let auth = Auth::new(app);

        let token = encode_hex(&random_bytes::<32>());
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
        auth.0.sessions.lock().unwrap().insert(token_hash(&token), Instant::now());
        assert!(auth.session(&headers).is_none());

        let request = |method, path, token: &str| {
            Request::builder().method(method).uri(format!("{path}?castToken={token}"))
                .body(axum::body::Body::empty()).unwrap()
        };
        let path = "/api/tracks/42/stream";
        let token = auth.cast_token(path);
        assert!(auth.accepts_cast(&request(Method::GET, path, &token)));
        assert!(auth.accepts_cast(&request(Method::HEAD, path, &token)));
        assert!(!auth.accepts_cast(&request(Method::POST, path, &token)));
        assert!(!auth.accepts_cast(&request(Method::GET, "/api/tracks/43/stream", &token)));
        assert!(!auth.accepts_cast(&request(Method::GET, "/api/tracks/42", &token)));
        assert!(!auth.accepts_cast(&request(Method::GET, path, &format!("{token}0"))));

        let expired = now_secs() - 1;
        let signature = hmac::sign(&auth.0.cast_key, format!("{expired}:{path}").as_bytes());
        let expired_token = format!("{expired}.{}", encode_hex(signature.as_ref()));
        assert!(!auth.accepts_cast(&request(Method::GET, path, &expired_token)));
    }
}

