use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::{AppError, ALLOWLIST_HINT};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 65_536;
pub const HELLO_FEATURES: &[&str] = &[];
pub const SESSION_ID_CHARS: usize = 128;

pub const ERROR_VALUES: [&str; 10] = [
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
];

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
}

impl ConnectionStatus {
    pub fn disconnected() -> Self {
        Self {
            state: ConnectionState::Disconnected,
            message: None,
        }
    }

    pub fn connecting() -> Self {
        Self {
            state: ConnectionState::Connecting,
            message: None,
        }
    }

    pub fn connected() -> Self {
        Self {
            state: ConnectionState::Connected,
            message: None,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            state: ConnectionState::Error,
            message: Some(message.into()),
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

pub const MODELS_FEATURE: &str = "models";
pub const MAX_MODEL_PROVIDERS: usize = 100;
pub const MAX_MODELS_PER_PROVIDER: usize = 500;
pub const MAX_MODEL_IDS: usize = 5_000;
pub const MAX_MODEL_PROVIDER_SLUG_CHARS: usize = 128;
pub const MAX_MODEL_PROVIDER_NAME_CHARS: usize = 200;
pub const MAX_MODEL_ID_CHARS: usize = 256;
pub const MAX_MODEL_CURRENT_CHARS: usize = 256;
pub const MAX_MODEL_TOTAL: u64 = 1_000_000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProvider {
    pub slug: String,
    pub name: String,
    pub models: Vec<String>,
    pub total_models: u64,
    pub is_current: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalog {
    pub providers: Vec<ModelProvider>,
    pub current_model: String,
    pub current_provider: String,
}

impl ServerHello {
    pub fn supports_models(&self) -> bool {
        self.features
            .iter()
            .any(|feature| feature == MODELS_FEATURE)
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
    let models = models
        .iter()
        .filter_map(|model| {
            let id = model.as_str()?;
            let length = id.chars().count();
            (1..=MAX_MODEL_ID_CHARS)
                .contains(&length)
                .then(|| id.to_owned())
        })
        .collect();
    Some(ModelProvider {
        slug: slug.to_owned(),
        name: name.to_owned(),
        models,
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

    Ok(ModelCatalog {
        providers,
        current_model: bounded_model_current(response.get("current_model")),
        current_provider: bounded_model_current(response.get("current_provider")),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerFrame {
    Start { session_id: String },
    Delta { content: String },
    Done,
    Error { message: String },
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

fn parse_error_message(line: &str) -> Result<String, AppError> {
    let value: Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server error frame is malformed."))?;
    value
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| AppError::protocol("The server error frame is missing its message."))
}

pub fn parse_server_frame(line: &str) -> Result<ServerFrame, AppError> {
    let kind = frame_type(line)?;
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
        "done" => Ok(ServerFrame::Done),
        "error" => Ok(ServerFrame::Error {
            message: parse_error_message(line)?,
        }),
        other => Err(AppError::protocol(format!(
            "The server sent an unexpected frame type: {other}."
        ))),
    }
}

pub fn serialize_hello(public_key: &str, nonce: &str, signature: &str) -> String {
    let frame = HelloFrame {
        kind: "hello",
        protocol: PROTOCOL_VERSION,
        pubkey: public_key,
        nonce,
        sig: signature,
        features: HELLO_FEATURES,
    };
    format!(
        "{}\n",
        serde_json::to_string(&frame).expect("the hello frame is serializable")
    )
}

pub fn serialize_prompt(session_id: &str, text: &str) -> Result<String, AppError> {
    if !is_valid_session_id(session_id) {
        return Err(AppError::configuration(
            "Invalid session id: use 1-128 letters, digits, dots, underscores, or hyphens without two consecutive dots.",
        ));
    }
    let frame = PromptFrame {
        kind: "prompt",
        session_id,
        text,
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
        _ => "The server returned an unknown error.",
    };
    message.to_owned()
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
            ServerFrame::Done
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
            r#"{"type":"tool","name":"x"}"#,
            r#"{"type":"start"}"#,
            r#"{"type":"delta"}"#,
            r#"{"type":"error"}"#,
            r#"[]"#,
        ] {
            assert!(parse_server_frame(line).is_err(), "{line} must be rejected");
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
        assert_eq!(value["features"], serde_json::json!([]));
    }

    #[test]
    fn enforces_the_prompt_frame_cap() {
        let session = "default";
        let empty = serialize_prompt(session, "").expect("empty prompt");
        let fixed_line = empty.len() - 1;
        let max_text = MAX_FRAME_BYTES - fixed_line;
        assert!(serialize_prompt(session, &"x".repeat(max_text)).is_ok());
        let error = serialize_prompt(session, &"x".repeat(max_text + 1)).expect_err("too large");
        assert!(error.message.contains("prompt is too large"));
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
}
