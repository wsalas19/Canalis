//! Streaming chat against an OpenAI-compatible endpoint.
//!
//! The API key lives in Windows Credential Manager (never in `settings.json`),
//! and the reply is delivered to the frontend as coalesced `chat-chunk` events
//! so the webview is not woken once per token.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

const KEYRING_SERVICE: &str = "Canalis AI";
const KEYRING_USER: &str = "api-key";
const SESSION_FILE: &str = "chat_sessions.json";
const COMPLETIONS_PATH: &str = "/chat/completions";

/// Deltas are buffered and flushed at most this often…
const FLUSH_MS: u64 = 50;
/// …or as soon as this many characters have piled up.
const FLUSH_CHARS: usize = 200;
/// Give up when the stream sends nothing for this long.
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Cap on the raw body kept for the non-streaming fallback parse.
const RAW_LIMIT: usize = 256 * 1024;

const TITLE_CHARS: usize = 60;
const SNIPPET_CHARS: usize = 160;

/// Serialises the read-modify-write cycles on `chat_sessions.json`, so two
/// requests finishing at the same time cannot drop each other's sessions.
static STORE_LOCK: Mutex<()> = Mutex::new(());

// ---------------------------------------------------------------- keyring

fn entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).map_err(|_| "Windows Credential Manager is unavailable.".to_string())
}

fn stored_key() -> Option<String> {
    entry().ok()?.get_password().ok()
}

#[tauri::command]
pub fn ai_key_status() -> bool {
    stored_key().is_some()
}

#[tauri::command]
pub fn ai_set_key(key: String) -> Result<(), String> {
    let key = key.trim().to_string();
    if key.is_empty() {
        return Err("Enter an API key.".to_string());
    }
    entry()?
        .set_password(&key)
        .map_err(|_| "Couldn't save the key to Windows Credential Manager.".to_string())
}

#[tauri::command]
pub fn ai_clear_key() -> Result<(), String> {
    let entry = entry()?;
    // Deleting a credential that is not there returns an error; treat "not
    // stored" as success so the button is idempotent.
    if entry.get_password().is_err() {
        return Ok(());
    }
    entry
        .delete_credential()
        .map_err(|_| "Couldn't remove the key from Windows Credential Manager.".to_string())
}

// ------------------------------------------------------------------ types

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub id: String,
    pub title: String,
    pub updated_at: i64,
    pub last_message: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRequest {
    pub session_id: String,
    pub model: String,
    pub base_url: String,
    pub messages: Vec<ChatMessage>,
}

/// On-disk shape of one session. Deliberately snake_case: it is the file
/// contract (`{ id, title, updated_at, messages }`), not the wire format.
#[derive(Clone, Default, Serialize, Deserialize)]
struct StoredSession {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    updated_at: i64,
    #[serde(default)]
    messages: Vec<ChatMessage>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Store {
    #[serde(default)]
    sessions: Vec<StoredSession>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChunkEvent {
    session_id: String,
    delta: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DoneEvent {
    session_id: String,
    /// The assistant turn that was just persisted.
    message: ChatMessage,
    /// Same text, for callers that only want the string.
    text: String,
    model: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorEvent {
    session_id: String,
    message: String,
}

// --------------------------------------------------------------- sessions

fn store_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok().map(|p| p.join(SESSION_FILE))
}

// A missing, unreadable or corrupt file is an empty store, never a panic.
fn read_store(path: Option<&Path>) -> Store {
    path.and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_store(path: Option<&Path>, store: &Store) {
    let Some(path) = path else {
        crate::diagnostics::log("chat: no config directory, sessions not saved");
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match serde_json::to_string(store) {
        Ok(json) => {
            if std::fs::write(path, json).is_err() {
                crate::diagnostics::log("chat: couldn't write chat_sessions.json");
            }
        }
        Err(_) => crate::diagnostics::log("chat: couldn't serialize chat_sessions.json"),
    }
}

/// One-line snippet: whitespace collapsed, `max` characters at most (plus the
/// ellipsis). Lazy on purpose — it is also used on HTTP error bodies.
fn preview(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut last_was_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if out.is_empty() || last_was_space {
                continue;
            }
            last_was_space = true;
            if out.chars().count() >= max {
                out.push('…');
                return out;
            }
            out.push(' ');
            continue;
        }
        last_was_space = false;
        if out.chars().count() >= max {
            out.push('…');
            return out;
        }
        out.push(ch);
    }
    out.trim_end().to_string()
}

fn meta_for(session: &StoredSession) -> SessionMeta {
    let title = session
        .messages
        .iter()
        .find(|m| m.role == "user")
        .map(|m| preview(&m.content, TITLE_CHARS))
        .filter(|t| !t.is_empty())
        .or_else(|| Some(session.title.clone()).filter(|t| !t.is_empty()))
        .unwrap_or_else(|| "New chat".to_string());
    let last_message = session
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant")
        .map(|m| preview(&m.content, SNIPPET_CHARS))
        .unwrap_or_default();
    SessionMeta {
        id: session.id.clone(),
        title,
        updated_at: session.updated_at,
        last_message,
    }
}

#[tauri::command]
pub fn chat_sessions(app: AppHandle) -> Result<Vec<SessionMeta>, String> {
    let _store = STORE_LOCK.lock().ok();
    let path = store_path(&app);
    let store = read_store(path.as_deref());
    let mut metas: Vec<SessionMeta> = store.sessions.iter().map(meta_for).collect();
    metas.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(metas)
}

#[tauri::command]
pub fn chat_session(app: AppHandle, id: String) -> Result<Vec<ChatMessage>, String> {
    let _store = STORE_LOCK.lock().ok();
    let path = store_path(&app);
    let store = read_store(path.as_deref());
    Ok(store.sessions.iter().find(|s| s.id == id).map(|s| s.messages.clone()).unwrap_or_default())
}

#[tauri::command]
pub fn chat_delete_session(app: AppHandle, id: String) -> Result<(), String> {
    let _store = STORE_LOCK.lock().ok();
    let path = store_path(&app);
    let mut store = read_store(path.as_deref());
    let before = store.sessions.len();
    store.sessions.retain(|s| s.id != id);
    if store.sessions.len() != before {
        save_store(path.as_deref(), &store);
    }
    Ok(())
}

// The client sends the authoritative conversation with every request, so the
// stored message list is replaced with it before the model runs. That keeps the
// user's turn even when the reply fails or is cancelled.
fn persist_user_turn(app: &AppHandle, request: &ChatRequest) {
    let _store = STORE_LOCK.lock().ok();
    let path = store_path(app);
    let mut store = read_store(path.as_deref());
    let now = crate::utils::get_now_ms();
    let title = request
        .messages
        .iter()
        .find(|m| m.role == "user")
        .map(|m| preview(&m.content, TITLE_CHARS))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "New chat".to_string());
    match store.sessions.iter_mut().find(|s| s.id == request.session_id) {
        Some(session) => {
            session.messages = request.messages.clone();
            if title != "New chat" {
                session.title = title;
            }
            session.updated_at = now;
        }
        None => store.sessions.push(StoredSession {
            id: request.session_id.clone(),
            title,
            updated_at: now,
            messages: request.messages.clone(),
        }),
    }
    save_store(path.as_deref(), &store);
}

fn persist_assistant(app: &AppHandle, session_id: &str, message: ChatMessage) {
    let _store = STORE_LOCK.lock().ok();
    let path = store_path(app);
    let mut store = read_store(path.as_deref());
    let now = crate::utils::get_now_ms();
    if let Some(session) = store.sessions.iter_mut().find(|s| s.id == session_id) {
        session.messages.push(message);
        session.updated_at = now;
    } else {
        store.sessions.push(StoredSession {
            id: session_id.to_string(),
            title: "New chat".to_string(),
            updated_at: now,
            messages: vec![message],
        });
    }
    save_store(path.as_deref(), &store);
}

// ------------------------------------------------------------- streaming

type ChatTasks = Mutex<HashMap<String, (u64, tauri::async_runtime::JoinHandle<()>)>>;

static TASKS: std::sync::LazyLock<ChatTasks> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
/// Distinguishes successive requests on the same session, so a task that
/// finishes late cannot unregister the request that replaced it.
static NEXT_TASK_ID: AtomicU64 = AtomicU64::new(1);

fn emit_chunk(app: &AppHandle, session_id: &str, delta: &str) {
    if delta.is_empty() {
        return;
    }
    let _ = app.emit(
        "chat-chunk",
        ChunkEvent { session_id: session_id.to_string(), delta: delta.to_string() },
    );
}

fn emit_error(app: &AppHandle, session_id: &str, message: &str) {
    let _ = app.emit(
        "chat-error",
        ErrorEvent { session_id: session_id.to_string(), message: message.to_string() },
    );
}

fn flush(app: &AppHandle, session_id: &str, pending: &mut String) {
    if pending.is_empty() {
        return;
    }
    emit_chunk(app, session_id, pending);
    pending.clear();
}

fn endpoint_for(raw: &str) -> Result<String, String> {
    let mut base = raw.trim().to_string();
    if base.is_empty() {
        return Err("Set the API base URL first.".to_string());
    }
    if !base.contains("://") {
        base = format!("https://{base}");
    }
    let lower = base.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("The API base URL must start with http:// or https://.".to_string());
    }
    let trimmed = base.trim_end_matches('/');
    if trimmed.ends_with(COMPLETIONS_PATH) {
        return Ok(trimmed.to_string());
    }
    Ok(format!("{trimmed}{COMPLETIONS_PATH}"))
}

/// The key must never reach the UI, even if an endpoint echoes the request back
/// inside its failure body.
fn scrub(text: &str, key: &str) -> String {
    if key.is_empty() {
        return text.to_string();
    }
    text.replace(key, "[redacted]")
}

fn request_error(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "The request timed out.".to_string()
    } else if error.is_connect() {
        "Couldn't connect to the API endpoint.".to_string()
    } else {
        format!("Request failed: {}", error)
    }
}

fn status_error(status: reqwest::StatusCode, body: &str) -> String {
    match status.as_u16() {
        401 | 403 => "The API key was rejected. Check it in AI settings.".to_string(),
        404 => "The endpoint answered 404. Check the base URL.".to_string(),
        429 => "The provider is rate limiting. Try again in a moment.".to_string(),
        code => {
            let detail = preview(body, 200);
            if detail.is_empty() {
                format!("The endpoint answered {code}.")
            } else {
                format!("The endpoint answered {code}: {detail}")
            }
        }
    }
}

enum Payload {
    Delta { text: String, model: Option<String> },
    Error(String),
    Ignore,
}

// Unknown fields are fine: everything is read from a generic Value, so a
// provider adding keys can never break the parse.
fn parse_payload(json: &str) -> Payload {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return Payload::Ignore;
    };
    if let Some(error) = value.get("error") {
        if !error.is_null() {
            let message = error
                .get("message")
                .and_then(|m| m.as_str())
                .or_else(|| error.as_str())
                .unwrap_or("The provider returned an error.");
            return Payload::Error(message.to_string());
        }
    }
    let model = value.get("model").and_then(|m| m.as_str()).map(str::to_string);
    let choice = value.get("choices").and_then(|c| c.as_array()).and_then(|a| a.first());
    let text = choice
        .and_then(|c| c.get("delta"))
        .and_then(|d| d.get("content"))
        .and_then(|t| t.as_str())
        .or_else(|| {
            choice
                .and_then(|c| c.get("message"))
                .and_then(|m| m.get("content"))
                .and_then(|t| t.as_str())
        });
    match text {
        Some(text) => Payload::Delta { text: text.to_string(), model },
        None => Payload::Delta { text: String::new(), model },
    }
}

struct Finished {
    content: String,
    model: String,
}

/// Every failure path is scrubbed before it leaves this module: the request
/// carries the key, so no error string may contain it.
async fn run_chat(app: &AppHandle, request: &ChatRequest) -> Result<Finished, String> {
    let key = stored_key().ok_or_else(|| "No API key is set. Add one in AI settings.".to_string())?;
    run_chat_with_key(app, request, &key).await.map_err(|e| scrub(&e, &key))
}

async fn run_chat_with_key(app: &AppHandle, request: &ChatRequest, key: &str) -> Result<Finished, String> {
    let endpoint = endpoint_for(&request.base_url)?;
    let model = request.model.trim().to_string();
    if model.is_empty() {
        return Err("Choose a model first.".to_string());
    }
    if request.messages.is_empty() {
        return Err("There is nothing to send.".to_string());
    }

    persist_user_turn(app, request);

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Couldn't start the HTTP client: {e}"))?;

    let body = serde_json::json!({
        "model": model,
        "stream": true,
        "messages": request.messages,
    })
    .to_string();

    let response = client
        .post(&endpoint)
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream")
        .body(body)
        .send()
        .await
        .map_err(|e| request_error(&e))?;

    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        return Err(status_error(status, &text));
    }

    let mut stream = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut raw: Vec<u8> = Vec::new();
    let mut pending = String::new();
    let mut content = String::new();
    let mut model_used = model.clone();
    let mut last_flush = Instant::now();
    let mut last_byte = Instant::now();
    let mut saw_done = false;

    loop {
        // The short timeout doubles as the coalescing tick: when no bytes
        // arrive, whatever is buffered still gets flushed.
        match tokio::time::timeout(Duration::from_millis(FLUSH_MS), stream.next()).await {
            Err(_) => {
                flush(app, &request.session_id, &mut pending);
                last_flush = Instant::now();
                if last_byte.elapsed() > IDLE_TIMEOUT {
                    return Err("The server stopped responding.".to_string());
                }
            }
            Ok(None) => break,
            Ok(Some(Err(e))) => return Err(format!("The connection dropped: {e}")),
            Ok(Some(Ok(bytes))) => {
                last_byte = Instant::now();
                if raw.len() < RAW_LIMIT {
                    raw.extend_from_slice(&bytes);
                }
                buffer.extend_from_slice(&bytes);
                while let Some(pos) = buffer.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = buffer.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&line);
                    let line = line.trim_end_matches(['\r', '\n']);
                    let Some(data) = line.strip_prefix("data:") else { continue };
                    let data = data.trim();
                    if data.is_empty() {
                        continue;
                    }
                    if data == "[DONE]" {
                        saw_done = true;
                        continue;
                    }
                    match parse_payload(data) {
                        Payload::Delta { text, model } => {
                            if let Some(model) = model {
                                model_used = model;
                            }
                            if text.is_empty() {
                                continue;
                            }
                            content.push_str(&text);
                            pending.push_str(&text);
                            if pending.chars().count() >= FLUSH_CHARS {
                                flush(app, &request.session_id, &mut pending);
                                last_flush = Instant::now();
                            }
                        }
                        Payload::Error(message) => return Err(message),
                        Payload::Ignore => {}
                    }
                }
                if !pending.is_empty() && last_flush.elapsed() >= Duration::from_millis(FLUSH_MS) {
                    flush(app, &request.session_id, &mut pending);
                    last_flush = Instant::now();
                }
            }
        }
    }
    // An event that ends the stream without a trailing newline would otherwise
    // be dropped with the last token of the reply.
    if !buffer.is_empty() {
        let tail = String::from_utf8_lossy(&buffer).trim().to_string();
        buffer.clear();
        if let Some(data) = tail.strip_prefix("data:") {
            let data = data.trim();
            if !data.is_empty() {
                if let Payload::Delta { text, .. } = parse_payload(data) {
                    content.push_str(&text);
                    pending.push_str(&text);
                }
            }
        }
    }
    flush(app, &request.session_id, &mut pending);

    // Some compatible servers ignore `stream: true` and answer with one JSON
    // document. Fall back to it rather than ending with an empty reply.
    if content.is_empty() {
        let fallback = String::from_utf8_lossy(&raw);
        let fallback = fallback.trim();
        if !fallback.is_empty() && !fallback.starts_with("data:") {
            match parse_payload(fallback) {
                Payload::Delta { text, model } => {
                    if let Some(model) = model {
                        model_used = model;
                    }
                    if !text.is_empty() {
                        content = text;
                        emit_chunk(app, &request.session_id, &content);
                    }
                }
                Payload::Error(message) => return Err(message),
                Payload::Ignore => {}
            }
        }
    }

    if content.is_empty() && !saw_done {
        return Err("The provider returned an empty reply.".to_string());
    }

    Ok(Finished { content, model: model_used })
}

#[tauri::command]
pub async fn chat_send(app: AppHandle, request: ChatRequest) -> Result<(), String> {
    let session_id = request.session_id.clone();
    let task_id = NEXT_TASK_ID.fetch_add(1, Ordering::Relaxed);

    // One live request per session: a second send replaces the first.
    let previous = TASKS.lock().ok().and_then(|mut tasks| tasks.remove(&session_id));
    if let Some((_, previous)) = previous {
        if !previous.inner().is_finished() {
            previous.abort();
        }
    }

    let task_app = app.clone();
    let task_session = session_id.clone();
    let handle = tauri::async_runtime::spawn(async move {
        match run_chat(&task_app, &request).await {
            Ok(finished) => {
                let message = ChatMessage { role: "assistant".to_string(), content: finished.content.clone() };
                persist_assistant(&task_app, &task_session, message.clone());
                let _ = task_app.emit(
                    "chat-done",
                    DoneEvent {
                        session_id: task_session.clone(),
                        message,
                        text: finished.content,
                        model: finished.model,
                    },
                );
            }
            // Cancellation aborts this task, so it never reaches here; the
            // `chat-error` for it is emitted by `chat_cancel`.
            Err(message) => emit_error(&task_app, &task_session, &message),
        }
        if let Ok(mut tasks) = TASKS.lock() {
            if tasks.get(&task_session).map(|(id, _)| *id) == Some(task_id) {
                tasks.remove(&task_session);
            }
        }
    });

    if let Ok(mut tasks) = TASKS.lock() {
        tasks.insert(session_id, (task_id, handle));
    }
    Ok(())
}

/// Aborts the request for `session_id` and emits `chat-error` with
/// `message == "cancelled"` so the UI treats it as a stop, not a failure.
/// Cancelling a finished or unknown session is a no-op.
#[tauri::command]
pub fn chat_cancel(app: AppHandle, session_id: String) {
    let handle = TASKS.lock().ok().and_then(|mut tasks| tasks.remove(&session_id));
    let Some((_, handle)) = handle else { return };
    if handle.inner().is_finished() {
        return;
    }
    handle.abort();
    emit_error(&app, &session_id, "cancelled");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_delta_and_ignores_unknown_fields() {
        let line = r#"{"id":"x","object":"chat.completion.chunk","created":1,"model":"gpt-x","system_fingerprint":"z","choices":[{"index":0,"logprobs":null,"finish_reason":null,"delta":{"role":"assistant","content":"Hel"}}]}"#;
        match parse_payload(line) {
            Payload::Delta { text, model } => {
                assert_eq!(text, "Hel");
                assert_eq!(model.as_deref(), Some("gpt-x"));
            }
            _ => panic!("expected a delta"),
        }
    }

    #[test]
    fn parses_error_payloads_and_message_fallback() {
        match parse_payload(r#"{"error":{"message":"bad key","type":"auth"}}"#) {
            Payload::Error(message) => assert_eq!(message, "bad key"),
            _ => panic!("expected an error"),
        }
        match parse_payload(r#"{"error":"exploded"}"#) {
            Payload::Error(message) => assert_eq!(message, "exploded"),
            _ => panic!("expected an error"),
        }
        match parse_payload(r#"{"choices":[{"message":{"role":"assistant","content":"Hi"}}]}"#) {
            Payload::Delta { text, .. } => assert_eq!(text, "Hi"),
            _ => panic!("expected the non-streaming fallback"),
        }
        assert!(matches!(parse_payload("not json"), Payload::Ignore));
    }

    #[test]
    fn builds_the_completions_endpoint() {
        assert_eq!(endpoint_for("https://api.example.com/v1").unwrap(), "https://api.example.com/v1/chat/completions");
        assert_eq!(endpoint_for("api.example.com/v1/").unwrap(), "https://api.example.com/v1/chat/completions");
        assert_eq!(
            endpoint_for("http://localhost:1234/v1/chat/completions").unwrap(),
            "http://localhost:1234/v1/chat/completions"
        );
        assert!(endpoint_for("   ").is_err());
        assert!(endpoint_for("ftp://example.com").is_err());
    }

    #[test]
    fn previews_collapse_whitespace_and_truncate() {
        assert_eq!(preview("  hello\n\n  world  ", TITLE_CHARS), "hello world");
        let long = "é".repeat(80);
        let short = preview(&long, TITLE_CHARS);
        assert_eq!(short.chars().count(), TITLE_CHARS + 1);
        assert!(short.ends_with('…'));
    }

    #[test]
    fn session_meta_uses_first_user_and_last_assistant() {
        let session = StoredSession {
            id: "s1".to_string(),
            title: String::new(),
            updated_at: 42,
            messages: vec![
                ChatMessage { role: "user".to_string(), content: "First question".to_string() },
                ChatMessage { role: "assistant".to_string(), content: "old answer".to_string() },
                ChatMessage { role: "user".to_string(), content: "Second".to_string() },
                ChatMessage { role: "assistant".to_string(), content: "new answer".to_string() },
            ],
        };
        let meta = meta_for(&session);
        assert_eq!(meta.title, "First question");
        assert_eq!(meta.last_message, "new answer");
        assert_eq!(meta.updated_at, 42);

        let empty = meta_for(&StoredSession::default());
        assert_eq!(empty.title, "New chat");
        assert!(empty.last_message.is_empty());
    }

    #[test]
    fn store_round_trips_and_tolerates_bad_files() {
        let dir = std::env::temp_dir().join(format!("canalis-ai-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(SESSION_FILE);
        let store = Store {
            sessions: vec![StoredSession {
                id: "s1".to_string(),
                title: "T".to_string(),
                updated_at: 7,
                messages: vec![ChatMessage { role: "user".to_string(), content: "hi".to_string() }],
            }],
        };
        save_store(Some(&path), &store);
        assert_eq!(read_store(Some(&path)).sessions.len(), 1);

        let _ = std::fs::write(&path, "{ not json");
        assert!(read_store(Some(&path)).sessions.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn errors_never_carry_the_key() {
        let key = "sk-test-0123456789";
        let echoed = format!("bad request: {{\"authorization\":\"Bearer {key}\"}}");
        let clean = scrub(&echoed, key);
        assert!(!clean.contains(key));
        assert!(clean.contains("[redacted]"));
        assert_eq!(scrub("nothing to hide", ""), "nothing to hide");
    }

    #[test]
    fn status_errors_are_actionable() {
        assert!(status_error(reqwest::StatusCode::UNAUTHORIZED, "").contains("API key"));
        assert!(status_error(reqwest::StatusCode::NOT_FOUND, "").contains("base URL"));
        assert!(status_error(reqwest::StatusCode::BAD_REQUEST, "bad model").contains("bad model"));
    }
}
