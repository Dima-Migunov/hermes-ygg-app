use std::collections::VecDeque;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::errors::{early_close_message, map_io_error, AppError, ErrorCode};
use crate::identity::Identity;
use crate::line_decoder::LineDecoder;
use crate::protocol::{
    is_valid_session_id, map_server_error, parse_challenge, parse_command_catalog,
    parse_delete_response, parse_file_data_start, parse_model_catalog, parse_server_frame,
    parse_server_hello, serialize_commands_request, serialize_delete_request, serialize_hello,
    serialize_models_request, serialize_ui_response, CommandCatalog, ModelCatalog, ServerFrame,
    ServerHello,
};

#[derive(Debug, Clone)]
pub struct UiResponse {
    pub request_id: String,
    pub tool_call_id: String,
    pub response_type: String,
    pub payload: serde_json::Value,
}

pub type UiResponseSender = mpsc::UnboundedSender<UiResponse>;
pub type UiResponseReceiver = mpsc::UnboundedReceiver<UiResponse>;

pub fn ui_response_channel() -> (UiResponseSender, UiResponseReceiver) {
    mpsc::unbounded_channel()
}

pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
pub const TURN_TIMEOUT: Duration = Duration::from_secs(660);
pub const DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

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
    on_frame: impl FnMut(ServerFrame),
) -> Result<(), AppError> {
    run_exchange_with_control(
        local_port, identity, session_id, text, timeouts, on_frame, None,
    )
    .await
}

#[derive(Debug, Clone)]
pub struct PendingAttachment {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub data: Vec<u8>,
}

impl PendingAttachment {
    fn metadata(&self) -> crate::protocol::Attachment {
        crate::protocol::Attachment {
            id: self.id.clone(),
            name: self.name.clone(),
            mime: self.mime.clone(),
            size: self.size,
        }
    }
}

pub async fn run_exchange_with_control(
    local_port: u16,
    identity: &Identity,
    session_id: &str,
    text: &str,
    timeouts: ExchangeTimeouts,
    on_frame: impl FnMut(ServerFrame),
    control: Option<UiResponseReceiver>,
) -> Result<(), AppError> {
    run_exchange_full(
        local_port,
        identity,
        session_id,
        text,
        timeouts,
        &[],
        on_frame,
        control,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn run_exchange_full(
    local_port: u16,
    identity: &Identity,
    session_id: &str,
    text: &str,
    timeouts: ExchangeTimeouts,
    attachments: &[PendingAttachment],
    mut on_frame: impl FnMut(ServerFrame),
    control: Option<UiResponseReceiver>,
) -> Result<(), AppError> {
    if !is_valid_session_id(session_id) {
        return Err(AppError::configuration("Invalid session id."));
    }
    let metadata: Vec<crate::protocol::Attachment> = attachments
        .iter()
        .map(PendingAttachment::metadata)
        .collect();
    if attachments
        .iter()
        .any(|attachment| attachment.data.len() as u64 != attachment.size)
    {
        return Err(AppError::configuration(
            "An attachment's declared size does not match its bytes.",
        ));
    }
    let prompt = crate::protocol::serialize_prompt_with_attachments(session_id, text, &metadata)?;

    let (mut frames, mut writer, hello) = connect_and_hello(local_port, identity, timeouts).await?;
    if !attachments.is_empty() && !hello.capabilities().attachments {
        return Err(AppError::protocol(
            "The server does not support attachments.",
        ));
    }

    write_line(&mut writer, &prompt, timeouts.handshake).await?;

    for attachment in attachments {
        for chunk in attachment
            .data
            .chunks(crate::protocol::ATTACHMENT_CHUNK_BYTES)
        {
            let line = crate::protocol::serialize_attachment(&attachment.id, chunk)?;
            write_line(&mut writer, &line, timeouts.handshake).await?;
        }
    }

    // Only move the write half into a control task when there is one. `map`
    // would build the closure -- and move `writer` into it -- even for `None`,
    // dropping it at once. That half-closes the stream, and the gateway cancels
    // the turn before it can answer (`/model` switches hit this).
    #[allow(clippy::manual_map)]
    let _control = match control {
        Some(mut responses) => Some(ControlTask(tokio::spawn(async move {
            while let Some(response) = responses.recv().await {
                let Ok(line) = serialize_ui_response(
                    &response.request_id,
                    &response.tool_call_id,
                    &response.response_type,
                    &response.payload,
                ) else {
                    continue;
                };
                if write_line(&mut writer, &line, HANDSHAKE_TIMEOUT)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }))),
        None => None,
    };

    let deadline = Instant::now() + timeouts.turn;
    let mut started = false;
    loop {
        let line = frames.next(deadline, "The turn timed out.").await?;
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
            ServerFrame::Done { metadata } => {
                if !started {
                    return Err(AppError::protocol(
                        "The server sent a done frame before the start frame.",
                    ));
                }
                on_frame(ServerFrame::Done { metadata });
                return Ok(());
            }
            ServerFrame::Error { message } => {
                on_frame(ServerFrame::Error {
                    message: map_server_error(&message),
                });
                return Ok(());
            }
            ServerFrame::Tool(call) => {
                if started {
                    on_frame(ServerFrame::Tool(call));
                }
            }
            ServerFrame::ToolWait(control) => {
                if started {
                    on_frame(ServerFrame::ToolWait(control));
                }
            }
            ServerFrame::ToolResult(control) => {
                if started {
                    on_frame(ServerFrame::ToolResult(control));
                }
            }
            ServerFrame::FileRef(offer) => {
                if started {
                    on_frame(ServerFrame::FileRef(offer));
                }
            }
            ServerFrame::Unknown => {}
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

    let (mut frames, mut writer, hello) = connect_and_hello(local_port, identity, timeouts).await?;
    if !hello.supports_models() {
        return Err(AppError::protocol(
            "The server does not support model selection.",
        ));
    }

    write_line(&mut writer, &request, timeouts.handshake).await?;
    let catalog_line = frames
        .next(
            Instant::now() + timeouts.handshake,
            "The server did not return a model catalog in time.",
        )
        .await?;
    let mut catalog = parse_model_catalog(&catalog_line)?;
    // Mode fields are licensed by the `model_modes` feature only.
    if !hello.supports_model_modes() {
        catalog.current_mode = None;
        for provider in &mut catalog.providers {
            provider.modes = None;
        }
    }
    Ok(catalog)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionDeleteResult {
    Deleted,
    AlreadyAbsent,
    Unsupported,
}

/// Result of one signed-hello probe: the handshake round trip and the server's
/// negotiated feature set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandshakeInfo {
    pub rtt_ms: u64,
    pub capabilities: crate::protocol::Capabilities,
}

/// Measures the signed-hello round trip (client hello write to server hello
/// read) and returns the negotiated capabilities.
pub async fn probe_handshake(
    local_port: u16,
    identity: &Identity,
    timeouts: ExchangeTimeouts,
) -> Result<HandshakeInfo, AppError> {
    let (_, _, hello, elapsed) = connect_and_hello_timed(local_port, identity, timeouts).await?;
    Ok(HandshakeInfo {
        rtt_ms: rtt_millis(elapsed),
        capabilities: hello.capabilities(),
    })
}

/// Rounds a handshake round trip to whole milliseconds, never truncating a
/// sub-millisecond exchange to zero: the status must report a positive value
/// so the UI shows the connection speed on fast links too.
fn rtt_millis(elapsed: Duration) -> u64 {
    let micros = elapsed.as_micros();
    (((micros + 500) / 1000).max(1)).min(u64::MAX as u128) as u64
}

pub(crate) async fn connect_and_hello(
    local_port: u16,
    identity: &Identity,
    timeouts: ExchangeTimeouts,
) -> Result<(FrameReader<OwnedReadHalf>, OwnedWriteHalf, ServerHello), AppError> {
    let (frames, writer, hello, _) =
        connect_and_hello_timed(local_port, identity, timeouts).await?;
    Ok((frames, writer, hello))
}

async fn connect_and_hello_timed(
    local_port: u16,
    identity: &Identity,
    timeouts: ExchangeTimeouts,
) -> Result<
    (
        FrameReader<OwnedReadHalf>,
        OwnedWriteHalf,
        ServerHello,
        Duration,
    ),
    AppError,
> {
    // One deadline for the whole connection attempt: a peer that drips bytes
    // cannot renew it, so reaching a signed hello never takes over 30 seconds.
    let deadline = Instant::now() + timeouts.handshake;
    let stream = timeout_io_at(
        deadline,
        TcpStream::connect(("127.0.0.1", local_port)),
        "The Yggdrasil local connection timed out.",
    )
    .await?;
    let (reader, mut writer) = stream.into_split();
    let mut frames = FrameReader::new(reader);
    let challenge_line = frames
        .next(deadline, "The server did not send a challenge in time.")
        .await?;
    let challenge = parse_challenge(&challenge_line)?;
    let signature = identity.sign_hello(&challenge.nonce);
    let hello = serialize_hello(identity.public_key(), &challenge.nonce, &signature);
    let started = std::time::Instant::now();
    write_line(&mut writer, &hello, remaining(deadline)).await?;
    let hello_line = frames
        .next(deadline, "The server did not answer the hello in time.")
        .await?;
    let elapsed = started.elapsed();
    let server_hello = parse_server_hello(&hello_line)?;
    frames.set_line_limit(server_hello.capabilities().line_cap());
    Ok((frames, writer, server_hello, elapsed))
}

pub async fn fetch_commands(
    local_port: u16,
    identity: &Identity,
    session_id: &str,
) -> Result<CommandCatalog, AppError> {
    fetch_commands_with(
        local_port,
        identity,
        session_id,
        ExchangeTimeouts::default(),
    )
    .await
}

pub async fn fetch_commands_with(
    local_port: u16,
    identity: &Identity,
    session_id: &str,
    timeouts: ExchangeTimeouts,
) -> Result<CommandCatalog, AppError> {
    let request = serialize_commands_request(session_id)?;
    let (mut frames, mut writer, hello) = connect_and_hello(local_port, identity, timeouts).await?;
    if !hello.capabilities().commands {
        return Err(AppError::protocol(
            "The server does not provide slash commands.",
        ));
    }
    write_line(&mut writer, &request, timeouts.handshake).await?;
    let line = frames
        .next(
            Instant::now() + timeouts.handshake,
            "The server did not return a command catalog in time.",
        )
        .await?;
    parse_command_catalog(&line)
}

pub async fn delete_session(
    local_port: u16,
    identity: &Identity,
    session_id: &str,
) -> Result<SessionDeleteResult, AppError> {
    delete_session_with(
        local_port,
        identity,
        session_id,
        ExchangeTimeouts::default(),
    )
    .await
}

pub async fn delete_session_with(
    local_port: u16,
    identity: &Identity,
    session_id: &str,
    timeouts: ExchangeTimeouts,
) -> Result<SessionDeleteResult, AppError> {
    let request = serialize_delete_request(session_id)?;
    let (mut frames, mut writer, hello) = connect_and_hello(local_port, identity, timeouts).await?;
    if !hello.capabilities().session_delete {
        return Ok(SessionDeleteResult::Unsupported);
    }
    write_line(&mut writer, &request, timeouts.handshake).await?;
    let line = frames
        .next(
            Instant::now() + timeouts.handshake,
            "The server did not answer the deletion request in time.",
        )
        .await?;
    match parse_delete_response(&line)? {
        true => Ok(SessionDeleteResult::Deleted),
        false => Ok(SessionDeleteResult::AlreadyAbsent),
    }
}

/// Downloads one offered file on a dedicated connection, appending at `offset`.
/// Returns the total bytes now on disk. A partial file is kept for a resume.
///
/// The transfer never removes `destination` itself: every rejected transfer
/// calls `discard`, so the owner of the file decides whether its bytes may go.
pub async fn download_file(
    local_port: u16,
    identity: &Identity,
    offer: &crate::protocol::FileRef,
    destination: &std::path::Path,
    offset: Option<u64>,
) -> Result<u64, AppError> {
    download_file_with_progress(
        local_port,
        identity,
        offer,
        destination,
        offset,
        || {},
        |_| {},
    )
    .await
}

pub async fn download_file_with_progress(
    local_port: u16,
    identity: &Identity,
    offer: &crate::protocol::FileRef,
    destination: &std::path::Path,
    offset: Option<u64>,
    discard: impl FnOnce(),
    on_progress: impl FnMut(u64),
) -> Result<u64, AppError> {
    download_file_with_timeout(
        local_port,
        identity,
        offer,
        destination,
        offset,
        DOWNLOAD_IDLE_TIMEOUT,
        discard,
        on_progress,
    )
    .await
}

/// Downloads with an explicit idle timeout; the production path uses 30 seconds.
#[allow(clippy::too_many_arguments)]
pub async fn download_file_with_timeout(
    local_port: u16,
    identity: &Identity,
    offer: &crate::protocol::FileRef,
    destination: &std::path::Path,
    offset: Option<u64>,
    idle_timeout: Duration,
    discard: impl FnOnce(),
    mut on_progress: impl FnMut(u64),
) -> Result<u64, AppError> {
    use sha2::Digest;
    use std::io::Write;

    let mut discard_once = Some(discard);
    let mut discard_partial = || {
        if let Some(discard) = discard_once.take() {
            discard();
        }
    };

    if offer.size == 0 || offer.size > crate::protocol::MAX_FILE_OFFER_BYTES {
        return Err(AppError::configuration("Invalid file offer."));
    }
    let existing = std::fs::metadata(destination)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    let start = offset.unwrap_or(existing);
    if start > offer.size {
        return Err(AppError::configuration(
            "The resume offset is past the file size.",
        ));
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(destination)
        .map_err(|error| map_io_error(&error))?;
    if start != existing {
        return Err(AppError::configuration(
            "The partial file length does not match the resume offset.",
        ));
    }

    let timeouts = ExchangeTimeouts::default();
    let (mut frames, mut writer, hello) = connect_and_hello(local_port, identity, timeouts).await?;
    if !hello.capabilities().file_transfer {
        return Err(AppError::protocol(
            "The server does not support file downloads.",
        ));
    }
    let binary = hello.capabilities().file_transfer_binary;
    let request = crate::protocol::serialize_file_get(&offer.id, start)?;
    write_line(&mut writer, &request, timeouts.handshake).await?;

    let mut position = start;
    if binary {
        download_binary_payload(
            &mut frames,
            &mut file,
            offer,
            start,
            idle_timeout,
            &mut discard_partial,
            &mut on_progress,
        )
        .await?;
        position = offer.size;
    } else {
        loop {
            let line = frames
                .next_idle(idle_timeout, "The file transfer stalled.")
                .await?;
            if let Some(message) = line_response_error(&line)? {
                return Err(AppError::new(
                    crate::errors::ErrorCode::Server,
                    map_server_error(&message),
                ));
            }
            let chunk = crate::protocol::parse_file_data(&line)?;
            if chunk.file_id != offer.id {
                return Err(AppError::protocol(
                    "The server sent a chunk for a different file.",
                ));
            }
            if chunk.offset != position {
                return Err(AppError::protocol(
                    "The server sent a file chunk out of order.",
                ));
            }
            let next = position
                .checked_add(chunk.data.len() as u64)
                .ok_or_else(|| AppError::protocol("The file size overflowed."))?;
            if next > offer.size {
                drop(file);
                discard_partial();
                return Err(AppError::protocol(
                    "The server sent more data than the file offer declared.",
                ));
            }
            file.write_all(&chunk.data)
                .map_err(|error| map_io_error(&error))?;
            position = next;
            on_progress(position);
            if chunk.eof {
                break;
            }
        }
    }
    file.flush().map_err(|error| map_io_error(&error))?;
    drop(file);
    if position != offer.size {
        return Err(AppError::protocol(
            "The download ended before the declared file size.",
        ));
    }
    if let Some(expected) = &offer.sha256 {
        let mut file = std::fs::File::open(destination).map_err(|error| map_io_error(&error))?;
        let mut hasher = sha2::Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            use std::io::Read;
            let read = file
                .read(&mut buffer)
                .map_err(|error| map_io_error(&error))?;
            if read == 0 {
                break;
            }
            sha2::Digest::update(&mut hasher, &buffer[..read]);
        }
        let digest = sha2::Digest::finalize(hasher);
        let digest_hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        if digest_hex != *expected {
            discard_partial();
            return Err(AppError::protocol(
                "The downloaded file failed its SHA-256 check.",
            ));
        }
    }
    Ok(position)
}

/// Binary mode: read the header line raw, then stream exactly the counted
/// payload to `file`. Early EOF or idle timeout keeps the partial file so
/// the caller can resume by length.
#[allow(clippy::too_many_arguments)]
async fn download_binary_payload<R: AsyncRead + Unpin>(
    frames: &mut FrameReader<R>,
    file: &mut std::fs::File,
    offer: &crate::protocol::FileRef,
    start: u64,
    idle_timeout: Duration,
    discard: &mut impl FnMut(),
    on_progress: &mut impl FnMut(u64),
) -> Result<(), AppError> {
    use std::io::Write;

    let mut buffered = frames.take_buffered();
    let newline = loop {
        if let Some(index) = buffered.iter().position(|byte| *byte == b'\n') {
            break index;
        }
        if buffered.len() > crate::protocol::MAX_FRAME_BYTES {
            return Err(AppError::protocol(
                "The server returned an invalid file download header.",
            ));
        }
        let mut chunk = [0u8; 8192];
        let read = tokio::time::timeout(idle_timeout, frames.reader.read(&mut chunk))
            .await
            .map_err(|_| AppError::timeout("The file transfer stalled."))?
            .map_err(|error| map_io_error(&error))?;
        if read == 0 {
            return Err(AppError::new(
                ErrorCode::ConnectionClosed,
                early_close_message(),
            ));
        }
        buffered.extend_from_slice(&chunk[..read]);
    };
    if newline > crate::protocol::MAX_FRAME_BYTES {
        return Err(AppError::protocol(
            "The server returned an invalid file download header.",
        ));
    }
    let mut line_bytes = &buffered[..newline];
    if line_bytes.last() == Some(&b'\r') {
        line_bytes = &line_bytes[..line_bytes.len() - 1];
    }
    let line = std::str::from_utf8(line_bytes)
        .map_err(|_| AppError::protocol("The server sent invalid UTF-8."))?;
    if let Some(message) = line_response_error(line)? {
        return Err(AppError::new(
            crate::errors::ErrorCode::Server,
            map_server_error(&message),
        ));
    }
    let header = parse_file_data_start(line)?;
    if header.file_id != offer.id {
        return Err(AppError::protocol(
            "The server sent a chunk for a different file.",
        ));
    }
    if header.offset != start {
        return Err(AppError::protocol(
            "The server sent a file chunk out of order.",
        ));
    }
    if header.size != offer.size {
        return Err(AppError::protocol(
            "The server sent a header for a different file size.",
        ));
    }

    let mut position = start;
    let prefix = buffered.split_off(newline + 1);
    if prefix.len() as u64 > header.remaining {
        discard();
        return Err(AppError::protocol(
            "The server sent more data than the file offer declared.",
        ));
    }
    if !prefix.is_empty() {
        file.write_all(&prefix)
            .map_err(|error| map_io_error(&error))?;
        position += prefix.len() as u64;
        on_progress(position);
    }

    let mut buffer = vec![0u8; 256 * 1024];
    while position < offer.size {
        let want = buffer
            .len()
            .min((offer.size - position).min(usize::MAX as u64) as usize);
        let read = tokio::time::timeout(idle_timeout, frames.reader.read(&mut buffer[..want]))
            .await
            .map_err(|_| AppError::timeout("The file transfer stalled."))?
            .map_err(|error| map_io_error(&error))?;
        if read == 0 {
            return Err(AppError::new(
                ErrorCode::ConnectionClosed,
                early_close_message(),
            ));
        }
        file.write_all(&buffer[..read])
            .map_err(|error| map_io_error(&error))?;
        position += read as u64;
        on_progress(position);
    }
    Ok(())
}

fn line_response_error(line: &str) -> Result<Option<String>, AppError> {
    let value: serde_json::Value = serde_json::from_str(line)
        .map_err(|_| AppError::protocol("The server sent a frame that is not valid JSON."))?;
    if value.get("type").and_then(serde_json::Value::as_str) == Some("error") {
        return Ok(value
            .get("message")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned));
    }
    Ok(None)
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

/// Time left before an absolute deadline, never negative.
fn remaining(deadline: Instant) -> Duration {
    deadline.saturating_duration_since(Instant::now())
}

/// Runs an I/O future under the remaining part of an absolute deadline.
async fn timeout_io_at<T>(
    deadline: Instant,
    future: impl std::future::Future<Output = std::io::Result<T>>,
    message: &str,
) -> Result<T, AppError> {
    let left = remaining(deadline);
    if left.is_zero() {
        return Err(AppError::timeout(message));
    }
    timeout_io(left, future, message).await
}

struct ControlTask(tokio::task::JoinHandle<()>);

impl Drop for ControlTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) struct FrameReader<R> {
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

    pub(crate) fn set_line_limit(&mut self, max_line_bytes: usize) {
        self.decoder.set_max_line_bytes(max_line_bytes);
    }

    /// Hands the raw stream to a counted reader, preserving bytes already
    /// buffered past the last consumed line.
    pub(crate) fn into_raw_parts(mut self) -> (R, Vec<u8>) {
        let mut buffered = Vec::new();
        for line in self.queue.drain(..) {
            buffered.extend_from_slice(line.as_bytes());
            buffered.push(b'\n');
        }
        buffered.extend(self.decoder.take_pending());
        (self.reader, buffered)
    }

    /// All bytes buffered but not yet consumed, for switching the stream
    /// to counted raw reads (binary download payload).
    fn take_buffered(&mut self) -> Vec<u8> {
        let mut buffered = Vec::new();
        for line in self.queue.drain(..) {
            buffered.extend_from_slice(line.as_bytes());
            buffered.push(b'\n');
        }
        buffered.extend(self.decoder.take_pending());
        buffered
    }

    /// Reads one frame, failing once the absolute `deadline` has passed. The
    /// wait is recomputed on every socket read, so a peer that drips bytes
    /// cannot renew it.
    pub(crate) async fn next(
        &mut self,
        deadline: Instant,
        message: &str,
    ) -> Result<String, AppError> {
        self.next_with(message, || deadline).await
    }

    /// Reads one frame, renewing the `idle` wait on every socket read. The
    /// download path needs this: `file-downloads` bounds each read by the idle
    /// timeout and expects a slow but steady peer to keep the transfer alive.
    async fn next_idle(&mut self, idle: Duration, message: &str) -> Result<String, AppError> {
        self.next_with(message, || Instant::now() + idle).await
    }

    /// Verifies no buffered or in-flight frame data follows the last consumed
    /// line and that the peer closed the connection before the timeout.
    pub(crate) async fn expect_eof(
        &mut self,
        timeout: Duration,
        message: &str,
    ) -> Result<bool, AppError> {
        if !self.queue.is_empty() || self.decoder.has_pending() {
            return Ok(false);
        }
        let mut probe = [0u8; 1];
        match tokio::time::timeout(timeout, self.reader.read(&mut probe)).await {
            Ok(Ok(0)) => Ok(true),
            Ok(Ok(_)) => Ok(false),
            Ok(Err(error)) => Err(map_io_error(&error)),
            Err(_) => Err(AppError::timeout(message)),
        }
    }

    async fn next_with(
        &mut self,
        message: &str,
        mut deadline_for_read: impl FnMut() -> Instant,
    ) -> Result<String, AppError> {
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
            let left = remaining(deadline_for_read());
            if left.is_zero() {
                return Err(AppError::timeout(message));
            }
            let read = tokio::time::timeout(left, self.reader.read(&mut buffer))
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

#[cfg(test)]
mod tests {
    use super::{rtt_millis, FrameReader};
    use crate::errors::ErrorCode;
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;
    use tokio::time::Instant;

    #[test]
    fn handshake_rtt_never_truncates_to_zero() {
        assert_eq!(rtt_millis(Duration::from_micros(200)), 1);
        assert_eq!(rtt_millis(Duration::from_micros(499)), 1);
        assert_eq!(rtt_millis(Duration::from_micros(500)), 1);
        assert_eq!(rtt_millis(Duration::from_micros(1_400)), 1);
        assert_eq!(rtt_millis(Duration::from_micros(1_500)), 2);
        assert_eq!(rtt_millis(Duration::from_millis(42)), 42);
        assert_eq!(rtt_millis(Duration::from_micros(42_600)), 43);
    }

    /// BUG-1: a peer that drips bytes under the line cap used to renew the
    /// per-read wait forever. With an absolute deadline the exchange fails at
    /// the budget instead.
    #[tokio::test]
    async fn a_slow_drip_cannot_renew_the_deadline() {
        let (mut peer, connection) = tokio::io::duplex(64);
        let dripper = tokio::spawn(async move {
            for _ in 0..1_000 {
                if peer.write_all(b"a").await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });

        let mut frames = FrameReader::new(connection);
        let deadline = Instant::now() + Duration::from_millis(60);
        let error = frames
            .next(deadline, "The handshake took too long.")
            .await
            .expect_err("the drip must not renew the deadline");
        assert_eq!(error.code, ErrorCode::Timeout);
        assert_eq!(error.message, "The handshake took too long.");
        dripper.abort();
    }

    /// The download path keeps its per-read idle wait: bytes that keep
    /// arriving inside the interval never time out.
    #[tokio::test]
    async fn an_idle_read_is_renewed_by_arriving_bytes() {
        let (mut peer, connection) = tokio::io::duplex(64);
        let dripper = tokio::spawn(async move {
            for _ in 0..6 {
                if peer.write_all(b"a").await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let _ = peer.write_all(b"\n").await;
        });

        let mut frames = FrameReader::new(connection);
        let line = frames
            .next_idle(Duration::from_millis(40), "The file transfer stalled.")
            .await
            .expect("steady bytes keep the transfer alive");
        assert_eq!(line, "aaaaaa");
        dripper.await.expect("dripper");
    }
}
