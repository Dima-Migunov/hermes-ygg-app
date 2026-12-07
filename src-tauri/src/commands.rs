use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{State, WebviewWindow};

use crate::errors::AppError;
use crate::protocol::{is_valid_session_id, ConnectionStatus, ModelCatalog};
use crate::sessions::{SessionSnapshot, SessionSummary};
use crate::state::AppState;
use crate::storage::config::ClientConfig;
use crate::ticket;

const CONFIG_FIELD_LIMIT: usize = 4_096;
const PROMPT_TEXT_LIMIT: usize = 200_000;
const MODEL_ID_LIMIT: usize = 256;
const MODEL_PROVIDER_LIMIT: usize = 128;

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
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSubmissionResult {
    pub request_id: String,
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

pub fn parse_prompt(payload: PromptPayload) -> Result<(String, String), AppError> {
    if !is_valid_session_id(&payload.session_id) {
        return Err(AppError::configuration(
            "Invalid request: the session id is invalid.",
        ));
    }
    if payload.text.trim().is_empty() {
        return Err(AppError::configuration(
            "Invalid request: text cannot be empty.",
        ));
    }
    require_length(&payload.text, "text", PROMPT_TEXT_LIMIT)?;
    Ok((payload.session_id, payload.text))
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
    state.sidecar.start(ticket).await
}

#[tauri::command]
pub async fn connection_disconnect(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    ensure_main_window(&window)?;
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
pub async fn prompt_send(
    window: WebviewWindow,
    state: State<'_, AppState>,
    payload: PromptPayload,
) -> Result<PromptSubmissionResult, AppError> {
    ensure_main_window(&window)?;
    let (session_id, text) = parse_prompt(payload)?;
    let request_id = state.coordinator.send_prompt(&session_id, &text).await?;
    Ok(PromptSubmissionResult { request_id })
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
        return Err(AppError::new(
            crate::errors::ErrorCode::ConnectionClosed,
            "The Yggdrasil connection is not ready. Save a ticket and reconnect.",
        ));
    };
    crate::client::fetch_models(local_port, &state.identity, &session_id).await
}

#[tauri::command]
pub async fn model_select(
    window: WebviewWindow,
    state: State<'_, AppState>,
    session_id: Value,
    model: Value,
    provider: Value,
) -> Result<String, AppError> {
    ensure_main_window(&window)?;
    let session_id = parse_session_id(session_id)?;
    let model = parse_model_id(model)?;
    let provider = parse_model_provider(provider)?;
    state
        .coordinator
        .select_model(&session_id, &model, &provider)
        .await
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
        assert!(parse_prompt(prompt_payload(json!({
            "sessionId": "session-1",
            "text": "hello"
        })))
        .is_ok());
        for value in [
            json!({ "sessionId": "../escape", "text": "hi" }),
            json!({ "sessionId": "session-1", "text": "   " }),
            json!({ "sessionId": "session-1", "text": "x".repeat(PROMPT_TEXT_LIMIT + 1) }),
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
}
