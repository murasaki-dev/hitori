use crate::{
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{extract::State, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, process::Stdio, time::Duration};
use tokio::io::AsyncWriteExt;

const MAX_TEXT_BYTES: usize = 100_000;
const UNAVAILABLE: &str =
    "Romaji conversion is unavailable on this server (pykakasi not installed).";

/// Minimal pykakasi bridge: read lines on stdin, write spaced Hepburn romaji on stdout.
const PYKAKASI_PROGRAM: &str = r#"import re
import sys
import pykakasi
k = pykakasi.kakasi()
data = sys.stdin.read()
out = []
for line in data.splitlines():
    parts = [item["hepburn"] for item in k.convert(line) if item["hepburn"].strip()]
    text = " ".join(parts)
    text = re.sub(r"\s+([!?.,;:)\]])", r"\1", text)
    text = re.sub(r"\(\s+", "(", text)
    text = re.sub(r"\s{2,}", " ", text).strip()
    out.append(text)
sys.stdout.write("\n".join(out))
"#;

#[derive(Deserialize)]
pub struct RomajiRequest {
    pub text: String,
}

/// Validate the request without spawning a process.
fn validate(text: &str) -> ApiResult<Option<String>> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(ApiError::bad_request(format!(
            "Text is too long ({} bytes, max {MAX_TEXT_BYTES})",
            text.len()
        )));
    }
    if text.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(text.to_string()))
}

async fn convert_text(app: &AppState, text: &str) -> ApiResult<String> {
    let mut child = tokio::process::Command::new(&app.cfg.romaji_python)
        .arg("-c")
        .arg(PYKAKASI_PROGRAM)
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            tracing::warn!(
                "romaji conversion failed to start {}: {e}",
                app.cfg.romaji_python
            );
            ApiError::unavailable(UNAVAILABLE)
        })?;

    let Some(mut stdin) = child.stdin.take() else {
        return Err(ApiError::unavailable(UNAVAILABLE));
    };
    let input = text.to_string();
    let writer = tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let _ = stdin.write_all(input.as_bytes()).await;
        let _ = stdin.shutdown().await;
    });

    let result = tokio::time::timeout(Duration::from_secs(15), child.wait_with_output()).await;
    let _ = writer.await;
    let output = match result {
        Ok(Ok(output)) => output,
        Ok(Err(e)) => {
            tracing::warn!("romaji conversion process error: {e}");
            return Err(ApiError::unavailable(UNAVAILABLE));
        }
        Err(_) => {
            return Err(ApiError::unavailable("Romaji conversion timed out."));
        }
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail: String = stderr.chars().take(200).collect();
        tracing::warn!(
            "romaji conversion failed ({}): {detail}",
            output.status
        );
        return Err(ApiError::unavailable(UNAVAILABLE));
    }

    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub async fn convert_handler(
    State(app): State<AppState>,
    Json(req): Json<RomajiRequest>,
) -> ApiResult<Json<Value>> {
    let Some(text) = validate(&req.text)? else {
        return Ok(Json(json!({ "text": "" })));
    };
    let text = convert_text(&app, &text).await?;
    Ok(Json(json!({ "text": text })))
}

// ───────────────────────────── lyrics translation ─────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateRequest {
    pub text: String,
    pub track_id: Option<i64>,
    pub target_lang: Option<String>,
}

fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(text.as_bytes());
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn split_chunks_by_lines(text: &str, max_bytes: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for line in text.split('\n') {
        if !current.is_empty() && current.len() + 1 + line.len() > max_bytes {
            chunks.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str(line);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

async fn translate_chunk(
    http: &reqwest::Client,
    chunk: &str,
    target_lang: &str,
) -> ApiResult<(String, Option<String>)> {
    let resp = http
        .post("https://translate.googleapis.com/translate_a/single")
        .query(&[
            ("client", "gtx"),
            ("sl", "auto"),
            ("tl", target_lang),
            ("dt", "t"),
        ])
        .form(&[("q", chunk)])
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| {
            tracing::warn!("lyrics translation request failed: {e}");
            ApiError::unavailable("Lyrics translation service is unreachable")
        })?;
    if !resp.status().is_success() {
        return Err(ApiError::unavailable(format!(
            "Lyrics translation failed (HTTP {})",
            resp.status().as_u16()
        )));
    }
    let val: Value = resp
        .json()
        .await
        .map_err(|_| ApiError::unavailable("Lyrics translation returned invalid JSON"))?;
    let segments = val
        .get(0)
        .and_then(Value::as_array)
        .ok_or_else(|| ApiError::unavailable("Unexpected lyrics translation response"))?;
    let mut out = String::new();
    for seg in segments {
        if let Some(piece) = seg.get(0).and_then(Value::as_str) {
            out.push_str(piece);
        }
    }
    let detected = val.get(2).and_then(Value::as_str).map(str::to_string);
    Ok((out, detected))
}

pub async fn translate_handler(
    State(app): State<AppState>,
    Json(req): Json<TranslateRequest>,
) -> ApiResult<Json<Value>> {
    let Some(text) = validate(&req.text)? else {
        return Ok(Json(json!({ "text": "", "cached": false })));
    };
    let target_lang = req
        .target_lang
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 10 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or("en")
        .to_ascii_lowercase();

    let source_hash = sha256_hex(&text);
    if let Some(track_id) = req.track_id {
        let cached: Option<String> = {
            let conn = app.db.lock().unwrap();
            use rusqlite::OptionalExtension;
            conn.query_row(
                "SELECT text FROM lyrics_translations WHERE track_id = ?1 AND source_hash = ?2 AND target_lang = ?3",
                rusqlite::params![track_id, &source_hash, &target_lang],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
        };
        if let Some(translated) = cached {
            return Ok(Json(json!({ "text": translated, "cached": true })));
        }
    }

    let chunks = split_chunks_by_lines(&text, 2800);
    let mut parts = Vec::with_capacity(chunks.len());
    let mut detected_lang: Option<String> = None;
    for chunk in chunks {
        let (piece, detected) = translate_chunk(&app.http, &chunk, &target_lang).await?;
        if detected_lang.is_none() {
            detected_lang = detected;
        }
        parts.push(piece);
    }
    let translated = parts.join("\n");

    if let Some(track_id) = req.track_id {
        let conn = app.db.lock().unwrap();
        if crate::models::track_exists(&conn, track_id).unwrap_or(false) {
            let _ = conn.execute(
                "INSERT INTO lyrics_translations(track_id, source_hash, target_lang, text, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(track_id, source_hash, target_lang)
                 DO UPDATE SET text = excluded.text, created_at = excluded.created_at",
                rusqlite::params![track_id, &source_hash, &target_lang, &translated, crate::db::now_secs()],
            );
        }
    }

    Ok(Json(json!({
        "text": translated,
        "detectedLang": detected_lang,
        "cached": false
    })))
}

// ───────────────────────────── romaji search indexing ─────────────────────────────

pub fn contains_japanese(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c as u32,
            0x3040..=0x309F | 0x30A0..=0x30FF | 0x4E00..=0x9FFF | 0xFF65..=0xFF9F
        )
    })
}

fn katakana_to_hiragana(c: char) -> char {
    match c as u32 {
        0x30A1..=0x30F6 => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    }
}

fn kana_single(c: char) -> Option<&'static str> {
    Some(match c {
        'あ' | 'ぁ' => "a",
        'い' | 'ぃ' => "i",
        'う' | 'ぅ' => "u",
        'え' | 'ぇ' => "e",
        'お' | 'ぉ' => "o",
        'か' | 'ゕ' => "ka",
        'き' => "ki",
        'く' => "ku",
        'け' | 'ゖ' => "ke",
        'こ' => "ko",
        'さ' => "sa",
        'し' => "shi",
        'す' => "su",
        'せ' => "se",
        'そ' => "so",
        'た' => "ta",
        'ち' => "chi",
        'つ' => "tsu",
        'て' => "te",
        'と' => "to",
        'な' => "na",
        'に' => "ni",
        'ぬ' => "nu",
        'ね' => "ne",
        'の' => "no",
        'は' => "ha",
        'ひ' => "hi",
        'ふ' => "fu",
        'へ' => "he",
        'ほ' => "ho",
        'ま' => "ma",
        'み' => "mi",
        'む' => "mu",
        'め' => "me",
        'も' => "mo",
        'や' | 'ゃ' => "ya",
        'ゆ' | 'ゅ' => "yu",
        'よ' | 'ょ' => "yo",
        'ら' => "ra",
        'り' => "ri",
        'る' => "ru",
        'れ' => "re",
        'ろ' => "ro",
        'わ' | 'ゎ' => "wa",
        'ゐ' => "wi",
        'ゑ' => "we",
        'を' => "o",
        'ん' => "n",
        'が' => "ga",
        'ぎ' => "gi",
        'ぐ' => "gu",
        'げ' => "ge",
        'ご' => "go",
        'ざ' => "za",
        'じ' => "ji",
        'ず' => "zu",
        'ぜ' => "ze",
        'ぞ' => "zo",
        'だ' => "da",
        'ぢ' => "ji",
        'づ' => "zu",
        'で' => "de",
        'ど' => "do",
        'ば' => "ba",
        'び' => "bi",
        'ぶ' => "bu",
        'べ' => "be",
        'ぼ' => "bo",
        'ぱ' => "pa",
        'ぴ' => "pi",
        'ぷ' => "pu",
        'ぺ' => "pe",
        'ぽ' => "po",
        'ゔ' => "vu",
        _ => return None,
    })
}

fn kana_digraph(base: char, next: Option<char>) -> Option<(&'static str, usize)> {
    let next = next.map(katakana_to_hiragana);
    let base = katakana_to_hiragana(base);
    Some(match (base, next) {
        ('き', Some('ゃ')) => ("kya", 2),
        ('き', Some('ゅ')) => ("kyu", 2),
        ('き', Some('ょ')) => ("kyo", 2),
        ('し', Some('ゃ')) => ("sha", 2),
        ('し', Some('ゅ')) => ("shu", 2),
        ('し', Some('ょ')) => ("sho", 2),
        ('ち', Some('ゃ')) => ("cha", 2),
        ('ち', Some('ゅ')) => ("chu", 2),
        ('ち', Some('ょ')) => ("cho", 2),
        ('に', Some('ゃ')) => ("nya", 2),
        ('に', Some('ゅ')) => ("nyu", 2),
        ('に', Some('ょ')) => ("nyo", 2),
        ('ひ', Some('ゃ')) => ("hya", 2),
        ('ひ', Some('ゅ')) => ("hyu", 2),
        ('ひ', Some('ょ')) => ("hyo", 2),
        ('み', Some('ゃ')) => ("mya", 2),
        ('み', Some('ゅ')) => ("myu", 2),
        ('み', Some('ょ')) => ("myo", 2),
        ('り', Some('ゃ')) => ("rya", 2),
        ('り', Some('ゅ')) => ("ryu", 2),
        ('り', Some('ょ')) => ("ryo", 2),
        ('ぎ', Some('ゃ')) => ("gya", 2),
        ('ぎ', Some('ゅ')) => ("gyu", 2),
        ('ぎ', Some('ょ')) => ("gyo", 2),
        ('じ', Some('ゃ')) => ("ja", 2),
        ('じ', Some('ゅ')) => ("ju", 2),
        ('じ', Some('ょ')) => ("jo", 2),
        ('ぢ', Some('ゃ')) => ("ja", 2),
        ('ぢ', Some('ゅ')) => ("ju", 2),
        ('ぢ', Some('ょ')) => ("jo", 2),
        ('び', Some('ゃ')) => ("bya", 2),
        ('び', Some('ゅ')) => ("byu", 2),
        ('び', Some('ょ')) => ("byo", 2),
        ('ぴ', Some('ゃ')) => ("pya", 2),
        ('ぴ', Some('ゅ')) => ("pyu", 2),
        ('ぴ', Some('ょ')) => ("pyo", 2),
        ('ふ', Some('ぁ')) => ("fa", 2),
        ('ふ', Some('ぃ')) => ("fi", 2),
        ('ふ', Some('ぇ')) => ("fe", 2),
        ('ふ', Some('ぉ')) => ("fo", 2),
        ('て', Some('ぃ')) => ("ti", 2),
        ('で', Some('ぃ')) => ("di", 2),
        _ => return None,
    })
}

/// Pure-Rust kana → Hepburn-ish romaji. Kanji and other non-kana characters are skipped.
pub fn kana_to_romaji(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    let mut double_next = false;
    while i < chars.len() {
        let c = chars[i];
        if c == 'っ' || c == 'ッ' {
            double_next = true;
            i += 1;
            continue;
        }
        if c == 'ー' || c == 'ｰ' {
            if let Some(last) = out.chars().last() {
                if matches!(last, 'a' | 'i' | 'u' | 'e' | 'o') {
                    out.push(last);
                }
            }
            i += 1;
            continue;
        }
        if let Some((romaji, used)) = kana_digraph(c, chars.get(i + 1).copied()) {
            let piece = romaji.to_string();
            if double_next {
                if piece.starts_with("ch") {
                    out.push('t');
                } else if let Some(first) = piece.chars().next() {
                    if !matches!(first, 'a' | 'i' | 'u' | 'e' | 'o') {
                        out.push(first);
                    }
                }
                double_next = false;
            }
            out.push_str(&piece);
            i += used;
            continue;
        }
        let hira = katakana_to_hiragana(c);
        if let Some(romaji) = kana_single(hira) {
            let piece = romaji.to_string();
            if double_next {
                if piece.starts_with("ch") {
                    out.push('t');
                } else if let Some(first) = piece.chars().next() {
                    if !matches!(first, 'a' | 'i' | 'u' | 'e' | 'o') {
                        out.push(first);
                    }
                }
                double_next = false;
            }
            out.push_str(&piece);
        } else if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if c.is_whitespace() {
            out.push(' ');
        }
        i += 1;
    }
    out
}

fn normalize_index(s: &str) -> String {
    s.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

const PYKAKASI_BATCH_SCRIPT: &str = r#"import json, re, sys
try:
    import pykakasi
except Exception:
    sys.exit(2)
try:
    data = json.load(sys.stdin)
except Exception:
    data = []
k = pykakasi.kakasi()
out = []
for item in data:
    tid = item[0]
    text = item[1] or ""
    conv = k.convert(text)
    hep = [x.get("hepburn", "") for x in conv if x.get("hepburn", "").strip()]
    kun = [x.get("kunrei", "") for x in conv if x.get("kunrei", "").strip()]
    spaced = " ".join(hep).strip().lower()
    collapsed = re.sub(r"[\s\W_]+", "", " ".join(hep)).lower()
    kunrei = re.sub(r"[\s\W_]+", "", " ".join(kun)).lower()
    out.append([tid, (spaced + " " + collapsed + " " + kunrei).strip()])
json.dump(out, sys.stdout)
"#;

async fn run_pykakasi_batch(
    python_bin: &str,
    chunk: &[(i64, String)],
) -> Result<Vec<(i64, String)>, String> {
    let mut child = tokio::process::Command::new(python_bin)
        .arg("-c")
        .arg(PYKAKASI_BATCH_SCRIPT)
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Failed to start {python_bin}: {e}"))?;

    let input = serde_json::to_vec(chunk).map_err(|e| format!("Serialize romaji input: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        tokio::spawn(async move {
            let _ = stdin.write_all(&input).await;
            let _ = stdin.shutdown().await;
        });
    }
    let output = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
        .await
        .map_err(|_| "pykakasi batch timed out".to_string())?
        .map_err(|e| format!("pykakasi batch process error: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail: String = stderr.trim().chars().take(200).collect();
        return Err(format!("pykakasi unavailable ({detail})"));
    }
    serde_json::from_slice::<Vec<(i64, String)>>(&output.stdout)
        .map_err(|e| format!("Invalid pykakasi batch output: {e}"))
}

/// Build lowercase romaji search text for Japanese tracks, falling back to pure-Rust kana
/// conversion whenever python/pykakasi is missing or fails.
pub async fn batch_build_search_romaji(
    python_bin: &str,
    inputs: &[(i64, String)],
) -> HashMap<i64, String> {
    let mut result: HashMap<i64, String> = HashMap::new();
    let japanese: Vec<(i64, String)> = inputs
        .iter()
        .filter(|(_, text)| contains_japanese(text))
        .cloned()
        .collect();
    if japanese.is_empty() {
        return result;
    }
    for (id, text) in &japanese {
        result.insert(*id, normalize_index(&kana_to_romaji(text)));
    }
    for chunk in japanese.chunks(500) {
        match run_pykakasi_batch(python_bin, chunk).await {
            Ok(items) => {
                for (id, text) in items {
                    let extra = normalize_index(&text);
                    if extra.is_empty() {
                        continue;
                    }
                    let entry = result.entry(id).or_default();
                    if !entry.is_empty() {
                        entry.push(' ');
                    }
                    entry.push_str(&extra);
                }
            }
            Err(e) => {
                tracing::debug!("romaji batch fallback to pure Rust: {e}");
                break;
            }
        }
    }
    result
}

/// Index any tracks whose `search_romaji` has not been populated yet. Never blocks scans and
/// never fails startup when python/pykakasi is unavailable.
pub async fn backfill_search_romaji(app: AppState) {
    loop {
        let batch: Vec<(i64, String)> = {
            let conn = app.db.lock().unwrap();
            let mut stmt = match conn.prepare(
                "SELECT id, title, artist, album_artist, album, COALESCE(lyrics_plain, lyrics_synced, '')
                 FROM tracks WHERE search_romaji = '' LIMIT 500",
            ) {
                Ok(stmt) => stmt,
                Err(e) => {
                    tracing::warn!("romaji backfill query failed: {e}");
                    break;
                }
            };
            match stmt
                .query_map([], |r| {
                    let id: i64 = r.get(0)?;
                    let text = format!(
                        "{} {} {} {} {}",
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?
                    );
                    Ok((id, text))
                })
                .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
            {
                Ok(rows) => rows,
                Err(e) => {
                    tracing::warn!("romaji backfill read failed: {e}");
                    break;
                }
            }
        };
        if batch.is_empty() {
            break;
        }

        let computed = batch_build_search_romaji(&app.cfg.romaji_python, &batch).await;
        let updates: Vec<(i64, String)> = batch
            .iter()
            .map(|(id, text)| {
                let value = if contains_japanese(text) {
                    computed
                        .get(id)
                        .cloned()
                        .map(|v| normalize_index(&v))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                (*id, if value.is_empty() { " ".to_string() } else { value })
            })
            .collect();

        let write = {
            let conn = app.db.lock().unwrap();
            conn.unchecked_transaction().and_then(|tx| {
                for (id, value) in &updates {
                    tx.execute(
                        "UPDATE tracks SET search_romaji = ?1 WHERE id = ?2",
                        rusqlite::params![value, id],
                    )?;
                }
                tx.commit()
            })
        };
        if let Err(e) = write {
            tracing::warn!("romaji backfill update failed: {e}");
            break;
        }
        if batch.len() < 500 {
            break;
        }
    }
}

/// Recompute the romaji index for one track after metadata or lyrics edits.
pub async fn refresh_track_romaji(app: &AppState, track_id: i64) {
    let text = {
        let conn = app.db.lock().unwrap();
        match conn.query_row(
            "SELECT title || ' ' || artist || ' ' || album_artist || ' ' || album || ' ' ||
                    COALESCE(lyrics_plain, lyrics_synced, '')
             FROM tracks WHERE id = ?1",
            rusqlite::params![track_id],
            |r| r.get::<_, String>(0),
        ) {
            Ok(text) => Some(text),
            Err(_) => None,
        }
    };
    let Some(text) = text else { return };

    let value = if contains_japanese(&text) {
        let mut map = batch_build_search_romaji(&app.cfg.romaji_python, &[(track_id, text.clone())]).await;
        map.remove(&track_id).unwrap_or_else(|| kana_to_romaji(&text))
    } else {
        String::new()
    };
    let value = {
        let normalized = normalize_index(&value);
        if normalized.is_empty() {
            " ".to_string()
        } else {
            normalized
        }
    };
    let conn = app.db.lock().unwrap();
    let _ = conn.execute(
        "UPDATE tracks SET search_romaji = ?1 WHERE id = ?2",
        rusqlite::params![value, track_id],
    );
}

#[cfg(test)]
mod tests {
    use super::{validate, MAX_TEXT_BYTES};

    #[test]
    fn rejects_oversized_input() {
        let too_long = "a".repeat(MAX_TEXT_BYTES + 1);
        assert!(validate(&too_long).is_err());
        let at_limit = "a".repeat(MAX_TEXT_BYTES);
        assert!(validate(&at_limit).is_ok());
    }

    #[test]
    fn empty_and_whitespace_are_noops() {
        assert!(validate(" \n\t ").unwrap().is_none());
        assert_eq!(validate("hello").unwrap().as_deref(), Some("hello"));
    }
}
