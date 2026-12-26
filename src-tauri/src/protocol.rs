use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::{AppError, ErrorCode, ALLOWLIST_HINT};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 65_536;
pub const MAX_UI_FRAME_BYTES: usize = 262_144;
pub const MAX_TOOL_FRAME_BYTES: usize = 16_384;
pub const MAX_METADATA_BYTES: usize = 4_096;
/// Maximum prompt length in characters, shared by the IPC command and the
/// prompt coordinator.
pub const PROMPT_TEXT_LIMIT: usize = 200_000;
pub const SESSION_ID_CHARS: usize = 128;

pub const MODELS_FEATURE: &str = "models";
pub const MODEL_MODES_FEATURE: &str = "model_modes";
pub const COMMANDS_FEATURE: &str = "commands";
pub const ATTACHMENTS_FEATURE: &str = "attachments";
pub const GENERATIVE_UI_FEATURE: &str = "generative-ui";
pub const UI_CONTROL_FEATURE: &str = "ui-control";
pub const SESSION_DELETE_FEATURE: &str = "session-delete";
pub const FILE_TRANSFER_FEATURE: &str = "file-transfer";
pub const FILE_TRANSFER_BINARY_FEATURE: &str = "file-transfer-binary";
pub const MANAGED_FILES_FEATURE: &str = "managed-files";

pub const CLIENT_FEATURES: &[&str] = &[
    MODELS_FEATURE,
    COMMANDS_FEATURE,
    ATTACHMENTS_FEATURE,
    GENERATIVE_UI_FEATURE,
    UI_CONTROL_FEATURE,
    SESSION_DELETE_FEATURE,
    FILE_TRANSFER_FEATURE,
    FILE_TRANSFER_BINARY_FEATURE,
    MANAGED_FILES_FEATURE,
];

pub const ERROR_VALUES: [&str; 26] = [
    "invalid_prompt",
    "protocol_unsupported",
    "prompt_too_large",
    "unauthorized",
    "rate_limited",
    "too_many_connections",
    "session_busy",
    "response_too_large",
    "timeout",
    "internal_error",
    "command_catalog_unavailable",
    "invalid_attachment",
    "attachment_too_large",
    "attachment_rejected",
    "file_unavailable",
    "session_delete_unavailable",
    "managed_files_unavailable",
    "invalid_path",
    "path_forbidden",
    "not_found",
    "not_a_file",
    "not_a_directory",
    "conflict",
    "directory_not_empty",
    "file_too_large",
    "io_error",
];

pub const MAX_MANAGED_FILE_BYTES: u64 = 100 * 1024 * 1024;
pub const MAX_FILES_FRAME_BYTES: usize = 256 * 1024;
pub const MAX_FILES_LISTING_ENTRIES: usize = 1000;
pub const FILES_STREAM_CHUNK_BYTES: usize = 256 * 1024;
pub const FILES_TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_FILES_PATH_BYTES: usize = 4096;
pub const MAX_UPLOAD_CHUNK_BYTES: usize = 1024 * 1024;

pub const MAX_ATTACHMENTS: usize = 10;
pub const MAX_ATTACHMENT_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_ATTACHMENT_TOTAL_BYTES: u64 = 25 * 1024 * 1024;
pub const ATTACHMENT_CHUNK_BYTES: usize = 36 * 1024;
pub const FILE_DATA_CHUNK_BYTES: usize = 36 * 1024;
pub const MAX_FILE_OFFER_BYTES: u64 = 256 * 1024 * 1024 * 1024;
pub const MAX_FILE_NAME_CHARS: usize = 255;
pub const MAX_FILE_MIME_CHARS: usize = 255;
pub const MAX_FILE_PREVIEW_CHARS: usize = 32768;

pub const UI_TOOL_MODES: [&str; 3] = ["present", "prompt_user", "render_spec"];
pub const UI_RESPONSE_TYPES: [&str; 2] = ["answer", "spec_validation"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppNotice {
    pub level: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_dismiss_ms: Option<u64>,
}

impl AppNotice {
    pub fn warning(message: impl Into<String>) -> Self {
        Self {
            level: "warning".to_owned(),
            message: message.into(),
            auto_dismiss_ms: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub models: bool,
    pub commands: bool,
    pub attachments: bool,
    pub generative_ui: bool,
    pub ui_control: bool,
    pub session_delete: bool,
    pub file_transfer: bool,
    pub file_transfer_binary: bool,
    pub managed_files: bool,
}

impl Capabilities {
    pub fn from_features(features: &[String]) -> Self {
        let has = |name: &str| features.iter().any(|feature| feature == name);
        Self {
            models: has(MODELS_FEATURE),
            commands: has(COMMANDS_FEATURE),
            attachments: has(ATTACHMENTS_FEATURE),
            generative_ui: has(GENERATIVE_UI_FEATURE),
            ui_control: has(UI_CONTROL_FEATURE),
            session_delete: has(SESSION_DELETE_FEATURE),
            file_transfer: has(FILE_TRANSFER_FEATURE),
            file_transfer_binary: has(FILE_TRANSFER_BINARY_FEATURE),
            managed_files: has(MANAGED_FILES_FEATURE),
        }
    }

    pub fn line_cap(&self) -> usize {
        if self.ui_control {
            MAX_UI_FRAME_BYTES
        } else {
            MAX_FRAME_BYTES
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStatus {
    pub state: ConnectionState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtt_ms: Option<u64>,
}

impl ConnectionStatus {
    pub fn disconnected() -> Self {
        Self {
            state: ConnectionState::Disconnected,
            message: None,
            rtt_ms: None,
        }
    }

    pub fn connecting() -> Self {
        Self {
            state: ConnectionState::Connecting,
            message: None,
            rtt_ms: None,
        }
    }

    pub fn connected() -> Self {
        Self {
            state: ConnectionState::Connected,
            message: None,
            rtt_ms: None,
        }
    }

    pub fn connected_with_rtt(rtt_ms: u64) -> Self {
        Self {
            state: ConnectionState::Connected,
            message: None,
            rtt_ms: Some(rtt_ms),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            state: ConnectionState::Error,
            message: Some(message.into()),
            rtt_ms: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub nonce: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHello {
    pub protocol: u32,
    pub features: Vec<String>,
}

pub const MAX_MODEL_PROVIDERS: usize = 100;
pub const MAX_MODELS_PER_PROVIDER: usize = 500;
pub const MAX_MODEL_IDS: usize = 5_000;
pub const MAX_MODEL_PROVIDER_SLUG_CHARS: usize = 128;
pub const MAX_MODEL_PROVIDER_NAME_CHARS: usize = 200;
pub const MAX_MODEL_ID_CHARS: usize = 256;
pub const MAX_MODEL_CURRENT_CHARS: usize = 256;
pub const MAX_MODEL_TOTAL: u64 = 1_000_000;
pub const MAX_MODEL_MODE_NAME_CHARS: usize = 32;
pub const MAX_MODES_PER_MODEL: usize = 8;

pub const MAX_COMMANDS: usize = 200;
pub const MAX_COMMAND_NAME_CHARS: usize = 64;
pub const MAX_COMMAND_DESCRIPTION_CHARS: usize = 300;
pub const MAX_COMMAND_CATEGORY_CHARS: usize = 64;
pub const MAX_COMMAND_ARGS_HINT_CHARS: usize = 512;
pub const MAX_COMMAND_ALIASES: usize = 16;
pub const MAX_COMMAND_SUBCOMMANDS: usize = 64;
pub const COMMAND_ARGUMENT_MODES: [&str; 3] = ["options", "text", "mixed"];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandEntry {
    pub name: String,
    pub description: String,
    pub category: String,
    pub argument_mode: Option<String>,
    pub args_hint: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub subcommands: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandCatalog {
    pub commands: Vec<CommandEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProvider {
    pub slug: String,
    pub name: String,
    pub models: Vec<String>,
    /// Mode names per model id; absent when the gateway provides none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<BTreeMap<String, Vec<String>>>,
    pub total_models: u64,
    pub is_current: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalog {
    pub providers: Vec<ModelProvider>,
    pub current_model: String,
    pub current_provider: String,
    /// The session's current mode; absent when the gateway provides none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_mode: Option<String>,
}

impl ServerHello {
    pub fn supports_models(&self) -> bool {
        self.features
            .iter()
            .any(|feature| feature == MODELS_FEATURE)
    }

    pub fn supports_model_modes(&self) -> bool {
        self.features
            .iter()
            .any(|feature| feature == MODEL_MODES_FEATURE)
    }

    pub fn capabilities(&self) -> Capabilities {
        Capabilities::from_features(&self.features)
    }
}

#[derive(Debug, Serialize)]
struct ModelsFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    session_id: &'a str,
}

pub fn serialize_models_request(session_id: &str) -> Result<String, AppError> {
    if !is_valid_session_id(session_id) {
        return Err(AppError::configuration("Invalid session id."));
    }
    let frame = ModelsFrame {
        kind: "models",
        session_id,
    };
    Ok(format!(
        "{}\n",
        serde_json::to_string(&frame).expect("the models frame is serializable")
    ))
}

fn bounded_model_current(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map(|text| text.chars().take(MAX_MODEL_CURRENT_CHARS).collect())
        .unwrap_or_default()
}

fn parse_model_provider(value: &Value) -> Option<ModelProvider> {
    let record = value.as_object()?;
    let slug = record.get("slug")?.as_str()?;
    let slug_length = slug.chars().count();
    if slug_length == 0 || slug_length > MAX_MODEL_PROVIDER_SLUG_CHARS {
        return None;
    }
    let name = record.get("name")?.as_str()?;
    if name.chars().count() > MAX_MODEL_PROVIDER_NAME_CHARS {
        return None;
    }
    let models = record.get("models")?.as_array()?;
    let total_models = record.get("total_models")?.as_u64()?;
    if total_models > MAX_MODEL_TOTAL {
        return None;
    }
    let is_current = record.get("is_current")?.as_bool()?;
    let models: Vec<String> = models
        .iter()
        .filter_map(|model| {
            let id = model.as_str()?;
            let length = id.chars().count();
            (1..=MAX_MODEL_ID_CHARS)
                .contains(&length)
                .then(|| id.to_owned())
        })
        .collect();
    let modes = record
        .get("modes")
        .and_then(Value::as_object)
        .map(|mapping| {
            let listed: HashSet<&str> = models.iter().map(String::as_str).collect();
            let mut cleaned = BTreeMap::new();
            for (model, names) in mapping {
                if !listed.contains(model.as_str()) {
                    continue;
                }
                let Some(names) = names.as_array() else {
                    continue;
                };
                let cleaned_names: Vec<String> = names
                    .iter()
                    .filter_map(|name| {
                        let text = name.as_str()?;
                        let length = text.chars().count();
                        (1..=MAX_MODEL_MODE_NAME_CHARS)
                            .contains(&length)
                            .then(|| text.to_owned())
                    })
                    .take(MAX_MODES_PER_MODEL)
                    .collect();
                if !cleaned_names.is_empty() {
                    cleaned.insert(model.clone(), cleaned_names);
                }
            }
            cleaned
        })
        .filter(|cleaned| !cleaned.is_empty());
    Some(ModelProvider {
        slug: slug.to_owned(),
        name: name.to_owned(),
        models,
        modes,
        total_models,
        is_current,
    })
}

pub fn parse_model_catalog(line: &str) -> Result<ModelCatalog, AppError> {
    let response: Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server returned an invalid model catalog."))?;
    match response.get("type").and_then(Value::as_str) {
        Some("models") => {}
        Some("error") => {
            let message = response
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("The server could not provide a model catalog.");
            return Err(AppError::new(
                crate::errors::ErrorCode::Server,
                map_server_error(message),
            ));
        }
        _ => {
            return Err(AppError::protocol(
                "The server returned an invalid model catalog.",
            ))
        }
    }
    let rows = response
        .get("providers")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::protocol("The server returned an invalid model catalog."))?;

    let mut providers = Vec::new();
    let mut remaining = MAX_MODEL_IDS;
    for row in rows {
        if providers.len() >= MAX_MODEL_PROVIDERS || remaining == 0 {
            break;
        }
        let Some(mut provider) = parse_model_provider(row) else {
            continue;
        };
        provider
            .models
            .truncate(MAX_MODELS_PER_PROVIDER.min(remaining));
        remaining -= provider.models.len();
        providers.push(provider);
    }

    let current_mode = response
        .get("current_mode")
        .and_then(Value::as_str)
        .map(|text| {
            text.chars()
                .take(MAX_MODEL_MODE_NAME_CHARS)
                .collect::<String>()
        })
        .filter(|text| !text.is_empty());

    Ok(ModelCatalog {
        providers,
        current_model: bounded_model_current(response.get("current_model")),
        current_provider: bounded_model_current(response.get("current_provider")),
        current_mode,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub id: Option<String>,
    pub name: String,
    pub arguments: Value,
    pub truncated: bool,
    pub line_index: i64,
    pub mode: Option<String>,
    pub title: Option<String>,
    pub display: Option<String>,
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolControl {
    pub request_id: String,
    pub tool_call_id: String,
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileRef {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ServerFrame {
    Start {
        session_id: String,
    },
    Delta {
        content: String,
    },
    Tool(ToolCall),
    ToolWait(ToolControl),
    ToolResult(ToolControl),
    FileRef(FileRef),
    Done {
        metadata: Option<Value>,
    },
    Error {
        message: String,
    },
    /// A well-formed frame this client does not recognize; ignored.
    Unknown,
}

#[derive(Debug, Serialize)]
struct HelloFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    protocol: u32,
    pubkey: &'a str,
    nonce: &'a str,
    sig: &'a str,
    features: &'static [&'static str],
}

#[derive(Debug, Serialize)]
struct PromptFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    session_id: &'a str,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    attachments: Option<Vec<AttachmentMeta<'a>>>,
}

#[derive(Debug, Serialize, Clone)]
struct AttachmentMeta<'a> {
    id: &'a str,
    name: &'a str,
    mime: &'a str,
    size: u64,
}

#[derive(Debug, Deserialize)]
struct FrameType {
    #[serde(rename = "type")]
    kind: Option<String>,
}

fn frame_type(line: &str) -> Result<String, AppError> {
    let parsed: Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server sent a frame that is not valid JSON."))?;
    if !parsed.is_object() {
        return Err(AppError::protocol(
            "The server sent a frame that is not a JSON object.",
        ));
    }
    let typed: FrameType = serde_json::from_value(parsed)
        .map_err(|_| AppError::protocol("The server sent a frame without a valid type."))?;
    typed
        .kind
        .ok_or_else(|| AppError::protocol("The server sent a frame without a valid type."))
}

pub fn parse_challenge(line: &str) -> Result<Challenge, AppError> {
    let kind = frame_type(line)?;
    if kind != "challenge" {
        return Err(AppError::protocol(
            "The server did not open the exchange with a challenge.",
        ));
    }
    let value: Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server challenge is malformed."))?;
    let record = value
        .as_object()
        .ok_or_else(|| AppError::protocol("The server challenge is malformed."))?;
    let protocol = record
        .get("protocol")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    if protocol != u64::from(PROTOCOL_VERSION) {
        return Err(AppError::protocol(
            "The server speaks an unsupported protocol version.",
        ));
    }
    let nonce = record
        .get("nonce")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::protocol("The server challenge is missing its nonce."))?;
    if nonce.len() != 64 || !nonce.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(AppError::protocol(
            "The server challenge nonce is not 64 hexadecimal characters.",
        ));
    }
    Ok(Challenge {
        nonce: nonce.to_owned(),
    })
}

pub fn parse_server_hello(line: &str) -> Result<ServerHello, AppError> {
    let kind = frame_type(line)?;
    if kind == "error" {
        let message = parse_error_message(line)?;
        return Err(AppError::new(
            crate::errors::ErrorCode::Server,
            map_server_error(&message),
        ));
    }
    if kind != "hello" {
        return Err(AppError::protocol(
            "The server did not answer the hello with a hello frame.",
        ));
    }
    let value: Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server hello is malformed."))?;
    let record = value
        .as_object()
        .ok_or_else(|| AppError::protocol("The server hello is malformed."))?;
    let protocol = record
        .get("protocol")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    if protocol != u64::from(PROTOCOL_VERSION) {
        return Err(AppError::protocol(
            "The server does not support this client's protocol version.",
        ));
    }
    let features = record
        .get("features")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(ServerHello {
        protocol: protocol as u32,
        features,
    })
}

fn parse_command_entry(value: &Value) -> Option<CommandEntry> {
    let record = value.as_object()?;
    let name = record.get("name")?.as_str()?;
    if name.is_empty() || name.chars().count() > MAX_COMMAND_NAME_CHARS {
        return None;
    }
    let description = record
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let category = record.get("category").and_then(Value::as_str).unwrap_or("");
    let args_hint = record
        .get("args_hint")
        .and_then(Value::as_str)
        .unwrap_or("");
    if description.chars().count() > MAX_COMMAND_DESCRIPTION_CHARS
        || category.chars().count() > MAX_COMMAND_CATEGORY_CHARS
        || args_hint.chars().count() > MAX_COMMAND_ARGS_HINT_CHARS
    {
        return None;
    }
    let argument_mode = match record.get("argument_mode").and_then(Value::as_str) {
        Some(mode) if COMMAND_ARGUMENT_MODES.contains(&mode) => Some(mode.to_owned()),
        Some(_) => return None,
        None => None,
    };
    let names = |key: &str, limit: usize| -> Vec<String> {
        record
            .get(key)
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .take(limit)
                    .filter_map(Value::as_str)
                    .filter(|value| {
                        !value.is_empty() && value.chars().count() <= MAX_COMMAND_NAME_CHARS
                    })
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(CommandEntry {
        name: name.to_owned(),
        description: description.to_owned(),
        category: category.to_owned(),
        argument_mode,
        args_hint: args_hint.to_owned(),
        aliases: names("aliases", MAX_COMMAND_ALIASES),
        subcommands: names("subcommands", MAX_COMMAND_SUBCOMMANDS),
    })
}

pub fn parse_command_catalog(line: &str) -> Result<CommandCatalog, AppError> {
    let response: Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server returned an invalid command catalog."))?;
    match response.get("type").and_then(Value::as_str) {
        Some("commands") => {}
        Some("error") => {
            let message = response
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("The server could not provide a command catalog.");
            return Err(AppError::new(
                crate::errors::ErrorCode::Server,
                map_server_error(message),
            ));
        }
        _ => {
            return Err(AppError::protocol(
                "The server returned an invalid command catalog.",
            ))
        }
    }
    let rows = response
        .get("commands")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::protocol("The server returned an invalid command catalog."))?;
    Ok(CommandCatalog {
        commands: rows
            .iter()
            .take(MAX_COMMANDS)
            .filter_map(parse_command_entry)
            .collect(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileData {
    pub file_id: String,
    pub offset: u64,
    pub data: Vec<u8>,
    pub eof: bool,
}

pub fn parse_file_data(line: &str) -> Result<FileData, AppError> {
    use base64::Engine;
    let response: Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server returned an invalid file chunk."))?;
    if response.get("type").and_then(Value::as_str) == Some("error") {
        let message = response
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("file_unavailable");
        return Err(AppError::new(
            crate::errors::ErrorCode::Server,
            map_server_error(message),
        ));
    }
    if response.get("type").and_then(Value::as_str) != Some("file_data") {
        return Err(AppError::protocol(
            "The server returned an invalid file chunk.",
        ));
    }
    let file_id = response
        .get("file_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 64)
        .ok_or_else(|| AppError::protocol("The file chunk is missing its id."))?;
    let offset = response
        .get("offset")
        .and_then(Value::as_u64)
        .ok_or_else(|| AppError::protocol("The file chunk is missing its offset."))?;
    let encoded = response
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::protocol("The file chunk is missing its data."))?;
    let data = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| AppError::protocol("The file chunk is not valid base64."))?;
    if data.len() > FILE_DATA_CHUNK_BYTES {
        return Err(AppError::protocol("The file chunk is too large."));
    }
    let eof = response
        .get("eof")
        .and_then(Value::as_bool)
        .ok_or_else(|| AppError::protocol("The file chunk is missing its end flag."))?;
    Ok(FileData {
        file_id: file_id.to_owned(),
        offset,
        data,
        eof,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDataStart {
    pub file_id: String,
    pub offset: u64,
    pub size: u64,
    pub remaining: u64,
}

pub fn parse_file_data_start(line: &str) -> Result<FileDataStart, AppError> {
    let invalid = || AppError::protocol("The server returned an invalid file download header.");
    if line.len() > MAX_FRAME_BYTES {
        return Err(invalid());
    }
    let response: Value = serde_json::from_str(line).map_err(|_| invalid())?;
    if response.get("type").and_then(Value::as_str) != Some("file_data_start") {
        return Err(invalid());
    }
    let file_id = response
        .get("file_id")
        .and_then(Value::as_str)
        .filter(|value| is_valid_id(value))
        .ok_or_else(invalid)?;
    let offset = response
        .get("offset")
        .and_then(Value::as_u64)
        .ok_or_else(invalid)?;
    let size = response
        .get("size")
        .and_then(Value::as_u64)
        .ok_or_else(invalid)?;
    let remaining = response
        .get("remaining")
        .and_then(Value::as_u64)
        .ok_or_else(invalid)?;
    if size == 0 || size > MAX_FILE_OFFER_BYTES || remaining == 0 {
        return Err(invalid());
    }
    if size.checked_sub(offset) != Some(remaining) {
        return Err(invalid());
    }
    Ok(FileDataStart {
        file_id: file_id.to_owned(),
        offset,
        size,
        remaining,
    })
}

pub fn parse_delete_response(line: &str) -> Result<bool, AppError> {
    let response: Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server returned an invalid deletion response."))?;
    match response.get("type").and_then(Value::as_str) {
        Some("delete_session") => {
            response
                .get("deleted")
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    AppError::protocol("The server deletion response is missing its result.")
                })
        }
        Some("error") => {
            let message = response
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("The server could not delete the session.");
            let code = if message == "session_busy" {
                crate::errors::ErrorCode::Busy
            } else {
                crate::errors::ErrorCode::Server
            };
            Err(AppError::new(code, map_server_error(message)))
        }
        _ => Err(AppError::protocol(
            "The server returned an invalid deletion response.",
        )),
    }
}

fn parse_error_message(line: &str) -> Result<String, AppError> {
    let value: Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server error frame is malformed."))?;
    value
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| AppError::protocol("The server error frame is missing its message."))
}

fn frame_cap(kind: &str) -> usize {
    match kind {
        "tool" | "tool_wait" | "tool_result" => MAX_UI_FRAME_BYTES,
        _ => MAX_FRAME_BYTES,
    }
}

fn parse_tool(record: &serde_json::Map<String, Value>) -> ServerFrame {
    let Some(name) = record.get("name").and_then(Value::as_str) else {
        return ServerFrame::Unknown;
    };
    if name.is_empty() {
        return ServerFrame::Unknown;
    }
    let Some(arguments) = record.get("arguments") else {
        return ServerFrame::Unknown;
    };
    if !arguments.is_object() {
        return ServerFrame::Unknown;
    }
    let mode = record
        .get("mode")
        .and_then(Value::as_str)
        .filter(|mode| UI_TOOL_MODES.contains(mode))
        .map(str::to_owned);
    ServerFrame::Tool(ToolCall {
        id: record.get("id").and_then(Value::as_str).map(str::to_owned),
        name: name.to_owned(),
        arguments: arguments.clone(),
        truncated: record
            .get("truncated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        line_index: -1,
        mode,
        title: record
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_owned),
        display: record
            .get("display")
            .and_then(Value::as_str)
            .filter(|value| matches!(*value, "inline" | "standalone"))
            .map(str::to_owned),
        request_id: record
            .get("request_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn parse_tool_control(record: &serde_json::Map<String, Value>) -> Option<ToolControl> {
    let request_id = record.get("request_id")?.as_str()?;
    let tool_call_id = record.get("tool_call_id")?.as_str()?;
    let mode = record.get("mode")?.as_str()?;
    if request_id.is_empty() || tool_call_id.is_empty() || !UI_TOOL_MODES.contains(&mode) {
        return None;
    }
    Some(ToolControl {
        request_id: request_id.to_owned(),
        tool_call_id: tool_call_id.to_owned(),
        mode: mode.to_owned(),
    })
}

fn valid_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_FILE_NAME_CHARS
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && !name.chars().any(|character| character.is_control())
}

/// Accepts canonical standard base64 (at most 32768 chars) decoding to JPEG.
pub(crate) fn valid_file_ref_preview(value: &str) -> bool {
    if value.is_empty() || value.len() > MAX_FILE_PREVIEW_CHARS || !value.len().is_multiple_of(4) {
        return false;
    }
    let Ok(decoded) = STANDARD.decode(value) else {
        return false;
    };
    if decoded.is_empty() || STANDARD.encode(&decoded) != value {
        return false;
    }
    decoded.starts_with(&[0xFF, 0xD8, 0xFF])
}

pub fn validate_file_ref(frame: &Value) -> Option<FileRef> {
    let record = frame.as_object()?;
    if record.get("type").and_then(Value::as_str) != Some("file_ref") {
        return None;
    }
    let id = record.get("id")?.as_str()?;
    if !is_valid_id(id) {
        return None;
    }
    let name = record.get("name")?.as_str()?;
    if !valid_file_name(name) {
        return None;
    }
    let mime = record.get("mime")?.as_str()?;
    if mime.is_empty()
        || mime.chars().count() > MAX_FILE_MIME_CHARS
        || mime.chars().any(char::is_control)
    {
        return None;
    }
    let size = record.get("size")?.as_u64()?;
    if size == 0 || size > MAX_FILE_OFFER_BYTES {
        return None;
    }
    let sha256 = record.get("sha256").and_then(Value::as_str);
    if let Some(digest) = sha256 {
        if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
    }
    let preview = record
        .get("preview")
        .and_then(Value::as_str)
        .filter(|value| valid_file_ref_preview(value))
        .map(str::to_owned);
    Some(FileRef {
        id: id.to_owned(),
        name: name.to_owned(),
        mime: mime.to_owned(),
        size,
        sha256: sha256.map(str::to_owned),
        preview,
    })
}

pub fn clean_metadata(metadata: &Value) -> Option<Value> {
    let record = metadata.as_object()?;
    record.get("schema")?.as_i64()?;
    let generated_at = record.get("generated_at")?.as_str()?;
    if !generated_at.ends_with('Z') {
        return None;
    }
    chrono::DateTime::parse_from_rfc3339(generated_at).ok()?;
    record.get("latency_ms")?.as_u64()?;
    let encoded = serde_json::to_vec(metadata).ok()?;
    (encoded.len() <= MAX_METADATA_BYTES).then(|| metadata.clone())
}

pub fn parse_server_frame(line: &str) -> Result<ServerFrame, AppError> {
    let kind = frame_type(line)?;
    if line.len() > frame_cap(&kind) {
        return Err(AppError::protocol(
            "The server sent a frame above the connection's size limit.",
        ));
    }
    let value: Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server frame is malformed."))?;
    let record = value
        .as_object()
        .ok_or_else(|| AppError::protocol("The server frame is malformed."))?;

    match kind.as_str() {
        "start" => {
            let session_id = record
                .get("session_id")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::protocol("The start frame is missing a session id."))?;
            Ok(ServerFrame::Start {
                session_id: session_id.to_owned(),
            })
        }
        "delta" => {
            let content = record
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::protocol("The delta frame is missing its content."))?;
            Ok(ServerFrame::Delta {
                content: content.to_owned(),
            })
        }
        "tool" => {
            let frame = parse_tool(record);
            if matches!(frame, ServerFrame::Tool(ref call) if call.mode.is_none())
                && line.len() > MAX_TOOL_FRAME_BYTES
            {
                return Ok(ServerFrame::Unknown);
            }
            Ok(frame)
        }
        "tool_wait" => Ok(parse_tool_control(record)
            .map(ServerFrame::ToolWait)
            .unwrap_or(ServerFrame::Unknown)),
        "tool_result" => Ok(parse_tool_control(record)
            .map(ServerFrame::ToolResult)
            .unwrap_or(ServerFrame::Unknown)),
        "file_ref" => Ok(validate_file_ref(&value)
            .map(ServerFrame::FileRef)
            .unwrap_or(ServerFrame::Unknown)),
        "done" => Ok(ServerFrame::Done {
            metadata: record.get("metadata").and_then(clean_metadata),
        }),
        "error" => Ok(ServerFrame::Error {
            message: parse_error_message(line)?,
        }),
        _ => Ok(ServerFrame::Unknown),
    }
}

pub fn serialize_hello(public_key: &str, nonce: &str, signature: &str) -> String {
    let frame = HelloFrame {
        kind: "hello",
        protocol: PROTOCOL_VERSION,
        pubkey: public_key,
        nonce,
        sig: signature,
        features: CLIENT_FEATURES,
    };
    format!(
        "{}\n",
        serde_json::to_string(&frame).expect("the hello frame is serializable")
    )
}

pub fn serialize_prompt(session_id: &str, text: &str) -> Result<String, AppError> {
    serialize_prompt_with_attachments(session_id, text, &[])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
}

pub fn validate_attachments(attachments: &[Attachment]) -> Result<(), AppError> {
    if attachments.len() > MAX_ATTACHMENTS {
        return Err(AppError::configuration(
            "Too many attachments: at most 10 files per prompt.",
        ));
    }
    let mut total = 0u64;
    let mut seen = std::collections::HashSet::new();
    for attachment in attachments {
        if !is_valid_id(&attachment.id) || !seen.insert(&attachment.id) {
            return Err(AppError::configuration(
                "Invalid or duplicate attachment id.",
            ));
        }
        if !valid_file_name(&attachment.name) {
            return Err(AppError::configuration("Invalid attachment name."));
        }
        if attachment.mime.is_empty()
            || attachment.mime.chars().count() > MAX_FILE_MIME_CHARS
            || attachment.mime.chars().any(char::is_control)
        {
            return Err(AppError::configuration("Invalid attachment MIME type."));
        }
        if attachment.size == 0 || attachment.size > MAX_ATTACHMENT_BYTES {
            return Err(AppError::configuration(
                "An attachment exceeds the 10 MiB per-file limit.",
            ));
        }
        total = total.saturating_add(attachment.size);
        if total > MAX_ATTACHMENT_TOTAL_BYTES {
            return Err(AppError::configuration(
                "Attachments exceed the 25 MiB total limit.",
            ));
        }
    }
    Ok(())
}

pub fn serialize_prompt_with_attachments(
    session_id: &str,
    text: &str,
    attachments: &[Attachment],
) -> Result<String, AppError> {
    if !is_valid_session_id(session_id) {
        return Err(AppError::configuration(
            "Invalid session id: use 1-128 letters, digits, dots, underscores, or hyphens without two consecutive dots.",
        ));
    }
    validate_attachments(attachments)?;
    if text.is_empty() && attachments.is_empty() {
        return Err(AppError::configuration("The prompt is empty."));
    }
    let frame = PromptFrame {
        kind: "prompt",
        session_id,
        text,
        attachments: (!attachments.is_empty()).then(|| {
            attachments
                .iter()
                .map(|attachment| AttachmentMeta {
                    id: &attachment.id,
                    name: &attachment.name,
                    mime: &attachment.mime,
                    size: attachment.size,
                })
                .collect()
        }),
    };
    let line = serde_json::to_string(&frame)
        .map_err(|_| AppError::configuration("The prompt could not be encoded."))?;
    if line.len() > MAX_FRAME_BYTES {
        return Err(AppError::protocol(format!(
            "The prompt is too large. {}",
            map_server_error("prompt_too_large")
        )));
    }
    Ok(format!("{line}\n"))
}

pub fn serialize_attachment(id: &str, data: &[u8]) -> Result<String, AppError> {
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(data);
    let line = serde_json::json!({
        "type": "attachment",
        "id": id,
        "data": encoded,
    })
    .to_string();
    if line.len() > MAX_FRAME_BYTES {
        return Err(AppError::configuration(
            "The attachment chunk is too large.",
        ));
    }
    Ok(format!("{line}\n"))
}

pub fn serialize_ui_response(
    request_id: &str,
    tool_call_id: &str,
    response_type: &str,
    payload: &Value,
) -> Result<String, AppError> {
    if request_id.is_empty() || tool_call_id.is_empty() {
        return Err(AppError::configuration("The UI response ids are missing."));
    }
    if !UI_RESPONSE_TYPES.contains(&response_type) {
        return Err(AppError::configuration("The UI response type is invalid."));
    }
    if !payload.is_object() {
        return Err(AppError::configuration(
            "The UI response payload must be an object.",
        ));
    }
    let line = serde_json::json!({
        "type": "ui_response",
        "request_id": request_id,
        "tool_call_id": tool_call_id,
        "response_type": response_type,
        "payload": payload,
    })
    .to_string();
    if line.len() > MAX_UI_FRAME_BYTES {
        return Err(AppError::configuration(
            "The UI response exceeds the 256 KiB limit.",
        ));
    }
    Ok(format!("{line}\n"))
}

fn serialize_session_request(kind: &'static str, session_id: &str) -> Result<String, AppError> {
    if !is_valid_session_id(session_id) {
        return Err(AppError::configuration("Invalid session id."));
    }
    Ok(format!(
        "{}\n",
        serde_json::json!({"type": kind, "session_id": session_id})
    ))
}

pub fn serialize_commands_request(session_id: &str) -> Result<String, AppError> {
    serialize_session_request("commands", session_id)
}

pub fn serialize_delete_request(session_id: &str) -> Result<String, AppError> {
    serialize_session_request("delete_session", session_id)
}

pub fn serialize_file_get(file_id: &str, offset: u64) -> Result<String, AppError> {
    if !is_valid_id(file_id) {
        return Err(AppError::configuration("Invalid file id."));
    }
    Ok(format!(
        "{}\n",
        serde_json::json!({"type": "file_get", "file_id": file_id, "offset": offset})
    ))
}

/// Attachment and file ids: 1-64 ASCII alphanumerics, `_` or `-`.
pub fn is_valid_id(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

pub fn is_valid_session_id(session_id: &str) -> bool {
    let length = session_id.len();
    (1..=SESSION_ID_CHARS).contains(&length)
        && !session_id.contains("..")
        && session_id.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' || byte == b'.'
        })
}

pub fn map_server_error(value: &str) -> String {
    let message = match value {
        "invalid_prompt" => {
            "The prompt was rejected as invalid. Enter a non-empty message and try again."
        }
        "protocol_unsupported" => "The server does not support this client's protocol version.",
        "prompt_too_large" => "The prompt is too large. Shorten it and try again.",
        "unauthorized" => {
            return format!("This client is not allowed on the server. {ALLOWLIST_HINT}");
        }
        "rate_limited" => "Too many prompts. Wait a moment and try again.",
        "too_many_connections" => "The server is handling too many connections. Try again shortly.",
        "session_busy" => "A response is already running for this session. Wait for it to finish.",
        "response_too_large" => "The response exceeded the server's size limit.",
        "timeout" => "The server timed out while generating the response.",
        "internal_error" => "The server reported an internal error.",
        "command_catalog_unavailable" => "The server cannot provide slash commands right now.",
        "invalid_attachment" => "The server rejected an attachment.",
        "attachment_too_large" => "The attachments exceed the server's size limit.",
        "attachment_rejected" => {
            "The server could not accept the attachments; the prompt was not sent."
        }
        "file_unavailable" => "The file is no longer available for download.",
        "session_delete_unavailable" => {
            "The server does not support deleting the agent session; it was deleted locally only."
        }
        "managed_files_unavailable" => "File management is not supported by this server.",
        "invalid_path" => "The file path is invalid.",
        "path_forbidden" => "That location is not available.",
        "not_found" => "The file or folder was not found.",
        "not_a_file" => "That item is not a file.",
        "not_a_directory" => "That item is not a folder.",
        "conflict" => "An item with that name already exists.",
        "directory_not_empty" => "The folder is not empty.",
        "file_too_large" => "The file exceeds the 100 MiB limit.",
        "io_error" => "The server could not complete the file operation.",
        _ => "The server returned an unknown error.",
    };
    message.to_owned()
}

// --- Managed files ---------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedFileEntry {
    pub name: String,
    pub path: String,
    pub is_directory: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broken_link: Option<bool>,
    pub size: Option<u64>,
    pub mtime: Option<f64>,
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedFileRoot {
    pub label: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedFileListing {
    pub path: String,
    pub parent: Option<String>,
    pub can_change_path: bool,
    pub roots: Vec<ManagedFileRoot>,
    pub entries: Vec<ManagedFileEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedFileReadStart {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub mime_type: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ManagedFileEntryResult {
    pub path: String,
    pub entry: ManagedFileEntry,
}

pub fn managed_files_unsupported_error() -> AppError {
    AppError::new(
        ErrorCode::Server,
        "File management is not supported by this server.",
    )
}

/// Maps the channel's stable managed-files error values to concise, path-free
/// application errors. Unknown values never echo server text.
pub fn managed_files_error(code: &str) -> AppError {
    match code {
        "managed_files_unavailable" => managed_files_unsupported_error(),
        "invalid_path" => AppError::configuration("The file path is invalid."),
        "path_forbidden" => AppError::new(ErrorCode::Server, "That location is not available."),
        "not_found" => AppError::not_found("The file or folder was not found."),
        "not_a_file" => AppError::new(ErrorCode::Server, "That item is not a file."),
        "not_a_directory" => AppError::new(ErrorCode::Server, "That item is not a folder."),
        "conflict" => AppError::new(ErrorCode::Server, "An item with that name already exists."),
        "directory_not_empty" => AppError::new(ErrorCode::Server, "The folder is not empty."),
        "file_too_large" => AppError::configuration("The file exceeds the 100 MiB limit."),
        "io_error" | "internal_error" => AppError::new(
            ErrorCode::Server,
            "The server could not complete the file operation.",
        ),
        "timeout" => AppError::new(ErrorCode::Timeout, "The file operation timed out."),
        "unauthorized" => AppError::new(
            ErrorCode::Server,
            "The server rejected this client. Verify that it is allowed on the server.",
        ),
        "rate_limited" => AppError::new(ErrorCode::Busy, "The server is busy. Try again shortly."),
        "invalid_prompt" | "prompt_too_large" => {
            AppError::protocol("The server rejected the file request.")
        }
        _ => AppError::new(ErrorCode::Server, "The server rejected the file operation."),
    }
}

pub fn validate_managed_path(path: &str) -> Result<(), AppError> {
    if path.is_empty() || path.len() > MAX_FILES_PATH_BYTES || path.contains('\0') {
        return Err(AppError::configuration(
            "Invalid request: the file path is invalid.",
        ));
    }
    Ok(())
}

fn managed_path_text(value: &Value) -> Option<String> {
    let path = value.as_str()?;
    if path.is_empty() || path.len() > MAX_FILES_PATH_BYTES || path.contains('\0') {
        return None;
    }
    Some(path.to_owned())
}

fn encode_managed_request<T: Serialize>(frame: &T) -> Result<String, AppError> {
    let mut line = serde_json::to_string(frame)
        .map_err(|_| AppError::configuration("The file request could not be encoded."))?;
    if line.len() > MAX_FRAME_BYTES {
        return Err(AppError::configuration(
            "The file request exceeds the 64 KiB line limit.",
        ));
    }
    line.push('\n');
    Ok(line)
}

#[derive(Serialize)]
struct FilesListRequest<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'a str>,
}

#[derive(Serialize)]
struct FilesPathRequest<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    path: &'a str,
}

#[derive(Serialize)]
struct FilesUploadRequest<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    path: &'a str,
    size: u64,
}

#[derive(Serialize)]
struct FilesDeleteRequest<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    path: &'a str,
    recursive: bool,
}

pub fn serialize_files_list_request(path: Option<&str>) -> Result<String, AppError> {
    if let Some(path) = path {
        validate_managed_path(path)?;
    }
    encode_managed_request(&FilesListRequest {
        kind: "files_list",
        path,
    })
}

pub fn serialize_files_read_request(path: &str) -> Result<String, AppError> {
    validate_managed_path(path)?;
    encode_managed_request(&FilesPathRequest {
        kind: "files_read",
        path,
    })
}

pub fn serialize_files_upload_request(path: &str, size: u64) -> Result<String, AppError> {
    validate_managed_path(path)?;
    if size == 0 {
        return Err(AppError::configuration(
            "Invalid request: the upload size is invalid.",
        ));
    }
    if size > MAX_MANAGED_FILE_BYTES {
        return Err(managed_files_error("file_too_large"));
    }
    encode_managed_request(&FilesUploadRequest {
        kind: "files_upload",
        path,
        size,
    })
}

pub fn serialize_files_mkdir_request(path: &str) -> Result<String, AppError> {
    validate_managed_path(path)?;
    encode_managed_request(&FilesPathRequest {
        kind: "files_mkdir",
        path,
    })
}

pub fn serialize_files_delete_request(path: &str, recursive: bool) -> Result<String, AppError> {
    validate_managed_path(path)?;
    encode_managed_request(&FilesDeleteRequest {
        kind: "files_delete",
        path,
        recursive,
    })
}

fn parse_managed_response(
    line: &str,
    limit: usize,
    invalid: &'static str,
) -> Result<Value, AppError> {
    if line.len() > limit {
        return Err(AppError::protocol(format!(
            "A file response line exceeded the {limit}-byte limit."
        )));
    }
    let response: Value = serde_json::from_str(line).map_err(|_| AppError::protocol(invalid))?;
    if !response.is_object() {
        return Err(AppError::protocol(invalid));
    }
    if response.get("type").and_then(Value::as_str) == Some("error") {
        if line.len() > MAX_FRAME_BYTES {
            return Err(AppError::protocol(
                "The server sent an oversized file error frame.",
            ));
        }
        let code = response
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return Err(managed_files_error(code));
    }
    Ok(response)
}

fn field<'a>(
    record: &'a serde_json::Map<String, Value>,
    snake: &str,
    camel: &str,
) -> Option<&'a Value> {
    record.get(snake).or_else(|| record.get(camel))
}

fn parse_managed_root(value: &Value) -> Option<ManagedFileRoot> {
    let record = value.as_object()?;
    let label = record.get("label")?.as_str()?;
    let path = managed_path_text(record.get("path")?)?;
    if label.is_empty() || label.contains('\0') {
        return None;
    }
    Some(ManagedFileRoot {
        label: label.to_owned(),
        path,
    })
}

fn valid_managed_mime(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(|character| character.is_control())
}

fn parse_managed_entry(value: &Value) -> Option<ManagedFileEntry> {
    let record = value.as_object()?;
    let name = record.get("name")?.as_str()?;
    let path = managed_path_text(record.get("path")?)?;
    if name.is_empty() || name.contains('\0') {
        return None;
    }
    let is_directory = field(record, "is_directory", "isDirectory")?.as_bool()?;
    let size = match record.get("size")? {
        Value::Null => None,
        value => Some(value.as_u64()?),
    };
    let mtime = match record.get("mtime")? {
        Value::Null => None,
        value => {
            let number = value.as_f64()?;
            if !number.is_finite() {
                return None;
            }
            Some(number)
        }
    };
    let mime_type = match field(record, "mime_type", "mimeType")? {
        Value::Null => None,
        Value::String(text) if valid_managed_mime(text) => Some(text.to_owned()),
        _ => return None,
    };
    let broken_link = match field(record, "broken_link", "brokenLink") {
        None | Some(Value::Bool(false)) => None,
        Some(Value::Bool(true)) => Some(true),
        Some(_) => return None,
    };
    Some(ManagedFileEntry {
        name: name.to_owned(),
        path,
        is_directory,
        broken_link,
        size,
        mtime,
        mime_type,
    })
}

pub fn parse_files_list_response(line: &str) -> Result<ManagedFileListing, AppError> {
    let invalid = "The server returned an invalid file listing.";
    let response = parse_managed_response(line, MAX_FILES_FRAME_BYTES, invalid)?;
    if response.get("type").and_then(Value::as_str) != Some("files_list") {
        return Err(AppError::protocol(invalid));
    }
    let record = response
        .as_object()
        .ok_or_else(|| AppError::protocol(invalid))?;
    let path = record
        .get("path")
        .and_then(managed_path_text)
        .ok_or_else(|| AppError::protocol(invalid))?;
    let parent = match record
        .get("parent")
        .ok_or_else(|| AppError::protocol(invalid))?
    {
        Value::Null => None,
        value => Some(managed_path_text(value).ok_or_else(|| AppError::protocol(invalid))?),
    };
    let can_change_path = field(record, "can_change_path", "canChangePath")
        .and_then(Value::as_bool)
        .ok_or_else(|| AppError::protocol(invalid))?;
    let raw_roots = record
        .get("roots")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::protocol(invalid))?;
    let roots = raw_roots.iter().filter_map(parse_managed_root).collect();
    let raw_entries = record
        .get("entries")
        .and_then(Value::as_array)
        .ok_or_else(|| AppError::protocol(invalid))?;
    if raw_entries.len() > MAX_FILES_LISTING_ENTRIES {
        return Err(AppError::protocol(
            "The file listing exceeds the 1000-entry limit.",
        ));
    }
    let truncated = match response.get("truncated") {
        None => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => return Err(AppError::protocol(invalid)),
    };
    let entries = raw_entries.iter().filter_map(parse_managed_entry).collect();
    Ok(ManagedFileListing {
        path,
        parent,
        can_change_path,
        roots,
        entries,
        truncated,
    })
}

pub fn parse_files_read_start_response(line: &str) -> Result<ManagedFileReadStart, AppError> {
    let invalid = "The server returned an invalid file header.";
    let response = parse_managed_response(line, MAX_FRAME_BYTES, invalid)?;
    if response.get("type").and_then(Value::as_str) != Some("files_read_start") {
        return Err(AppError::protocol(invalid));
    }
    let path = response
        .get("path")
        .and_then(managed_path_text)
        .ok_or_else(|| AppError::protocol(invalid))?;
    let name = response
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && !value.contains('\0'))
        .map(str::to_owned)
        .ok_or_else(|| AppError::protocol(invalid))?;
    let mime_type = response
        .get("mime_type")
        .and_then(Value::as_str)
        .filter(|value| valid_managed_mime(value))
        .map(str::to_owned)
        .ok_or_else(|| AppError::protocol(invalid))?;
    let size = response
        .get("size")
        .and_then(Value::as_u64)
        .ok_or_else(|| AppError::protocol(invalid))?;
    if size > MAX_MANAGED_FILE_BYTES {
        return Err(managed_files_error("file_too_large"));
    }
    Ok(ManagedFileReadStart {
        path,
        name,
        size,
        mime_type,
    })
}

pub fn parse_files_upload_ready_response(line: &str) -> Result<String, AppError> {
    let invalid = "The server returned an invalid upload response.";
    let response = parse_managed_response(line, MAX_FRAME_BYTES, invalid)?;
    if response.get("type").and_then(Value::as_str) != Some("files_upload_ready") {
        return Err(AppError::protocol(invalid));
    }
    response
        .get("path")
        .and_then(managed_path_text)
        .ok_or_else(|| AppError::protocol(invalid))
}

fn parse_files_entry_result(
    line: &str,
    expected_type: &str,
    invalid: &'static str,
) -> Result<ManagedFileEntryResult, AppError> {
    let response = parse_managed_response(line, MAX_FRAME_BYTES, invalid)?;
    if response.get("type").and_then(Value::as_str) != Some(expected_type) {
        return Err(AppError::protocol(invalid));
    }
    let path = response
        .get("path")
        .and_then(managed_path_text)
        .ok_or_else(|| AppError::protocol(invalid))?;
    let entry = response
        .get("entry")
        .and_then(parse_managed_entry)
        .ok_or_else(|| AppError::protocol(invalid))?;
    Ok(ManagedFileEntryResult { path, entry })
}

pub fn parse_files_upload_response(line: &str) -> Result<ManagedFileEntryResult, AppError> {
    parse_files_entry_result(
        line,
        "files_upload",
        "The server returned an invalid upload response.",
    )
}

pub fn parse_files_mkdir_response(line: &str) -> Result<ManagedFileEntryResult, AppError> {
    parse_files_entry_result(
        line,
        "files_mkdir",
        "The server returned an invalid folder response.",
    )
}

pub fn parse_files_delete_response(line: &str) -> Result<String, AppError> {
    let invalid = "The server returned an invalid deletion response.";
    let response = parse_managed_response(line, MAX_FRAME_BYTES, invalid)?;
    if response.get("type").and_then(Value::as_str) != Some("files_delete") {
        return Err(AppError::protocol(invalid));
    }
    let path = response
        .get("path")
        .and_then(managed_path_text)
        .ok_or_else(|| AppError::protocol(invalid))?;
    match response.get("deleted").and_then(Value::as_bool) {
        Some(true) => Ok(path),
        Some(false) => Err(AppError::protocol(
            "The server did not confirm the deletion.",
        )),
        None => Err(AppError::protocol(invalid)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn parses_a_challenge() {
        let challenge = parse_challenge(&format!(
            r#"{{"type":"challenge","protocol":1,"nonce":"{NONCE}"}}"#
        ))
        .expect("challenge");
        assert_eq!(challenge.nonce, NONCE);
    }

    #[test]
    fn rejects_malformed_challenges() {
        for line in [
            r#"{"type":"hello","protocol":1,"nonce":"00"}"#.to_owned(),
            r#"{"type":"challenge","nonce":"00"}"#.to_owned(),
            r#"{"type":"challenge","protocol":2,"nonce":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#.to_owned(),
            r#"{"type":"challenge","protocol":1,"nonce":"zz"}"#.to_owned(),
            r#"{"type":"challenge","protocol":1}"#.to_owned(),
            "not json".to_owned(),
        ] {
            assert!(parse_challenge(&line).is_err(), "{line} must be rejected");
        }
    }

    #[test]
    fn parses_a_server_hello_and_rejects_other_versions() {
        let hello =
            parse_server_hello(r#"{"type":"hello","protocol":1,"features":[]}"#).expect("hello");
        assert_eq!(hello.protocol, 1);
        assert!(parse_server_hello(r#"{"type":"hello","protocol":2,"features":[]}"#).is_err());
        assert!(parse_server_hello(r#"{"type":"start","session_id":"default"}"#).is_err());
    }

    #[test]
    fn parses_every_server_frame_and_ignores_unknown_fields() {
        assert_eq!(
            parse_server_frame(r#"{"type":"start","session_id":"default","extra":1}"#)
                .expect("start"),
            ServerFrame::Start {
                session_id: "default".to_owned()
            }
        );
        assert_eq!(
            parse_server_frame(r#"{"type":"delta","content":"hi"}"#).expect("delta"),
            ServerFrame::Delta {
                content: "hi".to_owned()
            }
        );
        assert_eq!(
            parse_server_frame(r#"{"type":"done","metadata":{}}"#).expect("done"),
            ServerFrame::Done { metadata: None }
        );
        let metadata = serde_json::json!({
            "schema": 1,
            "generated_at": "2026-12-08T10:00:00.000Z",
            "latency_ms": 5,
            "model": "gpt-5.1"
        });
        assert_eq!(
            parse_server_frame(&format!(r#"{{"type":"done","metadata":{metadata}}}"#))
                .expect("done"),
            ServerFrame::Done {
                metadata: Some(metadata)
            }
        );
        assert_eq!(
            parse_server_frame(r#"{"type":"error","message":"timeout"}"#).expect("error"),
            ServerFrame::Error {
                message: "timeout".to_owned()
            }
        );
    }

    #[test]
    fn rejects_unknown_frame_types_and_bad_fields() {
        for line in [
            r#"{"type":"start"}"#,
            r#"{"type":"delta"}"#,
            r#"{"type":"error"}"#,
            r#"[]"#,
        ] {
            assert!(parse_server_frame(line).is_err(), "{line} must be rejected");
        }
        for line in [
            r#"{"type":"tool","name":"x"}"#,
            r#"{"type":"future-frame","value":1}"#,
        ] {
            assert_eq!(
                parse_server_frame(line).expect("unknown frame"),
                ServerFrame::Unknown,
                "{line} must be ignored"
            );
        }
    }

    #[test]
    fn maps_every_error_value() {
        for value in ERROR_VALUES {
            let message = map_server_error(value);
            assert!(!message.is_empty());
            assert!(!message.contains(value) || value == "timeout");
        }
        assert!(map_server_error("unauthorized").contains("/ygg_allow"));
        assert_eq!(
            map_server_error("something_else"),
            "The server returned an unknown error."
        );
    }

    #[test]
    fn serializes_the_signed_hello_fields() {
        let line = serialize_hello("ab", NONCE, "cd");
        let value: Value = serde_json::from_str(line.trim()).expect("json");
        assert_eq!(value["type"], "hello");
        assert_eq!(value["protocol"], 1);
        assert_eq!(value["pubkey"], "ab");
        assert_eq!(value["nonce"], NONCE);
        assert_eq!(value["sig"], "cd");
        assert_eq!(value["features"], serde_json::json!(CLIENT_FEATURES));
    }

    #[test]
    fn enforces_the_prompt_frame_cap() {
        let session = "default";
        let one = serialize_prompt(session, "x").expect("one-character prompt");
        let fixed_line = one.len() - 2;
        let max_text = MAX_FRAME_BYTES - fixed_line;
        assert!(serialize_prompt(session, &"x".repeat(max_text)).is_ok());
        let error = serialize_prompt(session, &"x".repeat(max_text + 1)).expect_err("too large");
        assert!(error.message.contains("prompt is too large"));
    }

    #[test]
    fn parses_tool_frames_and_normalizes_optional_fields() {
        let frame = parse_server_frame(
            r#"{"type":"tool","id":5,"name":"read_file","arguments":{"path":"/tmp/x"},"truncated":"yes"}"#,
        )
        .expect("tool");
        match frame {
            ServerFrame::Tool(call) => {
                assert_eq!(call.name, "read_file");
                assert_eq!(call.arguments["path"], "/tmp/x");
                assert_eq!(call.id, None);
                assert!(!call.truncated);
                assert_eq!(call.mode, None);
            }
            other => panic!("unexpected frame: {other:?}"),
        }
        let ui = parse_server_frame(
            r#"{"type":"tool","id":"c1","name":"present","arguments":{"components":[]},"mode":"present","title":"Hi","display":"standalone","request_id":"r1"}"#,
        )
        .expect("ui tool");
        assert!(matches!(ui, ServerFrame::Tool(call) if call.mode.as_deref() == Some("present")));
    }

    #[test]
    fn ui_frames_may_exceed_64_kib_but_not_256_kib() {
        let payload = "x".repeat(100 * 1024);
        let line = format!(
            r#"{{"type":"tool_wait","request_id":"r1","tool_call_id":"c1","mode":"prompt_user","pad":"{payload}"}}"#
        );
        assert!(matches!(
            parse_server_frame(&line).expect("ui frame"),
            ServerFrame::ToolWait(_)
        ));
        let oversized = "x".repeat(MAX_UI_FRAME_BYTES);
        let line = format!(
            r#"{{"type":"tool_wait","request_id":"r1","tool_call_id":"c1","mode":"prompt_user","pad":"{oversized}"}}"#
        );
        assert!(parse_server_frame(&line).is_err());
    }

    #[test]
    fn parses_file_offers_and_rejects_unsafe_ones() {
        let digest = "ab".repeat(32);
        let line = format!(
            r#"{{"type":"file_ref","id":"file-1","name":"report.txt","mime":"text/plain","size":11,"sha256":"{digest}"}}"#
        );
        assert!(matches!(
            parse_server_frame(&line).expect("offer"),
            ServerFrame::FileRef(FileRef { size: 11, .. })
        ));
        for bad in [
            r#"{"type":"file_ref","id":"../x","name":"a","mime":"text/plain","size":1}"#,
            r#"{"type":"file_ref","id":"file-1","name":"../a","mime":"text/plain","size":1}"#,
            r#"{"type":"file_ref","id":"file-1","name":"a","mime":"","size":1}"#,
            r#"{"type":"file_ref","id":"file-1","name":"a","mime":"text/plain","size":0}"#,
        ] {
            assert_eq!(
                parse_server_frame(bad).expect("ignored offer"),
                ServerFrame::Unknown
            );
        }
    }

    #[test]
    fn parses_file_offer_previews_and_ignores_invalid_ones() {
        let digest = "ab".repeat(32);
        let preview = "/9j/AA==";
        let valid = serde_json::json!({
            "type": "file_ref",
            "id": "file-1",
            "name": "photo.png",
            "mime": "image/png",
            "size": 11,
            "sha256": digest,
            "preview": preview,
        });
        match parse_server_frame(&valid.to_string()).expect("offer") {
            ServerFrame::FileRef(offer) => {
                assert_eq!(offer.preview.as_deref(), Some(preview));
                assert_eq!(offer.sha256.as_deref(), Some(digest.as_str()));
            }
            other => panic!("unexpected frame: {other:?}"),
        }

        let mut max_raw = vec![0u8; 24576];
        max_raw[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
        let max_preview = STANDARD.encode(&max_raw);
        assert_eq!(max_preview.len(), MAX_FILE_PREVIEW_CHARS);
        let mut max_offer = valid.clone();
        max_offer["preview"] = serde_json::json!(max_preview);
        match parse_server_frame(&max_offer.to_string()).expect("offer") {
            ServerFrame::FileRef(offer) => assert_eq!(offer.preview, Some(max_preview)),
            other => panic!("unexpected frame: {other:?}"),
        }

        let mut oversized_raw = vec![0u8; 24577];
        oversized_raw[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
        let oversized = STANDARD.encode(&oversized_raw);
        assert!(oversized.len() > MAX_FILE_PREVIEW_CHARS);
        let non_jpeg = STANDARD.encode(b"plain text");
        for bad in [
            serde_json::json!(""),
            serde_json::json!("not base64!"),
            serde_json::json!(42),
            serde_json::json!(non_jpeg),
            serde_json::json!(oversized),
        ] {
            let mut offer = valid.clone();
            offer["preview"] = bad;
            match parse_server_frame(&offer.to_string()).expect("offer") {
                ServerFrame::FileRef(parsed) => {
                    assert_eq!(parsed.preview, None);
                    assert_eq!(parsed.id, "file-1");
                    assert_eq!(parsed.sha256.as_deref(), Some(digest.as_str()));
                }
                other => panic!("unexpected frame: {other:?}"),
            }
        }
    }

    #[test]
    fn parses_binary_download_headers_and_rejects_inconsistent_ones() {
        let header = parse_file_data_start(
            r#"{"type":"file_data_start","file_id":"file-1","offset":6,"size":11,"remaining":5}"#,
        )
        .expect("header");
        assert_eq!(header.file_id, "file-1");
        assert_eq!(header.offset, 6);
        assert_eq!(header.size, 11);
        assert_eq!(header.remaining, 5);
        for bad in [
            r#"{"type":"file_data_start","file_id":"file-1","offset":6,"size":11,"remaining":4}"#,
            r#"{"type":"file_data_start","file_id":"file-1","offset":11,"size":11,"remaining":0}"#,
            r#"{"type":"file_data_start","file_id":"file-1","offset":12,"size":11,"remaining":1}"#,
            r#"{"type":"file_data_start","file_id":"file-1","offset":0,"size":0,"remaining":0}"#,
            r#"{"type":"file_data_start","file_id":"../x","offset":0,"size":1,"remaining":1}"#,
            r#"{"type":"file_data_start","file_id":"file-1","offset":0,"size":1}"#,
            r#"{"type":"file_data","file_id":"file-1","offset":0,"size":1,"remaining":1}"#,
            r#"{"type":"error","message":"file_unavailable"}"#,
            "not json",
        ] {
            assert!(parse_file_data_start(bad).is_err(), "{bad}");
        }
        let padded = format!(
            r#"{{"type":"file_data_start","file_id":"file-1","offset":0,"size":1,"remaining":1{}}}"#,
            " ".repeat(MAX_FRAME_BYTES)
        );
        assert!(parse_file_data_start(&padded).is_err());
    }

    #[test]
    fn capabilities_are_intersected_from_features() {
        let hello = ServerHello {
            protocol: 1,
            features: vec![
                "attachments".to_owned(),
                "ui-control".to_owned(),
                "file-transfer".to_owned(),
                "file-transfer-binary".to_owned(),
                "managed-files".to_owned(),
                "future".to_owned(),
            ],
        };
        let caps = hello.capabilities();
        assert!(caps.attachments);
        assert!(caps.ui_control);
        assert!(caps.file_transfer);
        assert!(caps.file_transfer_binary);
        assert!(caps.managed_files);
        assert_eq!(caps.line_cap(), MAX_UI_FRAME_BYTES);
        assert_eq!(Capabilities::from_features(&[]).line_cap(), MAX_FRAME_BYTES);
        assert!(!Capabilities::from_features(&[]).managed_files);
    }

    #[test]
    fn serializes_new_client_frames() {
        let response =
            serialize_ui_response("r1", "c1", "answer", &serde_json::json!({"value": "yes"}))
                .expect("ui response");
        assert!(response.contains(r#""type":"ui_response""#));
        assert!(serialize_ui_response("r1", "c1", "execute", &serde_json::json!({})).is_err());
        assert!(serialize_commands_request("default").is_ok());
        assert!(serialize_delete_request("default").is_ok());
        assert!(serialize_file_get("file-1", 1000).is_ok());
        assert!(serialize_file_get("../x", 0).is_err());
        assert!(serialize_attachment("a1", b"abc")
            .expect("chunk")
            .contains("YWJj"));
    }

    #[test]
    fn attachment_limits_match_the_server() {
        let one = Attachment {
            id: "a1".to_owned(),
            name: "a.txt".to_owned(),
            mime: "text/plain".to_owned(),
            size: 3,
        };
        assert!(validate_attachments(std::slice::from_ref(&one)).is_ok());
        assert!(validate_attachments(&vec![one.clone(); MAX_ATTACHMENTS + 1]).is_err());
        let too_big = Attachment {
            size: MAX_ATTACHMENT_BYTES + 1,
            ..one.clone()
        };
        assert!(validate_attachments(&[too_big]).is_err());
        let mut total = Vec::new();
        for index in 0..3 {
            total.push(Attachment {
                id: format!("a{index}"),
                size: MAX_ATTACHMENT_BYTES,
                ..one.clone()
            });
        }
        assert!(validate_attachments(&total).is_err());
        assert!(serialize_prompt_with_attachments("default", "", &[one]).is_ok());
    }

    #[test]
    fn parses_and_bounds_the_command_catalog() {
        let long_name = "x".repeat(65);
        let catalog = parse_command_catalog(&format!(
            r#"{{"type":"commands","commands":[
                {{"name":"model","description":"Switch model","category":"Core","argument_mode":"text","args_hint":"<model>","aliases":["models"]}},
                {{"name":""}},
                {{"name":"{long_name}"}}
            ]}}"#
        ))
        .expect("catalog");
        assert_eq!(catalog.commands.len(), 1);
        assert_eq!(catalog.commands[0].aliases, vec!["models"]);
        assert!(parse_command_catalog(
            r#"{"type":"error","message":"command_catalog_unavailable"}"#
        )
        .is_err());
    }

    #[test]
    fn parses_session_deletion_responses() {
        assert!(parse_delete_response(
            r#"{"type":"delete_session","session_id":"default","deleted":true}"#
        )
        .expect("deleted"));
        assert!(!parse_delete_response(
            r#"{"type":"delete_session","session_id":"default","deleted":false}"#
        )
        .expect("absent"));
        assert!(parse_delete_response(r#"{"type":"error","message":"session_busy"}"#).is_err());
        assert!(parse_delete_response(r#"{"type":"delete_session"}"#).is_err());
    }

    #[test]
    fn parses_and_bounds_model_modes_and_current_mode() {
        let long = "m".repeat(MAX_MODEL_MODE_NAME_CHARS + 1);
        let mut mode_list: Vec<Value> = vec![
            serde_json::json!("ok"),
            serde_json::json!(""),
            serde_json::json!(3),
            Value::Null,
            serde_json::json!(long),
        ];
        mode_list.extend(std::iter::repeat_n(
            serde_json::json!("x"),
            MAX_MODES_PER_MODEL + 4,
        ));
        let line = serde_json::json!({
            "type": "models",
            "providers": [
                {
                    "slug": "openai",
                    "name": "OpenAI",
                    "models": ["gpt-5.1", "gpt-4"],
                    "total_models": 2,
                    "is_current": true,
                    "modes": {
                        "gpt-5.1": Value::Array(mode_list),
                        "gpt-4": "not-a-list",
                        "ghost": ["sneaky"]
                    }
                }
            ],
            "current_model": "gpt-5.1",
            "current_provider": "openai",
            "current_mode": "thinking"
        })
        .to_string();
        let catalog = parse_model_catalog(&line).expect("catalog");
        let modes = catalog.providers[0].modes.as_ref().expect("modes");
        let expected: Vec<String> = std::iter::once("ok".to_owned())
            .chain(std::iter::repeat_n("x".to_owned(), MAX_MODES_PER_MODEL - 1))
            .collect();
        assert_eq!(modes.get("gpt-5.1"), Some(&expected));
        assert!(!modes.contains_key("gpt-4"));
        assert!(!modes.contains_key("ghost"));
        assert_eq!(catalog.current_mode.as_deref(), Some("thinking"));

        let modeless = r#"{"type":"models","providers":[{"slug":"openai","name":"OpenAI","models":["gpt-5.1"],"total_models":1,"is_current":true}],"current_model":"gpt-5.1","current_provider":"openai"}"#;
        let catalog = parse_model_catalog(modeless).expect("modeless catalog");
        assert_eq!(catalog.providers[0].modes, None);
        assert_eq!(catalog.current_mode, None);
        let serialized = serde_json::to_value(&catalog).expect("serialize");
        assert!(serialized.get("current_mode").is_none());
        assert!(serialized["providers"][0].get("modes").is_none());

        let bounded = serde_json::json!({
            "type": "models",
            "providers": [],
            "current_model": "",
            "current_provider": "",
            "current_mode": "m".repeat(MAX_MODEL_MODE_NAME_CHARS + 5)
        })
        .to_string();
        let catalog = parse_model_catalog(&bounded).expect("bounded catalog");
        assert_eq!(
            catalog
                .current_mode
                .as_deref()
                .map(|mode| mode.chars().count()),
            Some(MAX_MODEL_MODE_NAME_CHARS)
        );

        let ignored =
            serde_json::json!({"type":"models","providers":[],"current_mode": 7}).to_string();
        let catalog = parse_model_catalog(&ignored).expect("ignored mode");
        assert_eq!(catalog.current_mode, None);
    }

    #[test]
    fn validates_session_ids_against_the_channel_pattern() {
        for valid in ["default", "a.b", "ABC_123-xyz", &"a".repeat(128)] {
            assert!(is_valid_session_id(valid), "{valid} must be valid");
        }
        for invalid in ["", "..", "a..b", "a/b", "a b", "a\0b", &"a".repeat(129)] {
            assert!(!is_valid_session_id(invalid), "{invalid:?} must be invalid");
        }
    }

    #[test]
    fn advertises_and_parses_the_managed_files_feature() {
        assert!(CLIENT_FEATURES.contains(&MANAGED_FILES_FEATURE));
        let hello = serialize_hello("ab", NONCE, "cd");
        let value: Value = serde_json::from_str(hello.trim()).expect("json");
        assert!(value["features"]
            .as_array()
            .expect("features")
            .iter()
            .any(|feature| feature == "managed-files"));
        let hello = ServerHello {
            protocol: 1,
            features: vec!["managed-files".to_owned()],
        };
        assert!(hello.capabilities().managed_files);
        assert!(!Capabilities::from_features(&["models".to_owned()]).managed_files);
        assert_eq!(MANAGED_FILES_FEATURE, "managed-files");
        assert_eq!(MAX_MANAGED_FILE_BYTES, 100 * 1024 * 1024);
        assert_eq!(MAX_FILES_FRAME_BYTES, 256 * 1024);
        assert_eq!(MAX_FILES_LISTING_ENTRIES, 1000);
        assert_eq!(FILES_TRANSFER_IDLE_TIMEOUT, Duration::from_secs(30));
        assert_eq!(MAX_FILES_PATH_BYTES, 4096);
    }

    #[test]
    fn serializes_bounded_managed_file_request_lines() {
        assert_eq!(
            serialize_files_list_request(None).expect("list"),
            "{\"type\":\"files_list\"}\n"
        );
        assert_eq!(
            serialize_files_list_request(Some("/home/user")).expect("list path"),
            "{\"type\":\"files_list\",\"path\":\"/home/user\"}\n"
        );
        assert_eq!(
            serialize_files_read_request("/a/b").expect("read"),
            "{\"type\":\"files_read\",\"path\":\"/a/b\"}\n"
        );
        assert_eq!(
            serialize_files_upload_request("/a/b", 5).expect("upload"),
            "{\"type\":\"files_upload\",\"path\":\"/a/b\",\"size\":5}\n"
        );
        assert_eq!(
            serialize_files_mkdir_request("/a/b").expect("mkdir"),
            "{\"type\":\"files_mkdir\",\"path\":\"/a/b\"}\n"
        );
        assert_eq!(
            serialize_files_delete_request("/a/b", true).expect("delete"),
            "{\"type\":\"files_delete\",\"path\":\"/a/b\",\"recursive\":true}\n"
        );
        assert!(serialize_files_list_request(Some(&"x".repeat(MAX_FILES_PATH_BYTES + 1))).is_err());
        assert!(serialize_files_list_request(Some("")).is_err());
        assert!(serialize_files_read_request("bad\0path").is_err());
        assert!(serialize_files_upload_request("/a", 0).is_err());
        assert_eq!(
            serialize_files_upload_request("/a", MAX_MANAGED_FILE_BYTES + 1)
                .expect_err("too large")
                .message,
            "The file exceeds the 100 MiB limit."
        );
        let path = "/".to_owned() + &"a".repeat(MAX_FILES_PATH_BYTES - 1);
        let line = serialize_files_mkdir_request(&path).expect("max path");
        assert!(line.len() - 1 <= MAX_FRAME_BYTES);
        assert_eq!(path.len(), MAX_FILES_PATH_BYTES);
    }

    #[test]
    fn parses_listings_with_ordered_roots_and_drops_malformed_items() {
        let line = r#"{
            "type":"files_list",
            "path":"/home/user",
            "parent":null,
            "can_change_path":true,
            "roots":[
                {"label":"Home","path":"/home/user"},
                {"label":"","path":"/bad"},
                {"label":"Served files","path":"/srv/files","extra":true},
                "nope"
            ],
            "entries":[
                {"name":"docs","path":"/home/user/docs","is_directory":true,"size":null,"mtime":1700000000.0,"mime_type":null},
                {"name":"bad","path":"/home/user/bad","is_directory":"yes","size":1,"mtime":null,"mime_type":null},
                {"name":"report.txt","path":"/home/user/report.txt","is_directory":false,"broken_link":true,"size":5,"mtime":1700000000,"mime_type":"text/plain","ignored":1},
                {"name":"missing","path":"/home/user/missing","is_directory":false},
                {"name":"neg","path":"/home/user/neg","is_directory":false,"size":-1,"mtime":null,"mime_type":null}
            ],
            "truncated":false,
            "future":true
        }"#;
        let listing = parse_files_list_response(line).expect("listing");
        assert_eq!(listing.path, "/home/user");
        assert_eq!(listing.parent, None);
        assert!(listing.can_change_path);
        assert_eq!(
            listing.roots,
            vec![
                ManagedFileRoot {
                    label: "Home".to_owned(),
                    path: "/home/user".to_owned()
                },
                ManagedFileRoot {
                    label: "Served files".to_owned(),
                    path: "/srv/files".to_owned()
                }
            ]
        );
        assert_eq!(listing.entries.len(), 2);
        assert_eq!(listing.entries[0].name, "docs");
        assert_eq!(listing.entries[0].size, None);
        assert_eq!(listing.entries[0].mime_type, None);
        assert_eq!(listing.entries[1].broken_link, Some(true));
        assert_eq!(listing.entries[1].size, Some(5));
        assert_eq!(listing.entries[1].mime_type.as_deref(), Some("text/plain"));
        assert_eq!(listing.truncated, Some(false));

        let serialized = serde_json::to_value(&listing).expect("serialize");
        assert!(serialized.get("canChangePath").is_some());
        assert!(serialized.get("can_change_path").is_none());
        assert_eq!(serialized["entries"][1]["isDirectory"], false);
        assert_eq!(serialized["entries"][1]["brokenLink"], true);
        assert_eq!(serialized["entries"][1]["mimeType"], "text/plain");
        assert_eq!(serialized["entries"][0]["size"], Value::Null);
    }

    #[test]
    fn bounds_and_rejects_malformed_listings() {
        let entries: Vec<Value> = (0..MAX_FILES_LISTING_ENTRIES + 2)
            .map(|index| {
                serde_json::json!({
                    "name": format!("f{index}"),
                    "path": format!("/home/f{index}"),
                    "is_directory": false,
                    "size": 0,
                    "mtime": null,
                    "mime_type": null
                })
            })
            .collect();
        let listing = serde_json::json!({
            "type": "files_list",
            "path": "/home",
            "parent": "/",
            "can_change_path": false,
            "roots": [{"label": "Files", "path": "/home"}],
            "entries": entries
        });
        assert_eq!(
            parse_files_list_response(&listing.to_string())
                .expect_err("over entry bound")
                .code,
            ErrorCode::Protocol
        );

        for invalid in [
            "not json",
            "[]",
            r#"{"type":"delta","content":"x"}"#,
            r#"{"type":"files_list","path":"","parent":null,"can_change_path":true,"roots":[],"entries":[]}"#,
            r#"{"type":"files_list","path":"/a","parent":null,"can_change_path":true,"roots":{},"entries":[]}"#,
            r#"{"type":"files_list","path":"/a","parent":null,"can_change_path":true,"roots":[],"entries":{}}"#,
            r#"{"type":"files_list","path":"/a","can_change_path":true,"roots":[],"entries":[]}"#,
            r#"{"type":"files_list","path":"/a","parent":null,"can_change_path":"yes","roots":[],"entries":[]}"#,
            r#"{"type":"files_list","path":"/a","parent":null,"can_change_path":true,"roots":[],"entries":[],"truncated":"yes"}"#,
        ] {
            assert_eq!(
                parse_files_list_response(invalid).expect_err(invalid).code,
                ErrorCode::Protocol,
                "{invalid}"
            );
        }
        let oversized = format!(
            r#"{{"type":"files_list","path":"/a","parent":null,"can_change_path":true,"roots":[],"entries":[],"x":"{}"}}"#,
            "x".repeat(MAX_FILES_FRAME_BYTES)
        );
        assert_eq!(
            parse_files_list_response(&oversized)
                .expect_err("oversize")
                .code,
            ErrorCode::Protocol
        );
    }

    #[test]
    fn maps_every_stable_managed_files_error_code() {
        let cases = [
            (
                "managed_files_unavailable",
                ErrorCode::Server,
                "File management is not supported by this server.",
            ),
            (
                "invalid_path",
                ErrorCode::Configuration,
                "The file path is invalid.",
            ),
            (
                "path_forbidden",
                ErrorCode::Server,
                "That location is not available.",
            ),
            (
                "not_found",
                ErrorCode::NotFound,
                "The file or folder was not found.",
            ),
            ("not_a_file", ErrorCode::Server, "That item is not a file."),
            (
                "not_a_directory",
                ErrorCode::Server,
                "That item is not a folder.",
            ),
            (
                "conflict",
                ErrorCode::Server,
                "An item with that name already exists.",
            ),
            (
                "directory_not_empty",
                ErrorCode::Server,
                "The folder is not empty.",
            ),
            (
                "file_too_large",
                ErrorCode::Configuration,
                "The file exceeds the 100 MiB limit.",
            ),
            (
                "io_error",
                ErrorCode::Server,
                "The server could not complete the file operation.",
            ),
            (
                "internal_error",
                ErrorCode::Server,
                "The server could not complete the file operation.",
            ),
            (
                "timeout",
                ErrorCode::Timeout,
                "The file operation timed out.",
            ),
            (
                "rate_limited",
                ErrorCode::Busy,
                "The server is busy. Try again shortly.",
            ),
            (
                "invalid_prompt",
                ErrorCode::Protocol,
                "The server rejected the file request.",
            ),
            (
                "prompt_too_large",
                ErrorCode::Protocol,
                "The server rejected the file request.",
            ),
        ];
        for (code, expected_code, expected_message) in cases {
            let error = managed_files_error(code);
            assert_eq!(error.code, expected_code, "{code}");
            assert_eq!(error.message, expected_message, "{code}");
            let frame = serde_json::json!({"type": "error", "message": code});
            let parsed = parse_files_mkdir_response(&frame.to_string()).expect_err(code);
            assert_eq!(parsed.code, expected_code);
            assert_eq!(parsed.message, expected_message);
            assert!(!parsed.message.contains('/'), "no path leaks for {code}");
        }
        let unknown = parse_files_list_response(
            &serde_json::json!({"type":"error","message":"/secret/host/path exploded"}).to_string(),
        )
        .expect_err("unknown");
        assert_eq!(unknown.code, ErrorCode::Server);
        assert_eq!(unknown.message, "The server rejected the file operation.");
    }

    #[test]
    fn parses_read_upload_mkdir_and_delete_responses() {
        let header = parse_files_read_start_response(
            r#"{"type":"files_read_start","path":"/a/b.txt","name":"b.txt","size":5,"mime_type":"text/plain"}"#,
        )
        .expect("header");
        assert_eq!(header.path, "/a/b.txt");
        assert_eq!(header.name, "b.txt");
        assert_eq!(header.size, 5);
        assert_eq!(header.mime_type, "text/plain");
        assert_eq!(
            parse_files_read_start_response(&format!(
                r#"{{"type":"files_read_start","path":"/a","name":"a","size":{},"mime_type":"text/plain"}}"#,
                MAX_MANAGED_FILE_BYTES + 1
            ))
            .expect_err("too large")
            .message,
            "The file exceeds the 100 MiB limit."
        );
        for invalid in [
            r#"{"type":"files_read_start","path":"/a","name":"a","size":-1,"mime_type":"text/plain"}"#,
            r#"{"type":"files_read_start","path":"/a","name":"","size":0,"mime_type":"text/plain"}"#,
            r#"{"type":"files_read_start","path":"/a","name":"a","size":1,"mime_type":""}"#,
            r#"{"type":"files_read_start","path":"/a","name":"a","size":1.5,"mime_type":"text/plain"}"#,
        ] {
            assert_eq!(
                parse_files_read_start_response(invalid)
                    .expect_err(invalid)
                    .code,
                ErrorCode::Protocol
            );
        }
        let huge_header = format!(
            r#"{{"type":"files_read_start","path":"/a","name":"a","size":1,"mime_type":"text/plain","x":"{}"}}"#,
            "x".repeat(MAX_FRAME_BYTES)
        );
        assert_eq!(
            parse_files_read_start_response(&huge_header)
                .expect_err("header over 64 KiB")
                .code,
            ErrorCode::Protocol
        );
        assert_eq!(
            parse_files_upload_ready_response(r#"{"type":"files_upload_ready","path":"/a"}"#)
                .expect("ready"),
            "/a"
        );
        assert!(parse_files_upload_ready_response(r#"{"type":"files_upload_ready"}"#).is_err());

        let entry = r#"{"name":"new.txt","path":"/a/new.txt","is_directory":false,"size":5,"mtime":1,"mime_type":"text/plain"}"#;
        let upload = parse_files_upload_response(&format!(
            r#"{{"type":"files_upload","path":"/a/new.txt","entry":{entry}}}"#
        ))
        .expect("upload");
        assert_eq!(upload.path, "/a/new.txt");
        assert_eq!(upload.entry.size, Some(5));
        let mkdir = parse_files_mkdir_response(&format!(
            r#"{{"type":"files_mkdir","path":"/a/dir","entry":{}}}"#,
            r#"{"name":"dir","path":"/a/dir","is_directory":true,"size":null,"mtime":null,"mime_type":null}"#
        ))
        .expect("mkdir");
        assert_eq!(mkdir.entry.name, "dir");
        assert!(parse_files_upload_response(
            r#"{"type":"files_upload","path":"/a/new.txt","entry":{"name":"x"}}"#
        )
        .is_err());

        assert_eq!(
            parse_files_delete_response(r#"{"type":"files_delete","path":"/a","deleted":true}"#)
                .expect("delete"),
            "/a"
        );
        assert!(parse_files_delete_response(
            r#"{"type":"files_delete","path":"/a","deleted":false}"#
        )
        .is_err());
    }
}
