use std::collections::VecDeque;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::errors::{early_close_message, map_io_error, AppError, ErrorCode};
use crate::identity::Identity;
use crate::line_decoder::LineDecoder;
use crate::protocol::{
    is_valid_session_id, map_server_error, parse_challenge, parse_model_catalog,
    parse_server_frame, parse_server_hello, serialize_hello, serialize_models_request,
    serialize_prompt, ModelCatalog, ServerFrame,
};

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
pub const TURN_TIMEOUT: Duration = Duration::from_secs(660);

#[derive(Clone, Copy, Debug)]
pub struct ExchangeTimeouts {
    pub handshake: Duration,
    pub turn: Duration,
}

impl Default for ExchangeTimeouts {
    fn default() -> Self {
        Self {
            handshake: HANDSHAKE_TIMEOUT,
            turn: TURN_TIMEOUT,
        }
    }
}

/// Runs one protocol-1 exchange over a fresh TCP connection to the local
/// yggstack mapping. The callback receives each response frame in order.
pub async fn run_exchange(
    local_port: u16,
    identity: &Identity,
    session_id: &str,
    text: &str,
    on_frame: impl FnMut(ServerFrame),
) -> Result<(), AppError> {
    run_exchange_with(
        local_port,
        identity,
        session_id,
        text,
        ExchangeTimeouts::default(),
        on_frame,
    )
    .await
}

pub async fn run_exchange_with(
    local_port: u16,
    identity: &Identity,
    session_id: &str,
    text: &str,
    timeouts: ExchangeTimeouts,
    mut on_frame: impl FnMut(ServerFrame),
) -> Result<(), AppError> {
    if !is_valid_session_id(session_id) {
        return Err(AppError::configuration("Invalid session id."));
    }
    let prompt = serialize_prompt(session_id, text)?;

    let stream = timeout_io(
        timeouts.handshake,
        TcpStream::connect(("127.0.0.1", local_port)),
        "The Yggdrasil local connection timed out.",
    )
    .await?;
    let (reader, mut writer) = stream.into_split();
    let mut frames = FrameReader::new(reader);

    let challenge_line = frames
        .next(
            timeouts.handshake,
            "The server did not send a challenge in time.",
        )
        .await?;
    let challenge = parse_challenge(&challenge_line)?;
    let signature = identity.sign_hello(&challenge.nonce);
    let hello = serialize_hello(identity.public_key(), &challenge.nonce, &signature);
    write_line(&mut writer, &hello, timeouts.handshake).await?;

    let hello_line = frames
        .next(
            timeouts.handshake,
            "The server did not answer the hello in time.",
        )
        .await?;
    parse_server_hello(&hello_line)?;

    write_line(&mut writer, &prompt, timeouts.handshake).await?;

    let deadline = tokio::time::Instant::now() + timeouts.turn;
    let mut started = false;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(AppError::timeout(
                "The turn timed out before the server finished the response.",
            ));
        }
        let line = frames.next(remaining, "The turn timed out.").await?;
        match parse_server_frame(&line)? {
            ServerFrame::Start {
                session_id: received,
            } => {
                if started {
                    return Err(AppError::protocol(
                        "The server sent more than one start frame.",
                    ));
                }
                if received != session_id {
                    return Err(AppError::protocol(
                        "The server answered for a different session.",
                    ));
                }
                started = true;
                on_frame(ServerFrame::Start {
                    session_id: received,
                });
            }
            ServerFrame::Delta { content } => {
                if !started {
                    return Err(AppError::protocol(
                        "The server sent response content before the start frame.",
                    ));
                }
                on_frame(ServerFrame::Delta { content });
            }
            ServerFrame::Done => {
                if !started {
                    return Err(AppError::protocol(
                        "The server sent a done frame before the start frame.",
                    ));
                }
                on_frame(ServerFrame::Done);
                return Ok(());
            }
            ServerFrame::Error { message } => {
                on_frame(ServerFrame::Error {
                    message: map_server_error(&message),
                });
                return Ok(());
            }
        }
    }
}

pub async fn fetch_models(
    local_port: u16,
    identity: &Identity,
    session_id: &str,
) -> Result<ModelCatalog, AppError> {
    fetch_models_with(
        local_port,
        identity,
        session_id,
        ExchangeTimeouts::default(),
    )
    .await
}

pub async fn fetch_models_with(
    local_port: u16,
    identity: &Identity,
    session_id: &str,
    timeouts: ExchangeTimeouts,
) -> Result<ModelCatalog, AppError> {
    if !is_valid_session_id(session_id) {
        return Err(AppError::configuration("Invalid session id."));
    }
    let request = serialize_models_request(session_id)?;

    let stream = timeout_io(
        timeouts.handshake,
        TcpStream::connect(("127.0.0.1", local_port)),
        "The Yggdrasil local connection timed out.",
    )
    .await?;
    let (reader, mut writer) = stream.into_split();
    let mut frames = FrameReader::new(reader);

    let challenge_line = frames
        .next(
            timeouts.handshake,
            "The server did not send a challenge in time.",
        )
        .await?;
    let challenge = parse_challenge(&challenge_line)?;
    let signature = identity.sign_hello(&challenge.nonce);
    let hello = serialize_hello(identity.public_key(), &challenge.nonce, &signature);
    write_line(&mut writer, &hello, timeouts.handshake).await?;

    let hello_line = frames
        .next(
            timeouts.handshake,
            "The server did not answer the hello in time.",
        )
        .await?;
    let server_hello = parse_server_hello(&hello_line)?;
    if !server_hello.supports_models() {
        return Err(AppError::protocol(
            "The server does not support model selection.",
        ));
    }

    write_line(&mut writer, &request, timeouts.handshake).await?;
    let catalog_line = frames
        .next(
            timeouts.handshake,
            "The server did not return a model catalog in time.",
        )
        .await?;
    parse_model_catalog(&catalog_line)
}

async fn write_line(
    writer: &mut (impl AsyncWrite + Unpin),
    line: &str,
    timeout: Duration,
) -> Result<(), AppError> {
    timeout_io(
        timeout,
        writer.write_all(line.as_bytes()),
        "The prompt could not be sent before the connection timed out.",
    )
    .await
}

async fn timeout_io<T>(
    timeout: Duration,
    future: impl std::future::Future<Output = std::io::Result<T>>,
    message: &str,
) -> Result<T, AppError> {
    match tokio::time::timeout(timeout, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(map_io_error(&error)),
        Err(_) => Err(AppError::timeout(message)),
    }
}

struct FrameReader<R> {
    reader: R,
    decoder: LineDecoder,
    queue: VecDeque<String>,
    ended: bool,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            decoder: LineDecoder::new(),
            queue: VecDeque::new(),
            ended: false,
        }
    }

    async fn next(&mut self, timeout: Duration, message: &str) -> Result<String, AppError> {
        if let Some(line) = self.queue.pop_front() {
            return Ok(line);
        }
        if self.ended {
            return Err(AppError::new(
                ErrorCode::ConnectionClosed,
                early_close_message(),
            ));
        }

        let mut buffer = [0u8; 8192];
        loop {
            let read = tokio::time::timeout(timeout, self.reader.read(&mut buffer))
                .await
                .map_err(|_| AppError::timeout(message))?
                .map_err(|error| map_io_error(&error))?;

            if read == 0 {
                self.ended = true;
                self.queue.extend(self.decoder.end()?);
                if let Some(line) = self.queue.pop_front() {
                    return Ok(line);
                }
                return Err(AppError::new(
                    ErrorCode::ConnectionClosed,
                    early_close_message(),
                ));
            }

            self.queue.extend(self.decoder.push(&buffer[..read])?);
            if let Some(line) = self.queue.pop_front() {
                return Ok(line);
            }
        }
    }
}
