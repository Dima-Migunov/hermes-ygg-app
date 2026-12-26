use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use tauri::{Manager, State, WebviewWindow};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogResult};
use tauri_plugin_opener::OpenerExt;

use crate::attachments::{self, AttachmentPayload};
use crate::downloads::DownloadState;
use crate::errors::AppError;
use crate::files;
use crate::protocol::{
    is_valid_id, is_valid_session_id, AppNotice, ConnectionStatus, ManagedFileEntry,
    ManagedFileListing, ModelCatalog, MAX_MANAGED_FILE_BYTES, MAX_UPLOAD_CHUNK_BYTES,
    PROMPT_TEXT_LIMIT,
};
use crate::sessions::{SessionSnapshot, SessionSummary};
use crate::state::AppState;
use crate::storage::config::ClientConfig;
use crate::ticket;
use crate::updater::UpdaterState;

const CONFIG_FIELD_LIMIT: usize = 4_096;
const MODEL_ID_LIMIT: usize = 256;
const MODEL_PROVIDER_LIMIT: usize = 128;
const MODEL_MODE_LIMIT: usize = 32;
const CLIPBOARD_TEXT_LIMIT: usize = 1_000_000;
const ATTACHMENT_PREVIEW_LIMIT: usize = crate::protocol::MAX_ATTACHMENT_BYTES as usize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityResponse {
    pub address: String,
    pub public_key: String,
}

/// A field that must be present and is either a string or null.
#[derive(Debug, Default)]
pub struct Present<T> {
    present: bool,
    value: Option<T>,
}

impl<'de, T> Deserialize<'de> for Present<T>
where
    T: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Option::<T>::deserialize(deserializer).map(|value| Present {
            present: true,
            value,
        })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigPayload {
    #[serde(default)]
    ticket: Present<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PromptPayload {
    session_id: String,
    text: String,
    #[serde(default)]
    attachments: Vec<AttachmentPayload>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UiResponsePayload {
    request_id: String,
    tool_call_id: String,
    response_type: String,
    payload: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelPayload {
    session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DownloadTargetPayload {
    file_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSubmissionResult {
    pub request_id: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDeletionResult {
    pub sessions: Vec<SessionSummary>,
    pub active_session: SessionSnapshot,
    pub agent_session_deleted: bool,
}

#[derive(Debug, Serialize)]
pub struct ClipboardImage {
    mime: String,
    data: String,
}

pub fn parse_ui_response(
    payload: UiResponsePayload,
) -> Result<(String, String, String, Value), AppError> {
    require_length(&payload.request_id, "requestId", 128)?;
    require_length(&payload.tool_call_id, "toolCallId", 256)?;
    if payload.request_id.is_empty() || payload.tool_call_id.is_empty() {
        return Err(AppError::configuration(
            "Invalid request: the UI response ids are missing.",
        ));
    }
    if !crate::protocol::UI_RESPONSE_TYPES.contains(&payload.response_type.as_str()) {
        return Err(AppError::configuration(
            "Invalid request: the UI response type is invalid.",
        ));
    }
    crate::protocol::serialize_ui_response(
        &payload.request_id,
        &payload.tool_call_id,
        &payload.response_type,
        &payload.payload,
    )?;
    Ok((
        payload.request_id,
        payload.tool_call_id,
        payload.response_type,
        payload.payload,
    ))
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, AppError> {
    let expected = width as usize * height as usize * 4;
    if width == 0 || height == 0 || rgba.len() != expected {
        return Err(AppError::configuration("The clipboard image is invalid."));
    }
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|_| AppError::internal("The clipboard image could not be encoded."))?;
        writer
            .write_image_data(rgba)
            .map_err(|_| AppError::internal("The clipboard image could not be encoded."))?;
    }
    Ok(output)
}

fn ensure_main_window(window: &WebviewWindow) -> Result<(), AppError> {
    ensure_main_window_label(window.label())
}

pub fn ensure_main_window_label(label: &str) -> Result<(), AppError> {
    if label == "main" {
        Ok(())
    } else {
        Err(AppError::configuration(
            "The IPC request did not come from the application window.",
        ))
    }
}

fn require_length(value: &str, field: &str, maximum: usize) -> Result<(), AppError> {
    if value.chars().count() > maximum {
        return Err(AppError::configuration(format!(
            "Invalid request: {field} exceeds the {maximum}-character limit."
        )));
    }
    Ok(())
}

pub fn parse_config(payload: ConfigPayload) -> Result<ClientConfig, AppError> {
    if !payload.ticket.present {
        return Err(AppError::configuration(
            "Invalid request on config:save: missing field `ticket`",
        ));
    }
    let ticket = payload.ticket.value;
    if let Some(value) = ticket.as_deref() {
        require_length(value, "ticket", CONFIG_FIELD_LIMIT)?;
        if !value.trim().is_empty() {
            ticket::parse(value)?;
        }
    }
    Ok(ClientConfig { ticket })
}

pub fn parse_session_id(value: Value) -> Result<String, AppError> {
    let session_id = value.as_str().ok_or_else(|| {
        AppError::configuration("Invalid request: the session id must be a string.")
    })?;
    if !is_valid_session_id(session_id) {
        return Err(AppError::configuration(
            "Invalid request: the session id is invalid.",
        ));
    }
    Ok(session_id.to_owned())
}

pub fn parse_prompt(
    payload: PromptPayload,
) -> Result<(String, String, Vec<attachments::DecodedAttachment>), AppError> {
    if !is_valid_session_id(&payload.session_id) {
        return Err(AppError::configuration(
            "Invalid request: the session id is invalid.",
        ));
    }
    let attachments = attachments::decode(payload.attachments)?;
    if payload.text.trim().is_empty() && attachments.is_empty() {
        return Err(AppError::configuration(
            "Invalid request: text cannot be empty.",
        ));
    }
    require_length(&payload.text, "text", PROMPT_TEXT_LIMIT)?;
    Ok((payload.session_id, payload.text, attachments))
}

pub fn parse_model_id(value: Value) -> Result<String, AppError> {
    let model = value.as_str().ok_or_else(|| {
        AppError::configuration("Invalid request: the model id must be a string.")
    })?;
    let length = model.chars().count();
    if length == 0
        || length > MODEL_ID_LIMIT
        || model.trim().is_empty()
        || model.chars().any(char::is_control)
    {
        return Err(AppError::configuration(
            "Invalid request: the model id is invalid.",
        ));
    }
    Ok(model.to_owned())
}

pub fn parse_model_provider(value: Value) -> Result<String, AppError> {
    let provider = value.as_str().ok_or_else(|| {
        AppError::configuration("Invalid request: the provider must be a string.")
    })?;
    let valid = !provider.is_empty()
        && provider.chars().count() <= MODEL_PROVIDER_LIMIT
        && !provider
            .chars()
            .any(|character| character.is_control() || character.is_whitespace());
    if !valid {
        return Err(AppError::configuration(
            "Invalid request: the provider slug is invalid.",
        ));
    }
    Ok(provider.to_owned())
}

pub fn parse_model_mode(value: Value) -> Result<Option<String>, AppError> {
    if value.is_null() {
        return Ok(None);
    }
    let mode = value.as_str().ok_or_else(|| {
        AppError::configuration("Invalid request: the model mode must be a string.")
    })?;
    let length = mode.chars().count();
    if length == 0
        || length > MODEL_MODE_LIMIT
        || mode.trim().is_empty()
        || mode.chars().any(char::is_control)
    {
        return Err(AppError::configuration(
            "Invalid request: the model mode is invalid.",
        ));
    }
    Ok(Some(mode.to_owned()))
}

fn parse_attachment_id(value: Value) -> Result<String, AppError> {
    let id = value
        .as_str()
        .ok_or_else(|| AppError::configuration("The attachment id must be a string."))?;
    if !is_valid_id(id) {
        return Err(AppError::configuration("Invalid attachment id."));
    }
    Ok(id.to_owned())
}

fn parse_file_id(payload: DownloadTargetPayload) -> Result<String, AppError> {
    let id = payload.file_id;
    if !is_valid_id(&id) {
        return Err(AppError::configuration("Invalid file id."));
    }
    Ok(id)
}

fn parse_file_path(value: Value) -> Result<String, AppError> {
    let path = value.as_str().ok_or_else(|| {
        AppError::configuration("Invalid request: the file path must be a string.")
    })?;
    crate::protocol::validate_managed_path(path)?;
    Ok(path.to_owned())
}

fn parse_optional_file_path(value: Value) -> Result<Option<String>, AppError> {
    if value.is_null() {
        return Ok(None);
    }
    parse_file_path(value).map(Some)
}

fn parse_file_boolean(value: Value, field: &str) -> Result<bool, AppError> {
    value.as_bool().ok_or_else(|| {
        AppError::configuration(format!("Invalid request: {field} must be a boolean."))
    })
}

fn parse_file_upload_size(value: Value) -> Result<u64, AppError> {
    let size = value.as_u64().ok_or_else(|| {
        AppError::configuration("Invalid request: the upload size must be a positive integer.")
    })?;
    if size == 0 || size > MAX_MANAGED_FILE_BYTES {
        return Err(AppError::configuration(
            "Invalid request: the upload size must be at most 100 MiB.",
        ));
    }
    Ok(size)
}

fn parse_file_upload_id(value: Value) -> Result<String, AppError> {
    let id = value.as_str().ok_or_else(|| {
        AppError::configuration("Invalid request: the upload id must be a string.")
    })?;
    if id.len() > 64 {
        return Err(AppError::configuration(
            "Invalid request: the upload id is invalid.",
        ));
    }
    let parsed = uuid::Uuid::parse_str(id)
        .map_err(|_| AppError::configuration("Invalid request: the upload id is invalid."))?;
    Ok(parsed.to_string())
}

fn parse_file_upload_chunk(value: Value) -> Result<Vec<u8>, AppError> {
    let data = value.as_str().ok_or_else(|| {
        AppError::configuration("Invalid request: the upload chunk must be a string.")
    })?;
    let max_encoded = MAX_UPLOAD_CHUNK_BYTES.div_ceil(3) * 4;
    if data.is_empty() || data.len() > max_encoded {
        return Err(AppError::configuration(
            "Invalid request: the upload chunk is invalid or too large.",
        ));
    }
    let bytes = STANDARD.decode(data).map_err(|_| {
        AppError::configuration("Invalid request: the upload chunk is not valid base64.")
    })?;
    if bytes.is_empty() || bytes.len() > MAX_UPLOAD_CHUNK_BYTES || STANDARD.encode(&bytes) != data {
        return Err(AppError::configuration(
            "Invalid request: the upload chunk is invalid or too large.",
        ));
    }
    Ok(bytes)
}

fn directory_is_writable(directory: &std::path::Path) -> bool {
    if std::fs::create_dir_all(directory).is_err() {
        return false;
    }
    let probe = directory.join(format!(".hermes-write-probe-{}", uuid::Uuid::new_v4()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn resolve_downloads_directory(
    platform_directory: Option<PathBuf>,
    data_dir: &std::path::Path,
) -> Result<PathBuf, AppError> {
    if let Some(directory) = platform_directory {
        if directory_is_writable(&directory) {
            return Ok(directory);
        }
    }
    let directory = data_dir.join("downloads");
    crate::storage::atomic_file::prepare_private_dir(&directory)
        .map_err(|_| AppError::internal("The Downloads folder could not be created."))?;
    Ok(directory)
}

fn managed_downloads_directory(
    app: &tauri::AppHandle,
    data_dir: &std::path::Path,
) -> Result<PathBuf, AppError> {
    resolve_downloads_directory(app.path().download_dir().ok(), data_dir)
}

fn active_session_id(state: &AppState) -> Result<String, AppError> {
    state
        .sessions
        .snapshot_of_active()
        .map(|snapshot| snapshot.session.id)
        .ok_or_else(|| AppError::not_found("There is no active chat."))
}

#[tauri::command]
pub async fn identity_get(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<IdentityResponse, AppError> {
    ensure_main_window(&window)?;
    Ok(IdentityResponse {
        address: state.identity.address().to_owned(),
        public_key: state.identity.public_key().to_owned(),
    })
}

#[tauri::command]
pub async fn config_get(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<ClientConfig, AppError> {
    ensure_main_window(&window)?;
    Ok(state.config())
}

#[tauri::command]
pub async fn config_save(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: ConfigPayload,
) -> Result<ClientConfig, AppError> {
    ensure_main_window(&window)?;
    let parsed = parse_config(payload)?;

    let (previous, saved) = {
        let mut store = state.write_config_store();
        let previous = store.get_cached();
        let saved = store.save(parsed)?;
        (previous, saved)
    };

    if previous.ticket != saved.ticket {
        let ticket = saved.ticket.as_deref().map(ticket::parse).transpose()?;
        state.uploads.clear();
        if let Err(error) = state.sidecar.start(ticket).await {
            state
                .events
                .connection_status(ConnectionStatus::error(error.message));
        }
    }

    Ok(saved)
}

#[tauri::command]
pub async fn connection_status(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<ConnectionStatus, AppError> {
    ensure_main_window(&window)?;
    Ok(state.sidecar.status().await)
}

#[tauri::command]
pub async fn connection_connect(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<ConnectionStatus, AppError> {
    ensure_main_window(&window)?;
    let ticket = state
        .config()
        .ticket
        .as_deref()
        .map(ticket::parse)
        .transpose()?;
    state.uploads.clear();
    state.sidecar.start(ticket).await
}

#[tauri::command]
pub async fn connection_disconnect(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    ensure_main_window(&window)?;
    state.uploads.clear();
    state.sidecar.shutdown().await;
    Ok(())
}

#[tauri::command]
pub async fn sessions_list(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<SessionSummary>, AppError> {
    ensure_main_window(&window)?;
    Ok(state.sessions.list())
}

#[tauri::command]
pub async fn sessions_create(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<SessionSummary, AppError> {
    ensure_main_window(&window)?;
    let session = state.sessions.create()?;
    state.events.history_changed();
    Ok(session)
}

#[tauri::command]
pub async fn sessions_activate(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Value,
) -> Result<SessionSnapshot, AppError> {
    ensure_main_window(&window)?;
    let session_id = parse_session_id(session_id)?;
    let snapshot = state.sessions.activate(&session_id)?;
    state.events.history_changed();
    Ok(snapshot)
}

#[tauri::command]
pub async fn sessions_get(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Value,
) -> Result<SessionSnapshot, AppError> {
    ensure_main_window(&window)?;
    let session_id = parse_session_id(session_id)?;
    state.sessions.get(&session_id)
}

#[tauri::command]
pub async fn sessions_get_active(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<SessionSnapshot, AppError> {
    ensure_main_window(&window)?;
    state
        .sessions
        .snapshot_of_active()
        .ok_or_else(|| AppError::not_found("There is no active chat."))
}

#[tauri::command]
pub async fn prompt_history(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<String>, AppError> {
    ensure_main_window(&window)?;
    let session_id = active_session_id(&state)?;
    state.sessions.prompt_history(&session_id)
}

#[tauri::command]
pub async fn prompt_send(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: PromptPayload,
) -> Result<PromptSubmissionResult, AppError> {
    ensure_main_window(&window)?;
    let (session_id, text, attachments) = parse_prompt(payload)?;
    let request_id = state
        .coordinator
        .send_prompt(&session_id, &text, attachments)
        .await?;
    Ok(PromptSubmissionResult { request_id })
}

#[tauri::command]
pub async fn prompt_cancel(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: Option<CancelPayload>,
) -> Result<bool, AppError> {
    ensure_main_window(&window)?;
    if let Some(payload) = payload {
        if !is_valid_session_id(&payload.session_id) {
            return Err(AppError::configuration(
                "Invalid request: the session id is invalid.",
            ));
        }
    }
    Ok(state.coordinator.cancel())
}

#[tauri::command]
pub async fn prompt_respond(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: UiResponsePayload,
) -> Result<bool, AppError> {
    ensure_main_window(&window)?;
    let (request_id, tool_call_id, response_type, body) = parse_ui_response(payload)?;
    state
        .coordinator
        .respond_ui(&request_id, &tool_call_id, &response_type, body)?;
    Ok(true)
}

#[tauri::command]
pub async fn clipboard_write(
    window: WebviewWindow,
    state: State<'_, AppState>,
    text: Value,
) -> Result<(), AppError> {
    ensure_main_window(&window)?;
    let text = text.as_str().ok_or_else(|| {
        AppError::configuration("Invalid request: the clipboard text must be a string.")
    })?;
    require_length(text, "text", CLIPBOARD_TEXT_LIMIT)?;
    state
        .app
        .clipboard()
        .write_text(text.to_owned())
        .map_err(|error| {
            AppError::internal(format!("The clipboard could not be updated. ({error})"))
        })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RenamePayload {
    session_id: String,
    title: String,
}

fn parse_rename(payload: RenamePayload) -> Result<(String, String), AppError> {
    if !is_valid_session_id(&payload.session_id) {
        return Err(AppError::configuration(
            "Invalid request: the session id is invalid.",
        ));
    }
    let title = payload.title.trim();
    if title.is_empty() || title.chars().count() > crate::sessions::TITLE_LIMIT {
        return Err(AppError::configuration(
            "Invalid request: the title must be 1-60 characters.",
        ));
    }
    Ok((payload.session_id, title.to_owned()))
}

#[tauri::command]
pub async fn sessions_rename(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: RenamePayload,
) -> Result<SessionSummary, AppError> {
    ensure_main_window(&window)?;
    let (session_id, title) = parse_rename(payload)?;
    let summary = state.sessions.rename(&session_id, &title)?;
    state.events.history_changed();
    Ok(summary)
}

#[tauri::command]
pub async fn sessions_delete(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Value,
) -> Result<SessionDeletionResult, AppError> {
    ensure_main_window(&window)?;
    let session_id = parse_session_id(session_id)?;
    if state.coordinator.is_busy() {
        return Err(AppError::new(
            crate::errors::ErrorCode::Busy,
            "A response is already in progress. Stop it before deleting the chat.",
        ));
    }
    let mut agent_deleted = false;
    let mut warning = None;
    if let Some(local_port) = state.sidecar.local_port().await {
        match crate::client::delete_session(local_port, &state.identity, &session_id).await {
            Ok(crate::client::SessionDeleteResult::Deleted) => agent_deleted = true,
            Ok(crate::client::SessionDeleteResult::AlreadyAbsent) => {}
            Ok(crate::client::SessionDeleteResult::Unsupported) => {
                warning = Some(
                    "The server does not support deleting the agent session; it was deleted locally only."
                        .to_owned(),
                );
            }
            Err(error) if error.code == crate::errors::ErrorCode::Busy => return Err(error),
            Err(_) => {
                warning = Some(
                    "The agent session could not be reached; it was deleted locally only."
                        .to_owned(),
                );
            }
        }
    } else {
        warning =
            Some("The server is not connected; the chat was deleted locally only.".to_owned());
    }
    if state.coordinator.is_busy() {
        return Err(AppError::new(
            crate::errors::ErrorCode::Busy,
            "A response is already in progress. Stop it before deleting the chat.",
        ));
    }
    state.sessions.delete(&session_id)?;
    state.events.history_changed();
    if let Some(message) = warning {
        state.events.notice(&AppNotice::warning(message));
    }
    let active_session = state
        .sessions
        .snapshot_of_active()
        .ok_or_else(|| AppError::internal("The active chat could not be restored."))?;
    Ok(SessionDeletionResult {
        sessions: state.sessions.list(),
        active_session,
        agent_session_deleted: agent_deleted,
    })
}

#[tauri::command]
pub async fn attachment_supported(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<bool, AppError> {
    ensure_main_window(&window)?;
    Ok(state.sidecar.capabilities().await.attachments)
}

#[tauri::command]
pub async fn commands_catalog(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<crate::protocol::CommandEntry>, AppError> {
    ensure_main_window(&window)?;
    let session_id = active_session_id(&state)?;
    let Some(port) = state.sidecar.local_port().await else {
        return Err(crate::errors::connection_not_ready());
    };
    if let Some(catalog) = state.catalogs.commands(port) {
        return Ok(catalog.commands);
    }
    let catalog = crate::client::fetch_commands(port, &state.identity, &session_id).await?;
    state.catalogs.store_commands(port, catalog.clone());
    Ok(catalog.commands)
}

#[tauri::command]
pub async fn models_catalog(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Value,
) -> Result<ModelCatalog, AppError> {
    ensure_main_window(&window)?;
    let session_id = parse_session_id(session_id)?;
    let Some(local_port) = state.sidecar.local_port().await else {
        return Err(crate::errors::connection_not_ready());
    };
    if let Some(catalog) = state.catalogs.models(local_port, &session_id) {
        return Ok(catalog);
    }
    let catalog = crate::client::fetch_models(local_port, &state.identity, &session_id).await?;
    state
        .catalogs
        .store_models(local_port, &session_id, catalog.clone());
    Ok(catalog)
}

#[tauri::command]
pub async fn model_select(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Value,
    model: Value,
    provider: Value,
    mode: Value,
) -> Result<String, AppError> {
    ensure_main_window(&window)?;
    let session_id = parse_session_id(session_id)?;
    let model = parse_model_id(model)?;
    let provider = parse_model_provider(provider)?;
    let mode = parse_model_mode(mode)?;
    let reply = state
        .coordinator
        .select_model(&session_id, &model, &provider, mode.as_deref())
        .await?;
    state.catalogs.invalidate_models(&session_id);
    Ok(reply)
}

#[tauri::command]
pub async fn attachment_read(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Value,
    attachment_id: Value,
) -> Result<String, AppError> {
    ensure_main_window(&window)?;
    let session_id = parse_session_id(session_id)?;
    let attachment_id = parse_attachment_id(attachment_id)?;
    let bytes =
        state
            .sessions
            .read_attachment(&session_id, &attachment_id, ATTACHMENT_PREVIEW_LIMIT)?;
    Ok(STANDARD.encode(bytes))
}

#[tauri::command]
pub async fn clipboard_read_image(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Option<ClipboardImage>, AppError> {
    ensure_main_window(&window)?;
    let image = match state.app.clipboard().read_image() {
        Ok(image) => image,
        // The clipboard plugin forwards the platform error as one opaque
        // string; a desktop read that fails means the clipboard holds no image
        // (text or empty), which is not an error for the caller.
        Err(tauri_plugin_clipboard_manager::Error::Clipboard(_)) => return Ok(None),
        Err(error) => {
            return Err(AppError::internal(format!(
                "The clipboard image could not be read. ({error})"
            )))
        }
    };
    let png = encode_png(image.width(), image.height(), image.rgba())?;
    Ok(Some(ClipboardImage {
        mime: "image/png".to_owned(),
        data: STANDARD.encode(png),
    }))
}

#[tauri::command]
pub async fn notices_get(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<AppNotice>, AppError> {
    ensure_main_window(&window)?;
    Ok(state.notices.clone())
}

#[tauri::command]
pub async fn files_list(
    window: WebviewWindow,
    state: State<'_, AppState>,
    path: Value,
) -> Result<ManagedFileListing, AppError> {
    ensure_main_window(&window)?;
    let path = parse_optional_file_path(path)?;
    let Some(local_port) = state.sidecar.local_port().await else {
        return Err(crate::errors::connection_not_ready());
    };
    files::list_managed_files(local_port, &state.identity, path.as_deref()).await
}

#[tauri::command]
pub async fn files_create_directory(
    window: WebviewWindow,
    state: State<'_, AppState>,
    path: Value,
) -> Result<ManagedFileEntry, AppError> {
    ensure_main_window(&window)?;
    let path = parse_file_path(path)?;
    let Some(local_port) = state.sidecar.local_port().await else {
        return Err(crate::errors::connection_not_ready());
    };
    files::create_managed_directory(local_port, &state.identity, &path).await
}

#[tauri::command]
pub async fn files_delete(
    window: WebviewWindow,
    state: State<'_, AppState>,
    path: Value,
    recursive: Value,
) -> Result<(), AppError> {
    ensure_main_window(&window)?;
    let path = parse_file_path(path)?;
    let recursive = parse_file_boolean(recursive, "recursive")?;
    let Some(local_port) = state.sidecar.local_port().await else {
        return Err(crate::errors::connection_not_ready());
    };
    files::delete_managed_path(local_port, &state.identity, &path, recursive).await
}

#[tauri::command]
pub async fn files_download(
    window: WebviewWindow,
    state: State<'_, AppState>,
    path: Value,
) -> Result<String, AppError> {
    ensure_main_window(&window)?;
    let path = parse_file_path(path)?;
    let Some(local_port) = state.sidecar.local_port().await else {
        return Err(crate::errors::connection_not_ready());
    };
    let transfer = files::open_managed_file_read(local_port, &state.identity, &path).await?;
    let directory = managed_downloads_directory(&state.app, &state.data_dir)?;
    files::save_download_transfer(transfer, &directory).await
}

#[tauri::command]
pub async fn files_upload_begin(
    window: WebviewWindow,
    state: State<'_, AppState>,
    path: Value,
    size: Value,
) -> Result<String, AppError> {
    ensure_main_window(&window)?;
    let path = parse_file_path(path)?;
    let size = parse_file_upload_size(size)?;
    let Some(local_port) = state.sidecar.local_port().await else {
        return Err(crate::errors::connection_not_ready());
    };
    files::begin_registered_upload(&state.uploads, local_port, &state.identity, &path, size).await
}

#[tauri::command]
pub async fn files_upload_chunk(
    window: WebviewWindow,
    state: State<'_, AppState>,
    upload_id: Value,
    data: Value,
) -> Result<(), AppError> {
    ensure_main_window(&window)?;
    let upload_id = parse_file_upload_id(upload_id)?;
    let bytes = match parse_file_upload_chunk(data) {
        Ok(bytes) => bytes,
        Err(error) => {
            if let Ok((upload, _)) = state.uploads.take(&upload_id) {
                upload.cancel().await;
            }
            return Err(error);
        }
    };
    let (mut upload, epoch) = state.uploads.take(&upload_id)?;
    if let Err(error) = upload.write_chunk(&bytes).await {
        upload.cancel().await;
        return Err(error);
    }
    state.uploads.restore(upload_id, upload, epoch)
}

#[tauri::command]
pub async fn files_upload_finish(
    window: WebviewWindow,
    state: State<'_, AppState>,
    upload_id: Value,
) -> Result<ManagedFileEntry, AppError> {
    ensure_main_window(&window)?;
    let upload_id = parse_file_upload_id(upload_id)?;
    let (upload, _) = state.uploads.take(&upload_id)?;
    upload.finish().await
}

#[tauri::command]
pub async fn files_upload_cancel(
    window: WebviewWindow,
    state: State<'_, AppState>,
    upload_id: Value,
) -> Result<(), AppError> {
    ensure_main_window(&window)?;
    let upload_id = parse_file_upload_id(upload_id)?;
    let (upload, _) = state.uploads.take(&upload_id)?;
    upload.cancel().await;
    Ok(())
}

#[tauri::command]
pub async fn downloads_list(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<DownloadState>, AppError> {
    ensure_main_window(&window)?;
    Ok(state.downloads.list())
}

#[tauri::command]
pub async fn download_start(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: DownloadTargetPayload,
) -> Result<DownloadState, AppError> {
    ensure_main_window(&window)?;
    let file_id = parse_file_id(payload)?;
    let Some(port) = state.sidecar.local_port().await else {
        return Err(crate::errors::connection_not_ready());
    };
    state.downloads.start(&file_id, port)
}

#[tauri::command]
pub async fn download_pause(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: DownloadTargetPayload,
) -> Result<DownloadState, AppError> {
    ensure_main_window(&window)?;
    let file_id = parse_file_id(payload)?;
    state.downloads.pause(&file_id)
}

#[tauri::command]
pub async fn download_resume(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: DownloadTargetPayload,
) -> Result<DownloadState, AppError> {
    download_start(window, state, payload).await
}

#[tauri::command]
pub async fn download_cancel(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: DownloadTargetPayload,
) -> Result<DownloadState, AppError> {
    ensure_main_window(&window)?;
    let file_id = parse_file_id(payload)?;
    state.downloads.cancel(&file_id)
}

#[tauri::command]
pub async fn download_delete(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: DownloadTargetPayload,
) -> Result<DownloadState, AppError> {
    ensure_main_window(&window)?;
    let file_id = parse_file_id(payload)?;
    state.downloads.delete(&file_id)
}

/// What the user chose in the "open download" dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenTarget {
    Open,
    Reveal,
    Cancelled,
}

/// Maps the dialog answer to one action. An executable download can only be
/// revealed, never opened, so the pattern is a plain decision table.
pub fn open_download_target(executable: bool, choice: &MessageDialogResult) -> OpenTarget {
    match choice {
        MessageDialogResult::Yes if !executable => OpenTarget::Open,
        MessageDialogResult::Ok if executable => OpenTarget::Reveal,
        MessageDialogResult::No => OpenTarget::Reveal,
        MessageDialogResult::Custom(label) if label == "Open" && !executable => OpenTarget::Open,
        MessageDialogResult::Custom(label) if label == "Show in folder" => OpenTarget::Reveal,
        _ => OpenTarget::Cancelled,
    }
}

#[tauri::command]
pub async fn download_open(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: DownloadTargetPayload,
) -> Result<(), AppError> {
    ensure_main_window(&window)?;
    let file_id = parse_file_id(payload)?;
    let path = state.downloads.path_for(&file_id)?;
    let executable = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "exe" | "msi" | "bat" | "cmd" | "sh" | "ps1" | "app" | "dmg" | "deb" | "appimage"
            )
        })
        .unwrap_or(false);
    let choice = state
        .app
        .dialog()
        .message(if executable {
            format!(
                "This file looks like an executable or installer, so the app will not open it.\n\n{}\n\nYou can still show it in its folder if you trust it.",
                path.display()
            )
        } else {
            format!(
                "Open this downloaded file?\n\n{}\n\nOnly open files you trust.",
                path.display()
            )
        })
        .title(if executable {
            "Executable download refused"
        } else {
            "Open downloaded file"
        })
        .buttons(if executable {
            MessageDialogButtons::OkCancelCustom("Show in folder".to_owned(), "Cancel".to_owned())
        } else {
            MessageDialogButtons::YesNoCancelCustom(
                "Open".to_owned(),
                "Show in folder".to_owned(),
                "Cancel".to_owned(),
            )
        })
        .blocking_show_with_result();
    match open_download_target(executable, &choice) {
        OpenTarget::Open => state
            .app
            .opener()
            .open_path(path.to_string_lossy().into_owned(), None::<&str>)
            .map_err(|_| AppError::internal("The downloaded file could not be opened.")),
        OpenTarget::Reveal => state
            .app
            .opener()
            .reveal_item_in_dir(&path)
            .map_err(|_| AppError::internal("The download folder could not be opened.")),
        OpenTarget::Cancelled => Ok(()),
    }
}

#[tauri::command]
pub async fn download_save_as(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: DownloadTargetPayload,
) -> Result<bool, AppError> {
    ensure_main_window(&window)?;
    let file_id = parse_file_id(payload)?;
    let path = state.downloads.path_for(&file_id)?;
    let name = state
        .downloads
        .list()
        .into_iter()
        .find(|state| state.id == file_id)
        .map(|state| state.name)
        .unwrap_or_else(|| "download".to_owned());
    let Some(target) = state
        .app
        .dialog()
        .file()
        .set_file_name(name)
        .blocking_save_file()
    else {
        return Ok(false);
    };
    let target = target
        .into_path()
        .map_err(|_| AppError::configuration("The selected save location is invalid."))?;
    tokio::task::spawn_blocking(move || crate::downloads::save_as(&path, &target))
        .await
        .map_err(|error| AppError::internal(format!("The file copy failed. ({error})")))?
        .map(|()| true)
}

#[tauri::command]
pub async fn download_preview(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: DownloadTargetPayload,
) -> Result<String, AppError> {
    ensure_main_window(&window)?;
    let file_id = parse_file_id(payload)?;
    state.downloads.preview(&file_id)
}

#[tauri::command]
pub async fn updater_check(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<UpdaterState, AppError> {
    ensure_main_window(&window)?;
    Ok(state.updater.check().await)
}

#[tauri::command]
pub async fn updater_install(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<UpdaterState, AppError> {
    ensure_main_window(&window)?;
    Ok(state.updater.install().await)
}

#[tauri::command]
pub async fn updater_restart(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    ensure_main_window(&window)?;
    state.updater.restart().map_err(AppError::internal)
}

#[tauri::command]
pub async fn updater_open_release_page(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    ensure_main_window(&window)?;
    state
        .updater
        .open_release_page()
        .map_err(AppError::internal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::ErrorCode;
    use serde_json::json;

    fn config_payload(value: Value) -> ConfigPayload {
        serde_json::from_value(value).expect("config payload")
    }

    fn prompt_payload(value: Value) -> PromptPayload {
        serde_json::from_value(value).expect("prompt payload")
    }

    const TICKET: &str = "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";

    #[test]
    fn maps_every_open_download_choice() {
        let custom = |label: &str| MessageDialogResult::Custom(label.to_owned());
        // Not executable: Open, reveal, cancel.
        assert_eq!(
            open_download_target(false, &MessageDialogResult::Yes),
            OpenTarget::Open
        );
        assert_eq!(
            open_download_target(false, &custom("Open")),
            OpenTarget::Open
        );
        assert_eq!(
            open_download_target(false, &custom("Show in folder")),
            OpenTarget::Reveal
        );
        assert_eq!(
            open_download_target(false, &custom("Cancel")),
            OpenTarget::Cancelled
        );
        // Executable: the dialog only offers reveal or cancel.
        assert_eq!(
            open_download_target(true, &MessageDialogResult::Ok),
            OpenTarget::Reveal
        );
        assert_eq!(
            open_download_target(true, &custom("Show in folder")),
            OpenTarget::Reveal
        );
        assert_eq!(
            open_download_target(true, &custom("Cancel")),
            OpenTarget::Cancelled
        );
        assert_eq!(
            open_download_target(true, &MessageDialogResult::Yes),
            OpenTarget::Cancelled,
            "an executable download is never opened"
        );
        // A plain No from a non-executable dialog reveals the folder.
        assert_eq!(
            open_download_target(false, &MessageDialogResult::No),
            OpenTarget::Reveal
        );
    }

    #[test]
    fn accepts_only_the_main_window_as_a_caller() {
        ensure_main_window_label("main").expect("main window");
        let error = ensure_main_window_label("secondary").expect_err("other window");
        assert_eq!(error.code, ErrorCode::Configuration);
    }

    #[test]
    fn parses_a_valid_configuration() {
        let config = parse_config(config_payload(json!({ "ticket": TICKET }))).expect("config");
        assert_eq!(config.ticket.as_deref(), Some(TICKET));
        let cleared = parse_config(config_payload(json!({ "ticket": null }))).expect("clear");
        assert_eq!(cleared.ticket, None);
    }

    #[test]
    fn rejects_missing_unknown_and_oversized_configuration_fields() {
        assert!(serde_json::from_value::<ConfigPayload>(json!({})).is_ok());
        assert!(parse_config(config_payload(json!({}))).is_err());
        assert!(serde_json::from_value::<ConfigPayload>(json!({
            "ticket": null,
            "extra": true
        }))
        .is_err());
        assert!(parse_config(config_payload(json!({
            "ticket": "x".repeat(CONFIG_FIELD_LIMIT + 1)
        })))
        .is_err());
    }

    #[test]
    fn rejects_an_invalid_ticket_before_saving() {
        let error = parse_config(config_payload(json!({ "ticket": "ygg://nope" })))
            .expect_err("invalid ticket");
        assert_eq!(error.code, ErrorCode::Ticket);
    }

    #[test]
    fn rejects_malformed_prompts() {
        assert!(serde_json::from_value::<PromptPayload>(json!({ "sessionId": "s" })).is_err());
        assert!(serde_json::from_value::<PromptPayload>(json!({
            "sessionId": "s",
            "text": 5
        }))
        .is_err());
        assert!(serde_json::from_value::<PromptPayload>(json!({
            "sessionId": "s",
            "text": "hi",
            "extra": true
        }))
        .is_err());
    }

    #[test]
    fn validates_prompt_fields_without_side_effects() {
        let (session, text, attachments) = parse_prompt(prompt_payload(json!({
            "sessionId": "session-1",
            "text": "hello"
        })))
        .expect("valid");
        assert_eq!(session, "session-1");
        assert_eq!(text, "hello");
        assert!(attachments.is_empty());
        for value in [
            json!({ "sessionId": "../escape", "text": "hi" }),
            json!({ "sessionId": "session-1", "text": "   " }),
            json!({ "sessionId": "session-1", "text": "x".repeat(PROMPT_TEXT_LIMIT + 1) }),
            json!({
                "sessionId": "session-1",
                "text": "hi",
                "attachments": [{
                    "id": "a1", "kind": "file", "name": "a.txt", "mime": "text/plain",
                    "size": 5, "data": "not base64!"
                }]
            }),
        ] {
            assert_eq!(
                parse_prompt(prompt_payload(value))
                    .expect_err("invalid")
                    .code,
                ErrorCode::Configuration
            );
        }
    }

    #[test]
    fn validates_rename_requests() {
        let valid = serde_json::from_value::<RenamePayload>(json!({
            "sessionId": "session-1",
            "title": "Project X"
        }))
        .expect("payload");
        assert_eq!(
            parse_rename(valid).expect("valid"),
            ("session-1".to_owned(), "Project X".to_owned())
        );
        for value in [
            json!({"sessionId": "../x", "title": "ok"}),
            json!({"sessionId": "session-1", "title": "  "}),
            json!({"sessionId": "session-1", "title": "x".repeat(61)}),
        ] {
            let payload = serde_json::from_value::<RenamePayload>(value).expect("payload");
            assert_eq!(
                parse_rename(payload).expect_err("invalid").code,
                ErrorCode::Configuration
            );
        }
    }

    #[test]
    fn validates_ui_responses_before_sending() {
        let valid = serde_json::from_value::<UiResponsePayload>(json!({
            "requestId": "r1",
            "toolCallId": "c1",
            "responseType": "answer",
            "payload": { "value": "yes" }
        }))
        .expect("payload");
        assert!(parse_ui_response(valid).is_ok());
        for value in [
            json!({"requestId": "", "toolCallId": "c1", "responseType": "answer", "payload": {}}),
            json!({"requestId": "r1", "toolCallId": "", "responseType": "answer", "payload": {}}),
            json!({"requestId": "r1", "toolCallId": "c1", "responseType": "execute", "payload": {}}),
            json!({"requestId": "r1", "toolCallId": "c1", "responseType": "answer", "payload": "no"}),
            json!({"requestId": "r1", "toolCallId": "c1", "responseType": "answer", "payload": { "value": "x".repeat(300_000) }}),
            json!({"requestId": "r1", "toolCallId": "c1", "responseType": "answer", "payload": {}, "extra": 1}),
        ] {
            let payload = serde_json::from_value::<UiResponsePayload>(value);
            if let Ok(payload) = payload {
                assert_eq!(
                    parse_ui_response(payload).expect_err("invalid").code,
                    ErrorCode::Configuration
                );
            }
        }
    }

    #[test]
    fn validates_model_mode_fields() {
        assert_eq!(
            parse_model_mode(json!("thinking")).expect("mode"),
            Some("thinking".to_owned())
        );
        assert_eq!(parse_model_mode(Value::Null).expect("absent mode"), None);
        for value in [
            json!(42),
            json!(""),
            json!("   "),
            json!("bad\nmode"),
            json!("x".repeat(MODEL_MODE_LIMIT + 1)),
        ] {
            assert_eq!(
                parse_model_mode(value).expect_err("invalid mode").code,
                ErrorCode::Configuration
            );
        }
    }

    #[test]
    fn validates_session_ids() {
        for valid in ["default", "0f8fad5b-d9cb-469f-a165-70867728950e", "a_b.c"] {
            assert_eq!(parse_session_id(json!(valid)).expect("valid"), valid);
        }
        for invalid in [json!(42), json!("../escape"), json!("a..b"), json!("")] {
            assert_eq!(
                parse_session_id(invalid).expect_err("invalid").code,
                ErrorCode::Configuration
            );
        }
    }

    #[test]
    fn validates_file_ids() {
        let payload = |value: &str| {
            serde_json::from_value::<DownloadTargetPayload>(json!({ "fileId": value }))
                .expect("payload")
        };
        assert_eq!(parse_file_id(payload("file-1")).expect("valid"), "file-1");
        for invalid in ["../x", "", "a/b"] {
            assert_eq!(
                parse_file_id(payload(invalid)).expect_err("invalid").code,
                ErrorCode::Configuration
            );
        }
    }

    #[test]
    fn validates_managed_file_paths_and_booleans() {
        assert_eq!(parse_file_path(json!("/home/a")).expect("path"), "/home/a");
        assert_eq!(parse_optional_file_path(Value::Null).expect("absent"), None);
        assert_eq!(
            parse_optional_file_path(json!("/home/a")).expect("optional"),
            Some("/home/a".to_owned())
        );
        for invalid in [
            json!(5),
            json!(null),
            json!(""),
            json!("bad\0path"),
            json!("x".repeat(4097)),
        ] {
            assert_eq!(
                parse_file_path(invalid).expect_err("bad path").code,
                ErrorCode::Configuration
            );
        }
        assert!(parse_file_boolean(json!(true), "recursive").expect("bool"));
        assert!(!parse_file_boolean(json!(false), "recursive").expect("bool"));
        for invalid in [json!("yes"), json!(1), Value::Null] {
            assert_eq!(
                parse_file_boolean(invalid, "recursive")
                    .expect_err("bad bool")
                    .code,
                ErrorCode::Configuration
            );
        }
    }

    #[test]
    fn validates_upload_sizes_and_ids() {
        assert_eq!(parse_file_upload_size(json!(1)).expect("one"), 1);
        assert_eq!(
            parse_file_upload_size(json!(MAX_MANAGED_FILE_BYTES)).expect("max"),
            MAX_MANAGED_FILE_BYTES
        );
        for invalid in [
            json!(0),
            json!(-1),
            json!(1.5),
            json!(true),
            json!("5"),
            Value::Null,
            json!(MAX_MANAGED_FILE_BYTES + 1),
        ] {
            assert_eq!(
                parse_file_upload_size(invalid).expect_err("bad size").code,
                ErrorCode::Configuration
            );
        }
        let id = "11111111-1111-4111-8111-111111111111";
        assert_eq!(parse_file_upload_id(json!(id)).expect("id"), id);
        for invalid in [json!(""), json!("not-a-uuid"), json!(5), Value::Null] {
            assert_eq!(
                parse_file_upload_id(invalid).expect_err("bad id").code,
                ErrorCode::Configuration
            );
        }
    }

    #[test]
    fn validates_canonical_upload_chunks_and_unknown_sessions() {
        assert_eq!(
            parse_file_upload_chunk(json!("aGVsbG8=")).expect("chunk"),
            b"hello"
        );
        let max_chunk = vec![0u8; MAX_UPLOAD_CHUNK_BYTES];
        let encoded = STANDARD.encode(&max_chunk);
        assert_eq!(
            parse_file_upload_chunk(json!(encoded))
                .expect("max chunk")
                .len(),
            MAX_UPLOAD_CHUNK_BYTES
        );
        let oversized = STANDARD.encode(vec![0u8; MAX_UPLOAD_CHUNK_BYTES + 1]);
        for invalid in [
            json!(5),
            Value::Null,
            json!(""),
            json!("aGVs bG8="),
            json!("aGVsbG8"),
            json!("aGVsbG8=="),
            json!("aGVsbG8-"),
            json!("AAAA===="),
            json!(oversized),
        ] {
            assert_eq!(
                parse_file_upload_chunk(invalid)
                    .expect_err("bad chunk")
                    .code,
                ErrorCode::Configuration
            );
        }

        let registry = crate::files::UploadRegistry::new();
        let unknown = uuid::Uuid::new_v4().to_string();
        let error = registry.take(&unknown).err().expect("unknown upload");
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(
            error.message,
            "The upload session has expired or was cancelled."
        );
        assert!(registry.is_empty());
    }

    #[test]
    fn resolves_platform_downloads_with_an_app_data_fallback() {
        let data = tempfile::tempdir().expect("data");
        let platform = tempfile::tempdir().expect("platform");
        let chosen = resolve_downloads_directory(Some(platform.path().to_path_buf()), data.path())
            .expect("platform");
        assert_eq!(chosen, platform.path());

        // An unusable platform path (an existing file) falls back to app-data downloads.
        let blocker = data.path().join("not-a-directory");
        std::fs::write(&blocker, b"x").expect("blocker");
        let chosen = resolve_downloads_directory(Some(blocker), data.path()).expect("fallback");
        assert_eq!(chosen, data.path().join("downloads"));
        assert!(chosen.is_dir());

        let chosen = resolve_downloads_directory(None, data.path()).expect("no platform dir");
        assert_eq!(chosen, data.path().join("downloads"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let readonly = tempfile::tempdir().expect("readonly");
            let directory = readonly.path().join("downloads");
            std::fs::create_dir(&directory).expect("downloads dir");
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o555))
                .expect("chmod");
            let chosen = resolve_downloads_directory(Some(directory.clone()), data.path())
                .expect("unwritable fallback");
            assert_eq!(chosen, data.path().join("downloads"));
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755))
                .expect("restore chmod");
        }
    }
}
