use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorCode {
    Busy,
    Timeout,
    Network,
    ConnectionClosed,
    ConnectionRefused,
    Protocol,
    Server,
    Identity,
    Ticket,
    Sidecar,
    Configuration,
    NotFound,
    Internal,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Timeout => "timeout",
            Self::Network => "network",
            Self::ConnectionClosed => "connection-closed",
            Self::ConnectionRefused => "connection-refused",
            Self::Protocol => "protocol",
            Self::Server => "server",
            Self::Identity => "identity",
            Self::Ticket => "ticket",
            Self::Sidecar => "sidecar",
            Self::Configuration => "configuration",
            Self::NotFound => "not-found",
            Self::Internal => "internal",
        }
    }
}

pub const ALLOWLIST_HINT: &str = "If the operator has not allowed this client yet, copy the client public key from Settings and run /ygg_allow <public key> on the Hermes host.";

#[derive(Debug, Clone, Serialize)]
pub struct AppError {
    pub code: ErrorCode,
    pub message: String,
}

impl AppError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn configuration(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Configuration, message)
    }

    pub fn identity(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Identity, message)
    }

    pub fn ticket(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Ticket, message)
    }

    pub fn sidecar(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Sidecar, message)
    }

    pub fn protocol(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Protocol, message)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Timeout, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

/// The one wording for "no local Yggdrasil mapping is ready yet", shared by
/// every command that needs the sidecar port.
pub fn connection_not_ready() -> AppError {
    AppError::new(
        ErrorCode::ConnectionClosed,
        "The Yggdrasil connection is not ready. Save a ticket and reconnect.",
    )
}

pub fn early_close_message() -> String {
    format!("The server closed the connection before sending a response. {ALLOWLIST_HINT}")
}

/// Maps an I/O failure to a user-safe message. The raw detail may carry a path
/// or address, so it is never forwarded to the renderer.
pub fn map_io_error(error: &std::io::Error) -> AppError {
    match error.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => AppError::timeout(
            "The connection timed out. Check the ticket and that the Hermes host is online.",
        ),
        std::io::ErrorKind::ConnectionRefused => AppError::new(
            ErrorCode::ConnectionRefused,
            "The Yggdrasil sidecar refused the local connection. Check the ticket and restart the connection.",
        ),
        std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::UnexpectedEof
        | std::io::ErrorKind::BrokenPipe => AppError::new(
            ErrorCode::ConnectionClosed,
            "The connection to the server was closed before the turn finished.",
        ),
        _ => AppError::new(
            ErrorCode::Network,
            "The server could not be reached over Yggdrasil. Check the ticket and your network.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_code_keeps_its_documented_wire_string() {
        let expected = [
            (ErrorCode::Busy, "busy"),
            (ErrorCode::Timeout, "timeout"),
            (ErrorCode::Network, "network"),
            (ErrorCode::ConnectionClosed, "connection-closed"),
            (ErrorCode::ConnectionRefused, "connection-refused"),
            (ErrorCode::Protocol, "protocol"),
            (ErrorCode::Server, "server"),
            (ErrorCode::Identity, "identity"),
            (ErrorCode::Ticket, "ticket"),
            (ErrorCode::Sidecar, "sidecar"),
            (ErrorCode::Configuration, "configuration"),
            (ErrorCode::NotFound, "not-found"),
            (ErrorCode::Internal, "internal"),
        ];

        for (code, wire) in expected {
            assert_eq!(code.as_str(), wire);
            assert_eq!(
                serde_json::to_value(code).expect("serialize"),
                serde_json::Value::String(wire.to_owned())
            );
        }
    }

    #[test]
    fn io_errors_map_to_stable_user_messages() {
        let cases = [
            (
                std::io::Error::from(std::io::ErrorKind::TimedOut),
                ErrorCode::Timeout,
            ),
            (
                std::io::Error::from(std::io::ErrorKind::ConnectionRefused),
                ErrorCode::ConnectionRefused,
            ),
            (
                std::io::Error::from(std::io::ErrorKind::UnexpectedEof),
                ErrorCode::ConnectionClosed,
            ),
            (
                std::io::Error::from(std::io::ErrorKind::Other),
                ErrorCode::Network,
            ),
        ];
        for (error, code) in cases {
            assert_eq!(map_io_error(&error).code, code);
        }
    }

    #[test]
    fn user_messages_never_echo_secret_material() {
        let error = map_io_error(&std::io::Error::from(std::io::ErrorKind::Other));
        assert!(!error.message.contains("ygg.key"));
        assert!(!error.message.contains('/'));
        assert!(error.message.len() < 240);
    }
}
