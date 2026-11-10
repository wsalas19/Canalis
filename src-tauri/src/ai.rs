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

fn legacy_entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_USER).map_err(|_| "Windows Credential Manager is unavailable.".to_string())
}

/// Keyring account for one provider's key, e.g. `provider:openai`.
fn provider_user(provider_id: &str) -> String {
    format!("provider:{provider_id}")
}

fn provider_entry(provider_id: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYRING_SERVICE, &provider_user(provider_id))
        .map_err(|_| "Windows Credential Manager is unavailable.".to_string())
}

fn legacy_stored_key() -> Option<String> {
    legacy_entry().ok()?.get_password().ok()
}

fn provider_stored_key(provider_id: &str) -> Option<String> {
    provider_entry(provider_id).ok()?.get_password().ok()
}

/// Pre-registry installs stored one key under `api-key`. Move it into the
/// selected provider's own credential so a single key cannot make two
/// providers look connected (and so disconnecting one cannot disconnect the
/// other). Safe to call repeatedly: it is a no-op when no legacy key exists.
/// Provider that owned the legacy single key, inferred from the stored base
/// URL (the pre-registry configuration). Empty/default Gemini URL → Gemini;
/// unknown non-empty URL → custom.
fn legacy_provider_id_from(base_url: &str, providers: &[AiProvider]) -> String {
    let normalize = |value: &str| value.trim().trim_end_matches('/').to_lowercase();
    let base = normalize(base_url);
    if base.is_empty() {
        return "google-gemini".to_string();
    }
    providers
        .iter()
        .find(|p| !p.base_url.is_empty() && normalize(&p.base_url) == base)
        .map(|p| p.id.clone())
        .unwrap_or_else(|| "custom".to_string())
}

fn legacy_provider_id(app: &tauri::AppHandle) -> String {
    let base = crate::utils::get_setting_str(app, "nectar-ai-base-url").unwrap_or_default();
    let providers = ai_providers().unwrap_or_default();
    legacy_provider_id_from(&base, &providers)
}

fn migrate_legacy_key(app: &tauri::AppHandle) {
    let Some(legacy) = legacy_stored_key() else { return };
    let selected = legacy_provider_id(app);

    // Ollama is keyless; do not attach an unrelated legacy key to it.
    if selected == "ollama" {
        return;
    }

    // If the selected provider already has its own credential, the legacy
    // entry is stale: remove it so it cannot make google/custom look connected.
    if provider_stored_key(&selected).is_some() {
        if let Ok(entry) = legacy_entry() {
            let _ = entry.delete_credential();
        }
        return;
    }

    // Custom endpoints may use the old key too, even though the registry marks
    // them keyless. Move it there as well.
    if let Ok(entry) = provider_entry(&selected) {
        if entry.set_password(&legacy).is_ok() {
            if let Ok(legacy_entry) = legacy_entry() {
                let _ = legacy_entry.delete_credential();
            }
        }
    }
}

/// Startup entry point: runs the legacy-key migration before any window or
/// frontend can change the configured base URL or provider.
pub fn migrate_legacy_key_on_startup(app: &tauri::AppHandle) {
    migrate_legacy_key(app);
}

/// Key for one provider: its own credential first, then the legacy single key.
/// Pre-registry installs stored one key; it belonged to Google Gemini by
/// default, and Custom endpoints used it too.
fn stored_key_for(provider_id: &str) -> Option<String> {
    if let Ok(entry) = provider_entry(provider_id) {
        if let Ok(key) = entry.get_password() {
            return Some(key);
        }
    }
    if provider_id == "google-gemini" || provider_id == "custom" {
        return legacy_stored_key();
    }
    None
}

/// Pre-registry installs kept one key under `api-key`. When the user's
/// configured provider has no own credential, treat that legacy key as theirs;
/// this matters after the provider migration maps an old base URL to a
/// registered id.
fn selected_legacy_key(app: &tauri::AppHandle, provider_id: &str) -> Option<String> {
    let selected = crate::utils::get_setting_str(app, "nectar-ai-provider")?;
    if selected != provider_id {
        return None;
    }
    legacy_stored_key()
}

/// `requiresApiKey` from the registry; unknown ids conservatively require one.
fn provider_requires_api_key(provider_id: &str) -> bool {
    ai_providers()
        .ok()
        .and_then(|list| list.into_iter().find(|p| p.id == provider_id))
        .map(|p| p.requires_api_key)
        .unwrap_or(true)
}

/// Providers that look connected, in registry order. Keyed providers need a
/// stored key; keyless ones (ollama, custom) count only when the user actually
/// selected them (and, for custom, set a base URL) or stored a key anyway — a
/// fresh install must not look connected just because Ollama needs no key.
fn connected_provider_ids(app: &tauri::AppHandle) -> Vec<String> {
    migrate_legacy_key(app);
    let Ok(list) = ai_providers() else {
        return Vec::new();
    };
    list.into_iter()
        .filter(|provider| {
            if provider.requires_api_key {
                stored_key_for(&provider.id).is_some()
                    || selected_legacy_key(app, &provider.id).is_some()
            } else {
                stored_key_for(&provider.id).is_some()
                    || (crate::utils::get_setting_str(app, "nectar-ai-provider").as_deref() == Some(provider.id.as_str())
                        && (provider.id != "custom" || crate::utils::get_setting_str(app, "nectar-ai-base-url").map(|u| !u.trim().is_empty()).unwrap_or(false)))
            }
        })
        .map(|provider| provider.id)
        .collect()
}

fn emit_connections_changed(app: &AppHandle) {
    let _ = app.emit("ai-connections-changed", ());
}

// ---------------------------------------------------------------- providers

/// A model exposed by a bundled OpenAI-compatible provider.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModel {
    pub id: String,
    pub display_name: String,
    pub context: u64,
    pub tools: bool,
    pub vision: bool,
}

/// A bundled provider entry: base URL, key page and known models.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProvider {
    pub id: String,
    pub display_name: String,
    pub base_url: String,
    pub api_key_url: Option<String>,
    pub requires_api_key: bool,
    pub models: Vec<AiModel>,
}

#[derive(Clone, Deserialize)]
struct ProviderRegistry {
    providers: Vec<AiProvider>,
}

#[tauri::command]
pub fn ai_providers() -> Result<Vec<AiProvider>, String> {
    const JSON: &str = include_str!("../resources/ai_providers.json");
    serde_json::from_str::<ProviderRegistry>(JSON)
        .map(|r| r.providers)
        .map_err(|e| format!("Failed to load provider registry: {e}"))
}

#[tauri::command]
pub fn ai_key_status(app: AppHandle) -> bool {
    !connected_provider_ids(&app).is_empty()
}

#[tauri::command]
pub fn ai_connected_providers(app: AppHandle) -> Vec<String> {
    connected_provider_ids(&app)
}

/// Legacy command: writes the pre-registry `api-key` entry, which still acts as
/// the key for `google-gemini` and `custom` when they have no own credential.
#[tauri::command]
pub fn ai_set_key(app: AppHandle, key: String) -> Result<(), String> {
    let key = key.trim().to_string();
    if key.is_empty() {
        return Err("Enter an API key.".to_string());
    }
    let result = legacy_entry()?
        .set_password(&key)
        .map_err(|_| "Couldn't save the key to Windows Credential Manager.".to_string());
    if result.is_ok() {
        emit_connections_changed(&app);
    }
    result
}

/// Legacy command: clears the pre-registry `api-key` entry.
#[tauri::command]
pub fn ai_clear_key(app: AppHandle) -> Result<(), String> {
    let entry = legacy_entry()?;
    // Deleting a credential that is not there returns an error; treat "not
    // stored" as success so the button is idempotent.
    if entry.get_password().is_err() {
        return Ok(());
    }
    let result = entry
        .delete_credential()
        .map_err(|_| "Couldn't remove the key from Windows Credential Manager.".to_string());
    if result.is_ok() {
        emit_connections_changed(&app);
    }
    result
}

/// Stores the key for one provider. Keyless providers accept (and store) an
/// empty key as "no key" instead of erroring.
#[tauri::command]
pub fn ai_set_provider_key(app: AppHandle, provider_id: String, key: String) -> Result<(), String> {
    let key = key.trim().to_string();
    let provider_id = provider_id.trim().to_string();
    if ai_providers().ok().map(|l| l.iter().any(|p| p.id == provider_id)) != Some(true) {
        return Err("Unknown AI provider.".to_string());
    }
    migrate_legacy_key(&app);
    let requires = provider_requires_api_key(&provider_id);
    if key.is_empty() {
        if requires {
            return Err("Enter an API key.".to_string());
        }
        // Keyless provider, nothing to store.
        emit_connections_changed(&app);
        return Ok(());
    }
    let result = provider_entry(&provider_id)?
        .set_password(&key)
        .map_err(|_| "Couldn't save the key to Windows Credential Manager.".to_string());
    if result.is_ok() {
        emit_connections_changed(&app);
    }
    result
}

/// Removes one provider's key. Missing credentials are fine (idempotent).
/// `google-gemini` and `custom` always lose the legacy `api-key` entry; other
/// providers lose it too when it is their only credential, so disconnecting
/// really disconnects (the `selected_legacy_key` fallback cannot re-connect).
#[tauri::command]
pub fn ai_clear_provider_key(app: AppHandle, provider_id: String) -> Result<(), String> {
    let provider_id = provider_id.trim().to_string();
    let mut had_provider_key = false;
    if let Ok(entry) = provider_entry(&provider_id) {
        if entry.get_password().is_ok() {
            had_provider_key = true;
            entry
                .delete_credential()
                .map_err(|_| "Couldn't remove the key from Windows Credential Manager.".to_string())?;
        }
    }
    if provider_id == "google-gemini" || provider_id == "custom" {
        if let Ok(legacy) = legacy_entry() {
            if legacy.get_password().is_ok() {
                legacy
                    .delete_credential()
                    .map_err(|_| "Couldn't remove the key from Windows Credential Manager.".to_string())?;
            }
        }
    } else if !had_provider_key && selected_legacy_key(&app, &provider_id).is_some() {
        // The provider was connected only through the pre-registry key; remove it
        // so an explicit disconnect is not immediately undone by the fallback.
        if let Ok(legacy) = legacy_entry() {
            if legacy.get_password().is_ok() {
                legacy
                    .delete_credential()
                    .map_err(|_| "Couldn't remove the key from Windows Credential Manager.".to_string())?;
            }
        }
    }
    emit_connections_changed(&app);
    Ok(())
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
    /// Opt-in read-only tool calling. Old clients omit it and never see tools.
    #[serde(default)]
    pub enable_tools: bool,
    /// Per-session model override persisted with the session; `None` uses the
    /// global setting. `model` above is already the effective value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_model: Option<String>,
    /// Per-session base URL override, same rules as `override_model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_base_url: Option<String>,
    /// Provider id the request targets; `None` uses the global setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// Explicit per-session provider override. `provider_id` above is the
    /// effective provider used for this request; this stays `None` when the
    /// session follows the global setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_provider: Option<String>,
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
    /// Per-session model/base URL overrides (`None` = use the global value).
    /// Deliberately snake_case, matching the rest of the file contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    override_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    override_base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    override_provider: Option<String>,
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

/// Progress of one tool call, as `chat-tool`. Arguments and secrets never
/// leave this module; `preview` is a short readable result (≤200 chars) once
/// the call is done or failed.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolEvent {
    session_id: String,
    /// Stable id from the provider, when one was delivered.
    call_id: Option<String>,
    name: String,
    status: String,
    preview: Option<String>,
}

const TOOL_PREVIEW_CHARS: usize = 200;

fn emit_tool(app: &AppHandle, session_id: &str, call_id: Option<&str>, name: &str, status: &str, preview: Option<&str>) {
    let _ = app.emit(
        "chat-tool",
        ToolEvent {
            session_id: session_id.to_string(),
            call_id: call_id.map(str::to_string),
            name: name.to_string(),
            status: status.to_string(),
            preview: preview.and_then(|p| trunc_chars(p, TOOL_PREVIEW_CHARS)),
        },
    );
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

/// `chat_session` response: full history plus the per-session overrides, so the
/// model picker can show the effective model and edit the per-session overrides.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetail {
    pub messages: Vec<ChatMessage>,
    pub override_model: Option<String>,
    pub override_base_url: Option<String>,
    pub override_provider: Option<String>,
}

#[tauri::command]
pub fn chat_session(app: AppHandle, id: String) -> Result<SessionDetail, String> {
    let _store = STORE_LOCK.lock().ok();
    let path = store_path(&app);
    let store = read_store(path.as_deref());
    let session = store.sessions.iter().find(|s| s.id == id);
    Ok(SessionDetail {
        messages: session.map(|s| s.messages.clone()).unwrap_or_default(),
        override_model: session.and_then(|s| s.override_model.clone()),
        override_base_url: session.and_then(|s| s.override_base_url.clone()),
        override_provider: session.and_then(|s| s.override_provider.clone()),
    })
}

/// Persist the per-session model/base URL/provider overrides. `None` clears them.
#[tauri::command]
pub fn chat_session_override(
    app: AppHandle,
    id: String,
    override_model: Option<String>,
    override_base_url: Option<String>,
    override_provider: Option<String>,
) -> Result<(), String> {
    let _store = STORE_LOCK.lock().ok();
    let path = store_path(&app);
    let mut store = read_store(path.as_deref());
    if let Some(session) = store.sessions.iter_mut().find(|s| s.id == id) {
        session.override_model = override_model.filter(|m| !m.trim().is_empty());
        session.override_base_url = override_base_url.filter(|u| !u.trim().is_empty());
        session.override_provider = override_provider.filter(|p| !p.trim().is_empty());
        save_store(path.as_deref(), &store);
    }
    Ok(())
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
            // The request carries the overrides the UI is currently using, so
            // keep the session record in step with them.
            session.override_model = request.override_model.clone();
            session.override_base_url = request.override_base_url.clone();
            session.override_provider = request.override_provider.clone();
        }
        None => store.sessions.push(StoredSession {
            id: request.session_id.clone(),
            title,
            updated_at: now,
            messages: request.messages.clone(),
            override_model: request.override_model.clone(),
            override_base_url: request.override_base_url.clone(),
            override_provider: request.override_provider.clone(),
            ..StoredSession::default()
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
            ..StoredSession::default()
        });
    }
    save_store(path.as_deref(), &store);
}

// ------------------------------------------------------------------- tools

/// Cap on the assistant-visible text produced by a tool, so a huge clipboard
/// paste cannot blow up the context or the request payload.
const TOOL_RESULT_CHARS: usize = 2000;
/// Cap on the readable text a `web_fetch` result may hold. A bit larger than
/// `TOOL_RESULT_CHARS`, since pages are denser than tool outputs.
const WEB_FETCH_CHARS: usize = 4000;
/// Cap on the raw body a `web_fetch` is willing to read.
const WEB_FETCH_BODY_LIMIT: usize = 1024 * 1024;
/// How long a single `web_fetch` GET may take, including reading the body.
const WEB_FETCH_TIMEOUT: Duration = Duration::from_secs(15);

const TINY_SCHEMA: &str = r#"{"type":"object","properties":{},"additionalProperties":false}"#;
const URL_SCHEMA: &str = r#"{"type":"object","properties":{"url":{"type":"string","description":"Absolute http:// or https:// URL to fetch"}},"required":["url"],"additionalProperties":false}"#;
const NAME_SCHEMA: &str = r#"{"type":"object","properties":{"name":{"type":"string","description":"Application name or executable path"}},"required":["name"],"additionalProperties":false}"#;
const VOLUME_SCHEMA: &str = r#"{"type":"object","properties":{"volume":{"type":"number","minimum":0,"maximum":100,"description":"Master volume percentage (0-100)"}},"required":["volume"],"additionalProperties":false}"#;
const BRIGHTNESS_SCHEMA: &str = r#"{"type":"object","properties":{"brightness":{"type":"number","minimum":0,"maximum":100,"description":"Monitor brightness percentage (0-100)"}},"required":["brightness"],"additionalProperties":false}"#;

/// Tools that only read information; they run without asking the user.
const READ_ONLY_TOOLS: &[&str] = &["calendar_summary", "clipboard_text", "system_info", "web_fetch"];
/// Tools that change the local system; each needs explicit user confirmation.
const ACTION_TOOLS: &[&str] = &["open_application", "set_volume", "set_brightness", "open_wifi_panel", "open_bluetooth_panel"];
/// Maximum provider round-trips that may call tools. After that the `tools`
/// field is stripped so the model must answer in plain text.
const MAX_TOOL_ROUNDS: u8 = 10;

/// Read-only and human-confirmable action tools offered to the model when
/// `enableTools` is set.
fn tools_json() -> serde_json::Value {
    serde_json::json!([
        {
            "type": "function",
            "function": {
                "name": "calendar_summary",
                "description": "Summarises the user's synced calendar events for the next 7 days.",
                "parameters": TINY_SCHEMA,
            },
        },
        {
            "type": "function",
            "function": {
                "name": "clipboard_text",
                "description": "Returns the current clipboard text on Windows (empty string if there is none).",
                "parameters": TINY_SCHEMA,
            },
        },
        {
            "type": "function",
            "function": {
                "name": "system_info",
                "description": "Returns one compact line with the OS version, CPU usage and RAM usage.",
                "parameters": TINY_SCHEMA,
            },
        },
        {
            "type": "function",
            "function": {
                "name": "web_fetch",
                "description": "Fetches a URL and returns the readable text content. Only GET requests are made.",
                "parameters": URL_SCHEMA,
            },
        },
        {
            "type": "function",
            "function": {
                "name": "open_application",
                "description": "Open a local application by name or executable path. Confirmation is required before it runs.",
                "parameters": NAME_SCHEMA,
            },
        },
        {
            "type": "function",
            "function": {
                "name": "set_volume",
                "description": "Set the master volume percentage (0-100). Confirmation is required before it runs.",
                "parameters": VOLUME_SCHEMA,
            },
        },
        {
            "type": "function",
            "function": {
                "name": "set_brightness",
                "description": "Set the monitor brightness percentage (0-100). Confirmation is required before it runs.",
                "parameters": BRIGHTNESS_SCHEMA,
            },
        },
        {
            "type": "function",
            "function": {
                "name": "open_wifi_panel",
                "description": "Open the Windows Wi-Fi network panel. Confirmation is required before it runs.",
                "parameters": TINY_SCHEMA,
            },
        },
        {
            "type": "function",
            "function": {
                "name": "open_bluetooth_panel",
                "description": "Open the Windows Bluetooth settings. Confirmation is required before it runs.",
                "parameters": TINY_SCHEMA,
            },
        },
    ])
}

/// A human-readable label for one pending action call, shown in the
/// `chat-confirm` event so the user can decide without decoding arguments.
fn action_display_name(name: &str, arguments: &str) -> String {
    let parsed = serde_json::from_str::<serde_json::Value>(arguments.trim()).ok();
    let int_arg = |key: &str| parsed.as_ref().and_then(|v| v.get(key)).and_then(|v| v.as_f64()).map(|f| f.round().clamp(0.0, 100.0) as u32);
    match name {
        "open_application" => {
            let value = int_string(parsed.as_ref(), "name");
            format!("Open application: {value}")
        }
        "set_volume" => match int_arg("volume") {
            Some(volume) => format!("Set volume to {volume}%"),
            None => "Set volume".to_string(),
        },
        "set_brightness" => match int_arg("brightness") {
            Some(brightness) => format!("Set brightness to {brightness}%"),
            None => "Set brightness".to_string(),
        },
        "open_wifi_panel" => "Open Wi-Fi panel".to_string(),
        "open_bluetooth_panel" => "Open Bluetooth settings".to_string(),
        other => other.to_string(),
    }
}

/// First string field, or "?" when it is missing or blank.
fn int_string(value: Option<&serde_json::Value>, key: &str) -> String {
    value
        .and_then(|v| v.get(key))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("?")
        .to_string()
}

// These stay read-only: the first three accept no arguments and nothing is
// written. `web_fetch` only ever issues GET requests against http(s) URLs.
fn tool_calendar_summary(app: &AppHandle) -> String {
    let Some(path) = app
        .path()
        .app_config_dir()
        .ok()
        .map(|p| p.join("calendar_cache.json"))
    else {
        return "No upcoming events.".to_string();
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return "Calendar is not synced yet; no upcoming events.".to_string();
    };
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Event {
        title: Option<String>,
        all_day: Option<bool>,
        start: Option<i64>,
        end: Option<i64>,
    }
    #[derive(Deserialize)]
    struct Snapshot {
        events: Vec<Event>,
    }
    #[derive(Deserialize)]
    struct Cache {
        sources: HashMap<String, Snapshot>,
    }
    let Ok(cache) = serde_json::from_str::<Cache>(&raw) else {
        return "Calendar cache is unreadable; no upcoming events.".to_string();
    };

    let now = crate::utils::get_now_ms();
    let horizon = now + 7 * 24 * 60 * 60 * 1000;
    let mut events: Vec<(i64, bool, String)> = cache
        .sources
        .into_values()
        .flat_map(|snapshot| snapshot.events)
        .filter_map(|event| {
            let start = event.start?;
            let end = event.end.unwrap_or(start);
            if end < now || start > horizon {
                return None;
            }
            Some((start, event.all_day.unwrap_or(false), event.title.unwrap_or_else(|| "Untitled".to_string())))
        })
        .collect();
    events.sort_by_key(|(start, _, _)| *start);
    if events.is_empty() {
        return "No upcoming events.".to_string();
    }

    let mut lines: Vec<String> = Vec::new();
    for (start, all_day, title) in events.into_iter().take(30) {
        let time = if all_day {
            "all day".to_string()
        } else {
            match chrono_via_timestamp_millis(start) {
                Some(t) => t,
                None => format!("ts {start}"),
            }
        };
        lines.push(format!("{time} — {title}"));
    }
    format!("Next 7 days:\n{}", lines.join("\n"))
}

/// Local-time label for an epoch-millisecond timestamp, or None if out of range.
fn chrono_via_timestamp_millis(ms: i64) -> Option<String> {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%a %d %H:%M").to_string())
}

/// Trim to `max` characters; None when there is nothing usable to report.
fn trunc_chars(text: &str, max: usize) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() <= max {
        return Some(trimmed.to_string());
    }
    Some(format!("{}…", trimmed.chars().take(max).collect::<String>()))
}

/// Read the clipboard as UTF-16 text (dangerously large reads are capped).
/// Empty string when the clipboard is unavailable or holds no text. Shared by
/// the `clipboard_text` tool and the context injector.
pub fn read_clipboard_text() -> String {
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::CF_UNICODETEXT;

    const MAX_CHARS: usize = 64 * 1024;

    unsafe {
        if OpenClipboard(None).is_err() {
            return String::new();
        }
        let read = |handle: HANDLE| -> String {
            let hglobal = HGLOBAL(handle.0.cast());
            if hglobal.is_invalid() {
                return String::new();
            }
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return String::new();
            }
            let mut chars = Vec::new();
            let mut index = 0usize;
            while chars.len() <= MAX_CHARS {
                let code = *ptr.add(index);
                if code == 0 {
                    break;
                }
                chars.push(code);
                index += 1;
            }
            let _ = GlobalUnlock(hglobal);
            String::from_utf16_lossy(&chars)
        };
        let text = GetClipboardData(CF_UNICODETEXT.0 as u32).map(read).unwrap_or_default();
        let _ = CloseClipboard();
        text
    }
}

fn tool_clipboard_text() -> String {
    let text = read_clipboard_text();
    if text.is_empty() {
        return "Clipboard is empty or holds no text.".to_string();
    }
    trunc_chars(&text, TOOL_RESULT_CHARS)
        .unwrap_or_else(|| "Clipboard is empty or holds no text.".to_string())
}

/// Friendly Windows release tag, e.g. "Windows 23H2", from the registry.
fn os_line() -> String {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    let mut buf = [0u16; 128];
    let mut bytes = (buf.len() as u32) * 2;
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows::core::w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            windows::core::w!("DisplayVersion"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    let version = if result.is_ok() {
        let len = (bytes as usize / 2).min(buf.len()).saturating_sub(1);
        String::from_utf16_lossy(&buf[..len])
    } else {
        String::new()
    };
    if version.is_empty() {
        "Windows".to_string()
    } else {
        format!("Windows {version}")
    }
}

fn tool_system_info() -> String {
    let cpu = crate::commands::get_cpu_usage().unwrap_or(0);
    let ram = crate::commands::get_ram_usage().unwrap_or(-1.0);
    let os = os_line();
    if ram < 0.0 {
        format!("OS: {os}; CPU: {cpu}%; RAM: unavailable")
    } else {
        format!("OS: {os}; CPU: {cpu}%; RAM: {}% in use", ram as i32)
    }
}

/// Runs one tool. Every failure becomes a model-visible string, never an
/// emitted `chat-error`, and the result is never logged (it may hold secrets).
fn execute_tool(app: &AppHandle, name: &str) -> String {
    match name {
        "calendar_summary" => tool_calendar_summary(app),
        "clipboard_text" => tool_clipboard_text(),
        "system_info" => tool_system_info(),
        other => format!("Unknown tool: {other}"),
    }
}

/// `web_fetch`: GET the URL, keep at most ~1 MB of the body, strip HTML tags
/// when the response is HTML, and collapse whitespace. Every failure becomes a
/// short model-visible string; nothing is logged.
async fn tool_web_fetch(arguments: &str, client: &reqwest::Client) -> String {
    let parsed = match serde_json::from_str::<serde_json::Value>(arguments.trim()) {
        Ok(value) => value,
        Err(_) => return "web_fetch needs a JSON object with a \"url\" string.".to_string(),
    };
    let url = match parsed.get("url").and_then(|u| u.as_str()).map(str::trim) {
        Some(url) if !url.is_empty() => url,
        _ => return "web_fetch needs a \"url\" string argument.".to_string(),
    };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return "web_fetch needs an http:// or https:// URL.".to_string();
    }

    let response = match client.get(url).timeout(WEB_FETCH_TIMEOUT).send().await {
        Ok(response) => response,
        Err(_) => return "Couldn't fetch the page.".to_string(),
    };
    if !response.status().is_success() {
        return "Couldn't fetch the page.".to_string();
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_ascii_lowercase())
        .unwrap_or_default();
    let bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(_) => return "Couldn't fetch the page.".to_string(),
    };
    let bytes = &bytes[..bytes.len().min(WEB_FETCH_BODY_LIMIT)];
    let body = String::from_utf8_lossy(bytes);

    let is_html = content_type.contains("text/html")
        || content_type.contains("xml")
        || (content_type.is_empty() && body.trim_start().starts_with('<'));
    let text = if is_html { strip_html(&body) } else { body.to_string() };
    trunc_chars(&text, WEB_FETCH_CHARS).unwrap_or_else(|| "The page has no readable text.".to_string())
}

/// Dependency-free tag stripper: drops `<...>` spans and collapses runs of
/// whitespace to one space.
fn strip_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    let mut last_was_space = true;
    for ch in input.chars() {
        if in_tag {
            if ch == '>' {
                in_tag = false;
            }
            continue;
        }
        if ch == '<' {
            in_tag = true;
            continue;
        }
        if ch.is_whitespace() {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
            continue;
        }
        out.push(ch);
        last_was_space = false;
    }
    out.trim_end().to_string()
}

/// Parses a 0-100 integer out of a JSON argument. Never panics: any malformed
/// payload returns None and the tool reports a model-readable error.
fn parse_percent(arguments: &str, key: &str) -> Option<u32> {
    let value = serde_json::from_str::<serde_json::Value>(arguments.trim()).ok()?;
    let raw = value.get(key)?.as_f64()?;
    if !raw.is_finite() || raw < -0.5 || raw > 100.5 {
        return None;
    }
    Some(raw.round().clamp(0.0, 100.0) as u32)
}

/// Result of one action tool: a model-visible string plus whether it visibly
/// succeeded (drives the `chat-tool` status).
fn action_result(result: String, ok: bool) -> (String, bool) { (result, ok) }

/// `open_application`: run Canalis' own app launcher with the model-supplied
/// name (or executable path). Failures are returned as plain error strings.
async fn tool_open_application(app: &AppHandle, arguments: &str) -> (String, bool) {
    let name = serde_json::from_str::<serde_json::Value>(arguments.trim())
        .ok()
        .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()));
    let Some(name) = name else {
        return action_result("open_application needs a \"name\" string.".to_string(), false);
    };
    match crate::commands::open_app(app.clone(), name.clone(), None).await {
        Ok(()) => action_result(format!("Opened {name}."), true),
        Err(error) => (error, false),
    }
}

/// `set_volume`: 0-100 percent on the master endpoint.
fn tool_set_volume(_app: &AppHandle, arguments: &str) -> (String, bool) {
    let Some(volume) = parse_percent(arguments, "volume") else {
        return action_result("set_volume needs a \"volume\" number between 0 and 100.".to_string(), false);
    };
    crate::commands::set_volume(volume as f32 / 100.0);
    action_result(format!("Master volume set to {volume}%."), true)
}

/// `set_brightness`: 0-100 percent on the primary monitor pipeline.
fn tool_set_brightness(app: &AppHandle, arguments: &str) -> (String, bool) {
    let Some(brightness) = parse_percent(arguments, "brightness") else {
        return action_result("set_brightness needs a \"brightness\" number between 0 and 100.".to_string(), false);
    };
    crate::commands::set_brightness(app.clone(), brightness);
    action_result(format!("Brightness set to {brightness}%."), true)
}

/// `open_wifi_panel`: opens `ms-availablenetworks:` via the existing settings
/// opener in `commands.rs`.
fn tool_open_wifi_panel(_app: &AppHandle, _arguments: &str) -> (String, bool) {
    crate::commands::open_wifi_settings();
    action_result("Opened the Wi-Fi network panel.".to_string(), true)
}

/// `open_bluetooth_panel`: opens `ms-settings:bluetooth` via the existing
/// settings opener in `commands.rs`.
fn tool_open_bluetooth_panel(_app: &AppHandle, _arguments: &str) -> (String, bool) {
    crate::commands::open_bluetooth_settings();
    action_result("Opened the Bluetooth settings.".to_string(), true)
}

/// Executes one confirmed action tool. Returns its model-visible result and
/// whether it succeeded (drives the `chat-tool` status).
async fn execute_action_tool(app: &AppHandle, name: &str, arguments: &str) -> (String, bool) {
    match name {
        "open_application" => tool_open_application(app, arguments).await,
        "set_volume" => tool_set_volume(app, arguments),
        "set_brightness" => tool_set_brightness(app, arguments),
        "open_wifi_panel" => tool_open_wifi_panel(app, arguments),
        "open_bluetooth_panel" => tool_open_bluetooth_panel(app, arguments),
        other => (format!("Unknown tool: {other}"), false),
    }
}

// --------------------------------------------------------------- HITL confirm

/// One action call pending user confirmation, as `chat-confirm`.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmCall {
    id: String,
    name: String,
    display_name: String,
    arguments: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmEvent {
    session_id: String,
    calls: Vec<ConfirmCall>,
}

/// Session id -> sender that resolves the pending confirmation. `None` inside
/// the mutex means no confirmation is waiting anywhere right now.
static CONFIRMATIONS: std::sync::Mutex<Option<std::collections::HashMap<String, tokio::sync::oneshot::Sender<Vec<String>>>>> =
    std::sync::Mutex::new(None);

/// How long the UI may take to answer a confirmation before every pending
/// call is treated as declined, so the tool loop can never hang forever.
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(300);

/// Emits `chat-confirm { sessionId, calls: [{ id, name, displayName,
/// arguments }] }` and waits for `chat_tool_confirm` (or `chat_cancel`, which
/// drops the sender and resolves to an empty list, i.e. all declined). An
/// unanswered prompt eventually times out and declines everything too.
async fn request_confirmation(app: &AppHandle, session_id: &str, calls: &[ToolCallSpec]) -> Vec<String> {
    let pending = calls
        .iter()
        .map(|tc| ConfirmCall {
            id: tc.id.clone(),
            name: tc.name.clone(),
            display_name: action_display_name(&tc.name, &tc.arguments),
            arguments: tc.arguments.clone(),
        })
        .collect::<Vec<_>>();
    let event = ConfirmEvent { session_id: session_id.to_string(), calls: pending };

    let (tx, rx) = tokio::sync::oneshot::channel::<Vec<String>>();
    let registered = CONFIRMATIONS
        .lock()
        .ok()
        .and_then(|mut guard| guard.get_or_insert_with(HashMap::new).insert(session_id.to_string(), tx))
        .is_none();
    if !registered {
        // A previous prompt for this session was never answered; decline all.
        return Vec::new();
    }
    let _ = app.emit("chat-confirm", event);

    match tokio::time::timeout(CONFIRM_TIMEOUT, rx).await {
        Ok(Ok(accepted)) => accepted,
        // Cancel drops the sender (`Err`), timeout, or a superseded prompt —
        // every path counts as declined.
        _ => {
            if let Ok(mut guard) = CONFIRMATIONS.lock() {
                if let Some(map) = guard.as_mut() {
                    map.remove(session_id);
                }
            }
            Vec::new()
        }
    }
}

/// Answers the pending confirmation for `session_id`. Only the ids listed in
/// `accepted_ids` will be executed; everything else in the prompt returns
/// "User declined." to the model.
#[tauri::command]
pub fn chat_tool_confirm(session_id: String, accepted_ids: Vec<String>) -> Result<(), String> {
    let sender = CONFIRMATIONS
        .lock()
        .ok()
        .and_then(|mut guard| guard.get_or_insert_with(HashMap::new).remove(&session_id));
    sender
        .ok_or_else(|| "No pending tool confirmation for this session.".to_string())?
        .send(accepted_ids)
        .map_err(|_| "The chat request already ended.".to_string())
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
        404 => {
            let detail = preview(body, 200);
            if detail.to_ascii_lowercase().contains("model") {
                format!("The selected model is not available. Pick another model in the chat composer. ({detail})")
            } else {
                "The endpoint answered 404. Check the base URL.".to_string()
            }
        }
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
    Delta { text: String, model: Option<String>, tool_calls: Vec<DeltaTool> },
    Error(String),
    Ignore,
}

/// One streamed tool-call fragment. Providers send the call in pieces:
/// `index` orders the fragments, `id` and the name come once, arguments grow.
struct DeltaTool {
    index: usize,
    id: String,
    name: String,
    args: String,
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
    // Streaming chunks carry `delta`; a server that ignored `stream: true`
    // answers with a complete `message`. Both may hold tool calls.
    let part = choice.and_then(|c| c.get("delta").or_else(|| c.get("message")));
    let text = part
        .and_then(|p| p.get("content"))
        .and_then(|t| t.as_str())
        .unwrap_or("");
    let tool_calls = part
        .and_then(|p| p.get("tool_calls"))
        .and_then(|t| t.as_array())
        .map(|calls| {
            calls
                .iter()
                .enumerate()
                .map(|(i, call)| {
                    let function = call.get("function");
                    DeltaTool {
                        index: call.get("index").and_then(|v| v.as_u64()).unwrap_or(i as u64) as usize,
                        id: call.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        name: function.and_then(|f| f.get("name")).and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        args: function
                            .and_then(|f| f.get("arguments"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Payload::Delta { text: text.to_string(), model, tool_calls }
}

/// One complete tool call requested by the model.
#[derive(Clone)]
struct ToolCallSpec {
    id: String,
    name: String,
    arguments: String,
}

/// A tool call is only executed when the model named a real tool and gave it
/// an id, so half-delivered fragments are dropped instead of run.
fn finalize_tool_calls(partials: &mut HashMap<usize, (String, String, String)>) -> Vec<ToolCallSpec> {
    let mut keys: Vec<usize> = partials.keys().copied().collect();
    keys.sort_unstable();
    keys.iter()
        .filter_map(|index| {
            let (id, name, args) = partials.remove(index)?;
            if id.is_empty() || name.is_empty() {
                return None;
            }
            let arguments = if args.trim().is_empty() { "{}".to_string() } else { args };
            Some(ToolCallSpec { id, name, arguments })
        })
        .collect()
}

struct Finished {
    content: String,
    model: String,
    tool_calls: Vec<ToolCallSpec>,
}

/// How much clipboard text may be attached as context per request.
const CONTEXT_CLIPBOARD_CHARS: usize = 1000;

/// Compose the injected system content from the user's system prompt and the
/// opt-in window/clipboard context. None when there is nothing to prepend.
fn compose_system_content(
    prompt: Option<String>,
    inject: bool,
    title: String,
    clipboard: String,
) -> Option<String> {
    let mut out = String::new();
    if let Some(prompt) = prompt.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()) {
        out.push_str(&prompt);
    }
    if inject {
        let clipboard = trunc_chars(&clipboard, CONTEXT_CLIPBOARD_CHARS).unwrap_or_default();
        if !title.is_empty() || !clipboard.is_empty() {
            let mut context = String::new();
            if !title.is_empty() {
                context.push_str(&format!("Active window title: {title}\n"));
            }
            if !clipboard.is_empty() {
                context.push_str(&format!("Clipboard text:\n{clipboard}"));
            }
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str("Context (provided by Canalis):\n");
            out.push_str(context.trim_end());
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// The system message prepended to each provider request, or None when no
/// system prompt is set and context injection is off. Never persisted with the
/// session: only the user's own messages are stored.
fn system_context_message(app: &AppHandle) -> Option<ChatMessage> {
    let prompt = crate::utils::get_setting_str(app, "nectar-ai-system-prompt");
    let inject = crate::utils::get_setting_bool(app, "nectar-ai-inject-context");
    if prompt.as_deref().map(str::trim).filter(|p| !p.is_empty()).is_none() && !inject {
        return None;
    }
    let title = crate::commands::get_active_window_title().unwrap_or_default();
    let clipboard = read_clipboard_text();
    compose_system_content(prompt, inject, title, clipboard).map(|content| ChatMessage {
        role: "system".to_string(),
        content,
    })
}

/// Every failure path is scrubbed before it leaves this module: the request
/// carries the key, so no error string may contain it.
async fn run_chat(app: &AppHandle, request: &ChatRequest) -> Result<Finished, String> {
    migrate_legacy_key(app);
    let provider_id = request
        .provider_id
        .clone()
        .or_else(|| crate::utils::get_setting_str(app, "nectar-ai-provider"))
        .unwrap_or_else(|| "google-gemini".to_string());
    let key = match stored_key_for(&provider_id) {
        Some(key) => key,
        None => match selected_legacy_key(app, &provider_id) {
            Some(key) => key,
            None if !provider_requires_api_key(&provider_id) => String::new(),
            None => return Err("Connect an AI provider in Settings.".to_string()),
        },
    };
    run_chat_with_key(app, request, &key).await.map_err(|e| scrub(&e, &key))
}

/// Streams one completions round. Tool-call fragments are stitched together
/// here; the caller decides what to do with them.
async fn stream_call(
    app: &AppHandle,
    client: &reqwest::Client,
    endpoint: &str,
    key: &str,
    model: String,
    session_id: &str,
    messages: Vec<serde_json::Value>,
    tools: Option<serde_json::Value>,
) -> Result<Finished, String> {
    let mut body = serde_json::json!({
        "model": model,
        "stream": true,
        "messages": messages,
    });
    if let Some(tools) = tools {
        body["tools"] = tools;
    }

    let mut request_builder = client
        .post(endpoint)
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream");
    // Local Ollama / keyless custom endpoints send no token at all.
    if !key.is_empty() {
        request_builder = request_builder.header("Authorization", format!("Bearer {key}"));
    }
    let response = request_builder
        .body(body.to_string())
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
    let mut partials: HashMap<usize, (String, String, String)> = HashMap::new();
    let mut last_flush = Instant::now();
    let mut last_byte = Instant::now();
    let mut saw_done = false;

    loop {
        // The short timeout doubles as the coalescing tick: when no bytes
        // arrive, whatever is buffered still gets flushed.
        match tokio::time::timeout(Duration::from_millis(FLUSH_MS), stream.next()).await {
            Err(_) => {
                flush(app, session_id, &mut pending);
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
                        Payload::Delta { text, model, tool_calls } => {
                            if let Some(model) = model {
                                model_used = model;
                            }
                            for tool in tool_calls {
                                let entry = partials
                                    .entry(tool.index)
                                    .or_insert_with(|| (String::new(), String::new(), String::new()));
                                if (entry.0).is_empty() && !tool.id.is_empty() {
                                    entry.0 = tool.id;
                                }
                                if (entry.1).is_empty() && !tool.name.is_empty() {
                                    entry.1 = tool.name;
                                }
                                entry.2.push_str(&tool.args);
                            }
                            if text.is_empty() {
                                continue;
                            }
                            content.push_str(&text);
                            pending.push_str(&text);
                            if pending.chars().count() >= FLUSH_CHARS {
                                flush(app, session_id, &mut pending);
                                last_flush = Instant::now();
                            }
                        }
                        Payload::Error(message) => return Err(message),
                        Payload::Ignore => {}
                    }
                }
                if !pending.is_empty() && last_flush.elapsed() >= Duration::from_millis(FLUSH_MS) {
                    flush(app, session_id, &mut pending);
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
                if let Payload::Delta { text, tool_calls, .. } = parse_payload(data) {
                    for tool in tool_calls {
                        let entry = partials
                            .entry(tool.index)
                            .or_insert_with(|| (String::new(), String::new(), String::new()));
                        if (entry.0).is_empty() && !tool.id.is_empty() {
                            entry.0 = tool.id;
                        }
                        if (entry.1).is_empty() && !tool.name.is_empty() {
                            entry.1 = tool.name;
                        }
                        entry.2.push_str(&tool.args);
                    }
                    if !text.is_empty() {
                        content.push_str(&text);
                        pending.push_str(&text);
                    }
                }
            }
        }
    }
    flush(app, session_id, &mut pending);

    // Some compatible servers ignore `stream: true` and answer with one JSON
    // document. Fall back to it rather than ending with an empty reply.
    if content.is_empty() && partials.is_empty() {
        let fallback = String::from_utf8_lossy(&raw);
        let fallback = fallback.trim();
        if !fallback.is_empty() && !fallback.starts_with("data:") {
            match parse_payload(fallback) {
                Payload::Delta { text, model, tool_calls } => {
                    if let Some(model) = model {
                        model_used = model;
                    }
                    for tool in tool_calls {
                        if !tool.id.is_empty() && !tool.name.is_empty() {
                            let arguments = if tool.args.trim().is_empty() {
                                "{}".to_string()
                            } else {
                                tool.args.clone()
                            };
                            partials.insert(tool.index, (tool.id, tool.name, arguments));
                        }
                    }
                    if !text.is_empty() {
                        content = text;
                        emit_chunk(app, session_id, &content);
                    }
                }
                Payload::Error(message) => return Err(message),
                Payload::Ignore => {}
            }
        }
    }

    let tool_calls = finalize_tool_calls(&mut partials);
    if tool_calls.is_empty() && content.is_empty() && !saw_done {
        return Err("The provider returned an empty reply.".to_string());
    }

    Ok(Finished { content, model: model_used, tool_calls })
}

/// Keep the context within an approximate token budget. Tokens are estimated
/// as `content.chars().count() / 4` per message. The leading system message(s)
/// and the most recent (last) non-system message are always kept; the oldest
/// remaining messages are dropped in pairs while the total exceeds `limit`.
/// System messages plus the latest user message may exceed the limit on their
/// own — they are never dropped.
fn truncate_context(messages: &mut Vec<ChatMessage>, limit: u32) {
    let approx_tokens = |m: &ChatMessage| -> usize { m.content.chars().count() / 4 };
    loop {
        let total: usize = messages.iter().map(approx_tokens).sum();
        if total <= limit as usize {
            return;
        }
        // Index of the first non-system message; leading system messages stay.
        let first = match messages.iter().position(|m| m.role != "system") {
            Some(index) => index,
            None => return,
        };
        let remaining = messages.len() - first;
        if remaining <= 1 {
            // Only the latest message (the user's current question) would be
            // left — keep it even if it alone exceeds the limit.
            return;
        }
        // Drop two at a time (a user/assistant pair) while at least one
        // non-system message remains after them; otherwise drop one.
        let drop = if remaining >= 3 { 2 } else { 1 };
        messages.drain(first..first + drop);
    }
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

    // Injected system/context message is read fresh from settings on every
    // request and is never persisted with the session.
    let system_message = system_context_message(app);
    let mut effective: Vec<ChatMessage> = match system_message {
        Some(system) => {
            let mut messages = Vec::with_capacity(request.messages.len() + 1);
            messages.push(system);
            messages.extend(request.messages.iter().cloned());
            messages
        }
        None => request.messages.clone(),
    };

    // Drop the oldest non-system messages when the approximate token budget
    // (`nectar-ai-context-limit`, 0 = unlimited) would be exceeded.
    if let Some(limit) = crate::utils::get_setting_u32(app, "nectar-ai-context-limit").filter(|l| *l > 0) {
        truncate_context(&mut effective, limit);
    }

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Couldn't start the HTTP client: {e}"))?;

    let as_values = |source: &[ChatMessage]| -> Vec<serde_json::Value> {
        source
            .iter()
            .map(|m| serde_json::json!({ "role": m.role, "content": m.content }))
            .collect()
    };

    // No tools requested: exactly one round, byte-for-byte the old behaviour.
    if !request.enable_tools {
        let messages = as_values(&effective);
        return stream_call(app, &client, &endpoint, key, model, &request.session_id, messages, None).await;
    }

    // Tool round-trip. Up to `MAX_TOOL_ROUNDS` rounds may call tools; after
    // that the `tools` field is stripped so the next round must answer in
    // plain text. Network errors still surface as `chat-error`, but tool
    // failures never do — they become result strings the model can read.
    // Read-only tools run immediately; action tools wait for the user to
    // confirm them in the UI (`chat-confirm` / `chat_tool_confirm`).
    let mut messages = as_values(&effective);
    let session_id = request.session_id.clone();
    let mut round: u8 = 0;
    loop {
        let tools_enabled = round < MAX_TOOL_ROUNDS;
        let tools = tools_enabled.then(tools_json);
        let outcome = stream_call(app, &client, &endpoint, key, model.clone(), &session_id, messages.clone(), tools).await?;
        // No calls, or the provider ignored that tools were no longer offered:
        // fall back to the returned text.
        if !tools_enabled || outcome.tool_calls.is_empty() {
            return Ok(outcome);
        }
        round += 1;

        let assistant_tool_calls: Vec<serde_json::Value> = outcome
            .tool_calls
            .iter()
            .map(|tc| {
                serde_json::json!({
                    "id": tc.id,
                    "type": "function",
                    "function": { "name": tc.name, "arguments": tc.arguments },
                })
            })
            .collect();
        messages.push(serde_json::json!({
            "role": "assistant",
            "content": outcome.content,
            "tool_calls": assistant_tool_calls,
        }));

        let is_action = |tc: &ToolCallSpec| ACTION_TOOLS.contains(&tc.name.as_str());
        let (action_calls, read_only_calls): (Vec<ToolCallSpec>, Vec<ToolCallSpec>) =
            outcome.tool_calls.clone().into_iter().partition(is_action);
        debug_assert!(action_calls.iter().chain(read_only_calls.iter()).all(|tc| ACTION_TOOLS.contains(&tc.name.as_str()) || READ_ONLY_TOOLS.contains(&tc.name.as_str())));

        // Read-only run immediately, exactly as before.
        for tc in &read_only_calls {
            let (result, failed) = match tc.name.as_str() {
                "calendar_summary" | "clipboard_text" | "system_info" => (execute_tool(app, &tc.name), false),
                "web_fetch" => (tool_web_fetch(&tc.arguments, &client).await, false),
                other => (format!("Unknown tool: {other}"), true),
            };
            emit_tool(app, &session_id, Some(&tc.id), &tc.name, "running", None);
            emit_tool(app, &session_id, Some(&tc.id), &tc.name, if failed { "error" } else { "done" }, Some(&result));
            messages.push(tool_message(&tc.id, &result));
        }

        // Action tools: ask the user first, then run only what was accepted.
        if !action_calls.is_empty() {
            let accepted = request_confirmation(app, &session_id, &action_calls).await;
            for tc in &action_calls {
                emit_tool(app, &session_id, Some(&tc.id), &tc.name, "running", None);
                let (result, ok) = if accepted.iter().any(|id| id == &tc.id) {
                    execute_action_tool(app, &tc.name, &tc.arguments).await
                } else {
                    ("User declined.".to_string(), false)
                };
                emit_tool(app, &session_id, Some(&tc.id), &tc.name, if ok { "done" } else { "error" }, Some(&result));
                messages.push(tool_message(&tc.id, &result));
            }
        }
    }
}

/// One tool result appended to the conversation. Results may hold clipboard
/// contents, i.e. secrets: never logged, never mirrored anywhere else.
fn tool_message(id: &str, result: &str) -> serde_json::Value {
    serde_json::json!({
        "role": "tool",
        "tool_call_id": id,
        "content": trunc_chars(result, TOOL_RESULT_CHARS).unwrap_or_else(|| "Empty result.".to_string()),
    })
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
    // Drop any pending tool-confirmation prompt so the waiting task resolves
    // to an empty list (all declined) and exits cleanly instead of hanging.
    if let Ok(mut guard) = CONFIRMATIONS.lock() {
        if let Some(pending) = guard.as_mut() {
            pending.remove(&session_id);
        }
    }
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

    fn provider(id: &str, base_url: &str) -> AiProvider {
        AiProvider {
            id: id.to_string(),
            display_name: id.to_string(),
            base_url: base_url.to_string(),
            api_key_url: None,
            requires_api_key: true,
            models: Vec::new(),
        }
    }

    #[test]
    fn legacy_provider_id_infers_from_base_url() {
        let providers = vec![
            provider("google-gemini", "https://generativelanguage.googleapis.com/v1beta/openai/"),
            provider("openai", "https://api.openai.com/v1"),
            provider("openrouter", "https://openrouter.ai/api/v1"),
            provider("ollama", "http://localhost:11434/v1"),
        ];
        // Empty URL → Gemini (the pre-registry default).
        assert_eq!(legacy_provider_id_from("", &providers), "google-gemini");
        assert_eq!(legacy_provider_id_from("   ", &providers), "google-gemini");
        // Gemini default URL, with/without trailing slash, uppercase.
        assert_eq!(
            legacy_provider_id_from("https://generativelanguage.googleapis.com/v1beta/openai/", &providers),
            "google-gemini"
        );
        assert_eq!(
            legacy_provider_id_from("https://generativelanguage.googleapis.com/v1beta/openai", &providers),
            "google-gemini"
        );
        assert_eq!(
            legacy_provider_id_from("HTTPS://GENERATIVELANGUAGE.GOOGLEAPIS.COM/V1BETA/OPENAI/", &providers),
            "google-gemini"
        );
        // Known registry base URLs map to their providers.
        assert_eq!(legacy_provider_id_from("https://api.openai.com/v1", &providers), "openai");
        assert_eq!(legacy_provider_id_from("https://openrouter.ai/api/v1/", &providers), "openrouter");
        // Unknown non-empty URL → custom.
        assert_eq!(legacy_provider_id_from("http://localhost:1234/v1", &providers), "custom");
    }

    #[test]
    fn parses_delta_and_ignores_unknown_fields() {
        let line = r#"{"id":"x","object":"chat.completion.chunk","created":1,"model":"gpt-x","system_fingerprint":"z","choices":[{"index":0,"logprobs":null,"finish_reason":null,"delta":{"role":"assistant","content":"Hel"}}]}"#;
        match parse_payload(line) {
            Payload::Delta { text, model, .. } => {
                assert_eq!(text, "Hel");
                assert_eq!(model.as_deref(), Some("gpt-x"));
            }
            _ => panic!("expected a delta"),
        }
    }

    #[test]
    fn parse_percent_accepts_and_rejects_ranges() {
        assert_eq!(parse_percent(r#"{"volume":50}"#, "volume"), Some(50));
        assert_eq!(parse_percent(r#"{"volume":99.4}"#, "volume"), Some(99));
        assert_eq!(parse_percent(r#"{"volume":0}"#, "volume"), Some(0));
        assert_eq!(parse_percent(r#"{"volume":100}"#, "volume"), Some(100));
        assert_eq!(parse_percent(r#"{"volume":100.4}"#, "volume"), Some(100));
        assert_eq!(parse_percent(r#"{"volume":-1}"#, "volume"), None);
        assert_eq!(parse_percent(r#"{"volume":101}"#, "volume"), None);
        assert_eq!(parse_percent(r#"{"volume":"50"}"#, "volume"), None);
        assert_eq!(parse_percent("{", "volume"), None);
        assert_eq!(parse_percent(r#"{}"#, "volume"), None);
    }

    #[test]
    fn action_display_labels_use_argument_values() {
        assert_eq!(
            action_display_name("open_application", r#"{"name":"Notepad"}"#),
            "Open application: Notepad"
        );
        assert_eq!(action_display_name("set_volume", r#"{"volume":30}"#), "Set volume to 30%");
        assert_eq!(action_display_name("set_brightness", r#"{"brightness":85}"#), "Set brightness to 85%");
        assert_eq!(action_display_name("open_wifi_panel", "{}"), "Open Wi-Fi panel");
        assert_eq!(action_display_name("open_bluetooth_panel", "{}"), "Open Bluetooth settings");
        assert_eq!(action_display_name("set_volume", "{}"), "Set volume");
        assert_eq!(action_display_name("open_application", "{}"), "Open application: ?");
    }

    #[test]
    fn tool_lists_cover_all_registered_tools() {
        let tools = tools_json();
        let list = tools.as_array().unwrap();
        assert_eq!(list.len(), READ_ONLY_TOOLS.len() + ACTION_TOOLS.len());
        for item in list {
            let name = item["function"]["name"].as_str().unwrap();
            assert!(READ_ONLY_TOOLS.contains(&name) || ACTION_TOOLS.contains(&name));
            assert!(item["function"]["parameters"]["required"].is_null() || item["function"]["parameters"]["required"].is_array());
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
            ..StoredSession::default()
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
                ..StoredSession::default()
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
    fn parses_streamed_tool_call_fragments() {
        let first = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"system_info","arguments":""}}]}}]}"#;
        match parse_payload(first) {
            Payload::Delta { text, tool_calls, .. } => {
                assert!(text.is_empty());
                assert_eq!(tool_calls.len(), 1);
                assert_eq!(tool_calls[0].name, "system_info");
            }
            _ => panic!("expected a tool-call delta"),
        }
        let mut partials: HashMap<usize, (String, String, String)> =
            HashMap::from([(0usize, ("call_1".into(), "system_info".into(), "{\"x\":1".into()))]);
        let done = finalize_tool_calls(&mut partials);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].arguments, "{\"x\":1");
        // A fragment without id or name is never executed.
        partials.insert(1, (String::new(), "ghost".into(), "{}".into()));
        let done = finalize_tool_calls(&mut partials);
        assert_eq!(done.len(), 0);
    }

    #[test]
    fn system_content_composes_prompt_and_context() {
        assert_eq!(compose_system_content(None, false, "w".into(), "c".into()), None);
        assert_eq!(
            compose_system_content(Some("  ".into()), true, String::new(), String::new()),
            None
        );
        assert_eq!(
            compose_system_content(Some("Be terse.".into()), false, String::new(), String::new()).as_deref(),
            Some("Be terse.")
        );
        let with_context =
            compose_system_content(Some("Be terse.".into()), true, "Editor".into(), "hello".into()).unwrap();
        assert!(with_context.starts_with("Be terse.\n\nContext (provided by Canalis):\nActive window title: Editor\nClipboard text:\nhello"));
        // Clipboard is trimmed to CONTEXT_CLIPBOARD_CHARS.
        let long = "x".repeat(2000);
        let composed = compose_system_content(None, true, String::new(), long).unwrap();
        assert_eq!(composed.chars().count(), "Context (provided by Canalis):\nClipboard text:\n".len() + CONTEXT_CLIPBOARD_CHARS + 1);
    }

    #[test]
    fn tool_request_defaults_to_off() {
        let json = r#"{"sessionId":"s","model":"m","baseUrl":"https://x/v1","messages":[]}"#;
        let request: ChatRequest = serde_json::from_str(json).unwrap();
        assert!(!request.enable_tools);
        let json = r#"{"sessionId":"s","model":"m","baseUrl":"https://x/v1","messages":[],"enableTools":true}"#;
        let request: ChatRequest = serde_json::from_str(json).unwrap();
        assert!(request.enable_tools);
    }

    #[test]
    fn status_errors_are_actionable() {
        assert!(status_error(reqwest::StatusCode::UNAUTHORIZED, "").contains("API key"));
        assert!(status_error(reqwest::StatusCode::NOT_FOUND, "").contains("base URL"));
        assert!(status_error(reqwest::StatusCode::BAD_REQUEST, "bad model").contains("bad model"));
    }

    #[test]
    fn strip_html_drops_tags_and_collapses_whitespace() {
        assert_eq!(strip_html("<!doctype html>\n<html><head><title>t</title></head>"), "t");
        assert_eq!(strip_html("  Hello <b>world</b>,\n\n how   are <i>you</i>? "), "Hello world, how are you?");
        assert_eq!(strip_html("a < script >x</script> b"), "a x b");
        assert_eq!(strip_html("plain text"), "plain text");
    }

    #[test]
    fn web_fetch_rejects_bad_arguments_before_fetching() {
        let client = reqwest::Client::new();
        let run = |args: &str| tauri::async_runtime::block_on(tool_web_fetch(args, &client));
        assert_eq!(run("not json"), "web_fetch needs a JSON object with a \"url\" string.");
        assert_eq!(run("{}"), "web_fetch needs a \"url\" string argument.");
        assert_eq!(run(r#"{"url":42}"#), "web_fetch needs a \"url\" string argument.");
        assert_eq!(run(r#"{"url":"  "}"#), "web_fetch needs a \"url\" string argument.");
        assert_eq!(run(r#"{"url":"ftp://example.com"}"#), "web_fetch needs an http:// or https:// URL.");
    }

    #[test]
    fn provider_user_prefixes_id() {
        assert_eq!(provider_user("openai"), "provider:openai");
        assert_eq!(provider_user("google-gemini"), "provider:google-gemini");
    }

    #[test]
    fn registry_parses_and_has_openrouter_models() {
        const JSON: &str = include_str!("../resources/ai_providers.json");
        let registry: ProviderRegistry = serde_json::from_str(JSON).unwrap();
        let by_id = |id: &str| registry.providers.iter().find(|p| p.id == id).unwrap().clone();
        assert_eq!(by_id("ollama").requires_api_key, false);
        assert_eq!(by_id("custom").requires_api_key, false);
        let openrouter = by_id("openrouter");
        assert!(!openrouter.models.is_empty());
        assert!(openrouter.models.iter().any(|m| m.id == "openai/gpt-4o-mini"));
        // gemini-3.5-flash stays first (the default); 3.5-lite and 3.8 exist, and
        // the retired 1.5 ids are gone.
        let gemini = by_id("google-gemini");
        assert_eq!(gemini.models[0].id, "gemini-3.5-flash");
        assert!(gemini.models.iter().any(|m| m.id == "gemini-3.8-flash"));
        assert!(!gemini.models.iter().any(|m| m.id == "gemini-1.5-flash-latest"));
        let ollama = by_id("ollama");
        assert!(ollama.models.iter().any(|m| m.id == "llama3.2"));
    }

    #[test]
    fn provider_requires_api_key_works() {
        assert!(provider_requires_api_key("google-gemini"));
        assert!(provider_requires_api_key("openai"));
        assert!(!provider_requires_api_key("ollama"));
        assert!(!provider_requires_api_key("custom"));
    }
}
