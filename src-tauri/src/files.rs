//! Managed-files protocol exchanges, upload sessions, and atomic downloads.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::time::Instant as TokioInstant;

use crate::client::{connect_and_hello, ExchangeTimeouts, FrameReader, HANDSHAKE_TIMEOUT};
use crate::errors::{map_io_error, AppError, ErrorCode};
use crate::identity::Identity;
use crate::protocol::{
    managed_files_unsupported_error, parse_files_delete_response, parse_files_list_response,
    parse_files_mkdir_response, parse_files_read_start_response, parse_files_upload_ready_response,
    parse_files_upload_response, serialize_files_delete_request, serialize_files_list_request,
    serialize_files_mkdir_request, serialize_files_read_request, serialize_files_upload_request,
    ConnectionState, ConnectionStatus, ManagedFileEntry, ManagedFileListing, ManagedFileReadStart,
    FILES_STREAM_CHUNK_BYTES, FILES_TRANSFER_IDLE_TIMEOUT, MAX_FILES_FRAME_BYTES, MAX_FRAME_BYTES,
    MAX_MANAGED_FILE_BYTES, MAX_UPLOAD_CHUNK_BYTES,
};

/// Maximum simultaneously registered upload sessions; inserting above the cap
/// evicts and closes the oldest session.
pub const MAX_UPLOAD_SESSIONS: usize = 4;
/// Abandoned upload sessions expire after this idle period.
pub const UPLOAD_SESSION_IDLE_TTL: Duration = Duration::from_secs(120);
/// Background sweeper cadence for the production registry.
pub(crate) const UPLOAD_SWEEP_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy)]
pub(crate) struct FilesTimeouts {
    pub handshake: Duration,
    pub idle: Duration,
}

impl Default for FilesTimeouts {
    fn default() -> Self {
        Self {
            handshake: HANDSHAKE_TIMEOUT,
            idle: FILES_TRANSFER_IDLE_TIMEOUT,
        }
    }
}

fn transfer_timeout_error() -> AppError {
    AppError::new(ErrorCode::Timeout, "The file transfer timed out.")
}

fn incomplete_transfer_error() -> AppError {
    AppError::protocol("The server ended the file transfer before sending the declared size.")
}

fn extra_transfer_error() -> AppError {
    AppError::protocol("The server sent more bytes than declared.")
}

fn trailing_upload_error() -> AppError {
    AppError::protocol("The server sent trailing data after the upload result.")
}

fn upload_unknown_error() -> AppError {
    AppError::not_found("The upload session has expired or was cancelled.")
}

async fn connect_files(
    local_port: u16,
    identity: &Identity,
    timeouts: FilesTimeouts,
) -> Result<(FrameReader<OwnedReadHalf>, OwnedWriteHalf), AppError> {
    let exchange = ExchangeTimeouts {
        handshake: timeouts.handshake,
        turn: timeouts.handshake,
    };
    let (frames, writer, hello) = connect_and_hello(local_port, identity, exchange).await?;
    if !hello.capabilities().managed_files {
        return Err(managed_files_unsupported_error());
    }
    Ok((frames, writer))
}

async fn write_request_line(
    writer: &mut OwnedWriteHalf,
    line: &str,
    timeout: Duration,
) -> Result<(), AppError> {
    match tokio::time::timeout(timeout, writer.write_all(line.as_bytes())).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(map_io_error(&error)),
        Err(_) => Err(AppError::timeout(
            "The file request could not be sent before the connection timed out.",
        )),
    }
}

/// Writes one upload chunk with the transfer's per-write idle timeout.
pub(crate) async fn write_all_bounded<W: AsyncWrite + Unpin>(
    writer: &mut W,
    bytes: &[u8],
    timeout: Duration,
) -> Result<(), AppError> {
    match tokio::time::timeout(timeout, writer.write_all(bytes)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(map_io_error(&error)),
        Err(_) => Err(transfer_timeout_error()),
    }
}

/// Buffered line reader that keeps bytes past a header newline so a coalesced
/// header and raw body are not lost.
#[derive(Default)]
pub(crate) struct LineBuffer {
    buffer: Vec<u8>,
}

impl LineBuffer {
    pub(crate) fn with_bytes(buffer: Vec<u8>) -> Self {
        Self { buffer }
    }

    pub(crate) async fn read_line<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut R,
        limit: usize,
        timeout: Duration,
    ) -> Result<String, AppError> {
        loop {
            if let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') {
                if position > limit {
                    return Err(AppError::protocol(format!(
                        "A file response line exceeded the {limit}-byte limit."
                    )));
                }
                let mut line: Vec<u8> = self.buffer.drain(..=position).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return String::from_utf8(line)
                    .map_err(|_| AppError::protocol("The server sent an invalid file response."));
            }
            if self.buffer.len() > limit {
                return Err(AppError::protocol(format!(
                    "A file response line exceeded the {limit}-byte limit."
                )));
            }
            let mut chunk = [0u8; 8192];
            let read = tokio::time::timeout(timeout, reader.read(&mut chunk))
                .await
                .map_err(|_| transfer_timeout_error())?
                .map_err(|error| map_io_error(&error))?;
            if read == 0 {
                return Err(AppError::new(
                    ErrorCode::ConnectionClosed,
                    "The server closed the connection during the file operation.",
                ));
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
    }

    pub(crate) async fn copy_exact<R, S>(
        &mut self,
        reader: &mut R,
        mut remaining: u64,
        sink: &mut S,
        timeout: Duration,
    ) -> Result<(), AppError>
    where
        R: AsyncRead + Unpin,
        S: FileSink,
    {
        if !self.buffer.is_empty() {
            let buffered = std::mem::take(&mut self.buffer);
            if buffered.len() as u64 > remaining {
                return Err(extra_transfer_error());
            }
            sink.write_chunk(&buffered)?;
            remaining -= buffered.len() as u64;
        }
        let mut scratch = vec![0u8; FILES_STREAM_CHUNK_BYTES];
        while remaining > 0 {
            let want = (remaining as usize).min(scratch.len());
            let read = tokio::time::timeout(timeout, reader.read(&mut scratch[..want]))
                .await
                .map_err(|_| transfer_timeout_error())?
                .map_err(|error| map_io_error(&error))?;
            if read == 0 {
                return Err(incomplete_transfer_error());
            }
            sink.write_chunk(&scratch[..read])?;
            remaining -= read as u64;
        }
        Ok(())
    }

    pub(crate) async fn expect_eof<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut R,
        timeout: Duration,
    ) -> Result<(), AppError> {
        if !self.buffer.is_empty() {
            return Err(extra_transfer_error());
        }
        let mut probe = [0u8; 1];
        let read = tokio::time::timeout(timeout, reader.read(&mut probe))
            .await
            .map_err(|_| transfer_timeout_error())?
            .map_err(|error| map_io_error(&error))?;
        if read > 0 {
            return Err(extra_transfer_error());
        }
        Ok(())
    }
}

/// Destination abstraction for a streamed managed-file download.
pub trait FileSink {
    fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), AppError>;
    fn abort(&mut self) {}
}

impl FileSink for Vec<u8> {
    fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), AppError> {
        self.extend_from_slice(chunk);
        Ok(())
    }
}

/// One accepted remote read exchange, positioned after its header line.
pub struct ManagedFileReadTransfer {
    header: ManagedFileReadStart,
    reader: OwnedReadHalf,
    _writer: OwnedWriteHalf,
    lines: LineBuffer,
    timeout: Duration,
}

impl ManagedFileReadTransfer {
    pub fn header(&self) -> &ManagedFileReadStart {
        &self.header
    }

    pub async fn copy_to(
        mut self,
        sink: &mut impl FileSink,
    ) -> Result<ManagedFileReadStart, AppError> {
        let copied = async {
            self.lines
                .copy_exact(&mut self.reader, self.header.size, sink, self.timeout)
                .await?;
            self.lines.expect_eof(&mut self.reader, self.timeout).await
        }
        .await;
        match copied {
            Ok(()) => Ok(self.header),
            Err(error) => {
                sink.abort();
                Err(error)
            }
        }
    }
}

/// One active upload exchange. Raw bytes are only sent after the server's
/// `files_upload_ready` line; the accumulated size can never exceed the
/// declared size.
pub struct ManagedFileUpload {
    writer: OwnedWriteHalf,
    frames: FrameReader<OwnedReadHalf>,
    declared: u64,
    received: u64,
    timeout: Duration,
    aborted: bool,
}

impl ManagedFileUpload {
    pub fn declared(&self) -> u64 {
        self.declared
    }

    pub fn received(&self) -> u64 {
        self.received
    }

    pub async fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), AppError> {
        if self.aborted {
            return Err(AppError::protocol("The upload was aborted."));
        }
        if bytes.is_empty() {
            let error = AppError::configuration("The upload chunk is empty.");
            self.aborted = true;
            return Err(error);
        }
        if bytes.len() > MAX_UPLOAD_CHUNK_BYTES {
            let error = AppError::configuration("The upload chunk exceeds 1 MiB.");
            self.aborted = true;
            return Err(error);
        }
        let Some(next) = self.received.checked_add(bytes.len() as u64) else {
            let error = AppError::configuration("The upload exceeds its declared size.");
            self.aborted = true;
            return Err(error);
        };
        if next > self.declared || next > MAX_MANAGED_FILE_BYTES {
            let error = AppError::configuration("The upload exceeds its declared size.");
            self.aborted = true;
            return Err(error);
        }
        match write_all_bounded(&mut self.writer, bytes, self.timeout).await {
            Ok(()) => {
                self.received = next;
                Ok(())
            }
            Err(error) => {
                self.aborted = true;
                Err(error)
            }
        }
    }

    pub async fn finish(mut self) -> Result<ManagedFileEntry, AppError> {
        if self.aborted {
            return Err(AppError::protocol("The upload was aborted."));
        }
        if self.received != self.declared {
            self.aborted = true;
            return Err(AppError::configuration(
                "The upload ended before all bytes were sent.",
            ));
        }
        match tokio::time::timeout(self.timeout, self.writer.flush()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                self.aborted = true;
                return Err(map_io_error(&error));
            }
            Err(_) => {
                self.aborted = true;
                return Err(transfer_timeout_error());
            }
        }
        let line = match self
            .frames
            .next(
                TokioInstant::now() + self.timeout,
                "The server did not confirm the upload in time.",
            )
            .await
        {
            Ok(line) => line,
            Err(error) => {
                self.aborted = true;
                return Err(error);
            }
        };
        match parse_files_upload_response(&line) {
            Ok(result) => {
                let closed = match self
                    .frames
                    .expect_eof(
                        self.timeout,
                        "The server did not finish the upload response in time.",
                    )
                    .await
                {
                    Ok(closed) => closed,
                    Err(error) => {
                        self.aborted = true;
                        return Err(error);
                    }
                };
                if !closed {
                    self.aborted = true;
                    return Err(trailing_upload_error());
                }
                Ok(result.entry)
            }
            Err(error) => {
                self.aborted = true;
                Err(error)
            }
        }
    }

    pub async fn cancel(mut self) {
        self.aborted = true;
        let _ = tokio::time::timeout(self.timeout, self.writer.shutdown()).await;
    }
}

struct StoredUpload {
    upload: ManagedFileUpload,
    last_active: Instant,
}

struct RegistryInner {
    sessions: HashMap<String, StoredUpload>,
    epoch: u64,
}

/// Live upload sessions keyed by their unguessable UUID. The registry is
/// bounded in count and idle time; expired, evicted, and cleared sessions close
/// their sockets outside the lock. Clearing bumps the epoch so in-flight begin
/// or chunk operations cannot restore a stale session.
pub struct UploadRegistry {
    inner: Mutex<RegistryInner>,
    max_sessions: usize,
    idle_ttl: Duration,
}

impl UploadRegistry {
    pub fn new() -> Self {
        Self::with_limits(MAX_UPLOAD_SESSIONS, UPLOAD_SESSION_IDLE_TTL)
    }

    pub(crate) fn with_limits(max_sessions: usize, idle_ttl: Duration) -> Self {
        Self {
            inner: Mutex::new(RegistryInner {
                sessions: HashMap::new(),
                epoch: 0,
            }),
            max_sessions: max_sessions.max(1),
            idle_ttl,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RegistryInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn take_expired_locked(
        inner: &mut RegistryInner,
        idle_ttl: Duration,
        now: Instant,
    ) -> Vec<ManagedFileUpload> {
        let expired_ids: Vec<String> = inner
            .sessions
            .iter()
            .filter(|(_, entry)| now.saturating_duration_since(entry.last_active) >= idle_ttl)
            .map(|(id, _)| id.clone())
            .collect();
        expired_ids
            .into_iter()
            .filter_map(|id| inner.sessions.remove(&id))
            .map(|entry| entry.upload)
            .collect()
    }

    fn evict_oldest_locked(inner: &mut RegistryInner) -> Option<ManagedFileUpload> {
        let oldest = inner
            .sessions
            .iter()
            .min_by(|(id_a, entry_a), (id_b, entry_b)| {
                entry_a
                    .last_active
                    .cmp(&entry_b.last_active)
                    .then_with(|| id_a.cmp(id_b))
            })
            .map(|(id, _)| id.clone());
        oldest
            .and_then(|id| inner.sessions.remove(&id))
            .map(|entry| entry.upload)
    }

    fn insert_locked(
        &self,
        inner: &mut RegistryInner,
        id: String,
        upload: ManagedFileUpload,
        now: Instant,
        removed: &mut Vec<ManagedFileUpload>,
    ) {
        if let Some(previous) = inner.sessions.remove(&id) {
            removed.push(previous.upload);
        }
        while inner.sessions.len() >= self.max_sessions {
            let Some(evicted) = Self::evict_oldest_locked(inner) else {
                break;
            };
            removed.push(evicted);
        }
        inner.sessions.insert(
            id,
            StoredUpload {
                upload,
                last_active: now,
            },
        );
    }

    pub fn insert(&self, id: String, upload: ManagedFileUpload) {
        let now = Instant::now();
        let mut removed = Vec::new();
        {
            let mut inner = self.lock();
            removed.extend(Self::take_expired_locked(&mut inner, self.idle_ttl, now));
            self.insert_locked(&mut inner, id, upload, now, &mut removed);
        }
        drop(removed);
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.lock().epoch
    }

    /// Inserts only if no `clear()` happened since the epoch was captured. On
    /// rejection the upload is dropped (closing its socket) and not stored.
    pub(crate) fn insert_with_epoch(
        &self,
        id: String,
        upload: ManagedFileUpload,
        epoch: u64,
    ) -> Result<(), AppError> {
        let now = Instant::now();
        let mut removed = Vec::new();
        let mut rejected = None;
        let result = {
            let mut inner = self.lock();
            removed.extend(Self::take_expired_locked(&mut inner, self.idle_ttl, now));
            if inner.epoch != epoch {
                rejected = Some(upload);
                Err(upload_unknown_error())
            } else {
                self.insert_locked(&mut inner, id, upload, now, &mut removed);
                Ok(())
            }
        };
        drop(removed);
        drop(rejected);
        result
    }

    pub(crate) fn take(&self, id: &str) -> Result<(ManagedFileUpload, u64), AppError> {
        let now = Instant::now();
        let mut removed = Vec::new();
        let result = {
            let mut inner = self.lock();
            removed.extend(Self::take_expired_locked(&mut inner, self.idle_ttl, now));
            let taken = inner.sessions.remove(id).map(|entry| entry.upload);
            let epoch = inner.epoch;
            taken.map(|upload| (upload, epoch))
        };
        drop(removed);
        result.ok_or_else(upload_unknown_error)
    }

    pub(crate) fn restore(
        &self,
        id: String,
        upload: ManagedFileUpload,
        epoch: u64,
    ) -> Result<(), AppError> {
        let now = Instant::now();
        let mut removed = Vec::new();
        let result = {
            let mut inner = self.lock();
            removed.extend(Self::take_expired_locked(&mut inner, self.idle_ttl, now));
            if inner.epoch != epoch {
                Err(upload_unknown_error())
            } else {
                self.insert_locked(&mut inner, id, upload, now, &mut removed);
                Ok(())
            }
        };
        drop(removed);
        result
    }

    /// Cancels every session; used on disconnect, connection loss, and shutdown.
    pub fn clear(&self) {
        let sessions = {
            let mut inner = self.lock();
            inner.epoch = inner.epoch.wrapping_add(1);
            std::mem::take(&mut inner.sessions)
        };
        drop(sessions);
    }

    /// Clears sessions whenever the connection leaves the connected state so
    /// automatic sidecar loss and probe demotion drop open upload sockets.
    pub(crate) fn apply_connection_status(&self, status: &ConnectionStatus) {
        if status.state != ConnectionState::Connected {
            self.clear();
        }
    }

    pub(crate) fn sweep_expired(&self) {
        let now = Instant::now();
        let expired = {
            let mut inner = self.lock();
            Self::take_expired_locked(&mut inner, self.idle_ttl, now)
        };
        drop(expired);
    }

    pub fn len(&self) -> usize {
        let now = Instant::now();
        let (len, expired) = {
            let mut inner = self.lock();
            let expired = Self::take_expired_locked(&mut inner, self.idle_ttl, now);
            (inner.sessions.len(), expired)
        };
        drop(expired);
        len
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for UploadRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Performs transport begin while guarding insertion against a concurrent
/// registry clear; a rejected session is cancelled before returning its error.
pub(crate) async fn begin_registered_upload(
    registry: &UploadRegistry,
    local_port: u16,
    identity: &Identity,
    path: &str,
    size: u64,
) -> Result<String, AppError> {
    let epoch = registry.epoch();
    let upload = begin_managed_upload(local_port, identity, path, size).await?;
    let id = uuid::Uuid::new_v4().to_string();
    registry
        .insert_with_epoch(id.clone(), upload, epoch)
        .map(|()| id)
}

async fn send_managed_request<T, F>(
    local_port: u16,
    identity: &Identity,
    request: String,
    line_limit: usize,
    timeouts: FilesTimeouts,
    parse: F,
) -> Result<T, AppError>
where
    F: FnOnce(&str) -> Result<T, AppError>,
{
    let (mut frames, mut writer) = connect_files(local_port, identity, timeouts).await?;
    frames.set_line_limit(line_limit);
    write_request_line(&mut writer, &request, timeouts.handshake).await?;
    let line = frames
        .next(
            TokioInstant::now() + timeouts.idle,
            "The server did not answer the file operation in time.",
        )
        .await?;
    parse(&line)
}

pub async fn list_managed_files(
    local_port: u16,
    identity: &Identity,
    path: Option<&str>,
) -> Result<ManagedFileListing, AppError> {
    list_managed_files_with_timeouts(local_port, identity, path, FilesTimeouts::default()).await
}

pub(crate) async fn list_managed_files_with_timeouts(
    local_port: u16,
    identity: &Identity,
    path: Option<&str>,
    timeouts: FilesTimeouts,
) -> Result<ManagedFileListing, AppError> {
    let request = serialize_files_list_request(path)?;
    send_managed_request(
        local_port,
        identity,
        request,
        MAX_FILES_FRAME_BYTES,
        timeouts,
        parse_files_list_response,
    )
    .await
}

pub async fn create_managed_directory(
    local_port: u16,
    identity: &Identity,
    path: &str,
) -> Result<ManagedFileEntry, AppError> {
    create_managed_directory_with_timeouts(local_port, identity, path, FilesTimeouts::default())
        .await
}

pub(crate) async fn create_managed_directory_with_timeouts(
    local_port: u16,
    identity: &Identity,
    path: &str,
    timeouts: FilesTimeouts,
) -> Result<ManagedFileEntry, AppError> {
    let request = serialize_files_mkdir_request(path)?;
    send_managed_request(
        local_port,
        identity,
        request,
        MAX_FRAME_BYTES,
        timeouts,
        |line| parse_files_mkdir_response(line).map(|result| result.entry),
    )
    .await
}

pub async fn delete_managed_path(
    local_port: u16,
    identity: &Identity,
    path: &str,
    recursive: bool,
) -> Result<(), AppError> {
    delete_managed_path_with_timeouts(
        local_port,
        identity,
        path,
        recursive,
        FilesTimeouts::default(),
    )
    .await
}

pub(crate) async fn delete_managed_path_with_timeouts(
    local_port: u16,
    identity: &Identity,
    path: &str,
    recursive: bool,
    timeouts: FilesTimeouts,
) -> Result<(), AppError> {
    let request = serialize_files_delete_request(path, recursive)?;
    send_managed_request(
        local_port,
        identity,
        request,
        MAX_FRAME_BYTES,
        timeouts,
        |line| parse_files_delete_response(line).map(|_| ()),
    )
    .await
}

pub async fn open_managed_file_read(
    local_port: u16,
    identity: &Identity,
    path: &str,
) -> Result<ManagedFileReadTransfer, AppError> {
    open_managed_file_read_with_timeouts(local_port, identity, path, FilesTimeouts::default()).await
}

pub(crate) async fn open_managed_file_read_with_timeouts(
    local_port: u16,
    identity: &Identity,
    path: &str,
    timeouts: FilesTimeouts,
) -> Result<ManagedFileReadTransfer, AppError> {
    let request = serialize_files_read_request(path)?;
    let (frames, mut writer) = connect_files(local_port, identity, timeouts).await?;
    write_request_line(&mut writer, &request, timeouts.handshake).await?;
    let (mut reader, buffered) = frames.into_raw_parts();
    let mut lines = LineBuffer::with_bytes(buffered);
    let header_line = lines
        .read_line(&mut reader, MAX_FRAME_BYTES, timeouts.idle)
        .await?;
    let header = parse_files_read_start_response(&header_line)?;
    Ok(ManagedFileReadTransfer {
        header,
        reader,
        _writer: writer,
        lines,
        timeout: timeouts.idle,
    })
}

pub async fn begin_managed_upload(
    local_port: u16,
    identity: &Identity,
    path: &str,
    size: u64,
) -> Result<ManagedFileUpload, AppError> {
    begin_managed_upload_with_timeouts(local_port, identity, path, size, FilesTimeouts::default())
        .await
}

pub(crate) async fn begin_managed_upload_with_timeouts(
    local_port: u16,
    identity: &Identity,
    path: &str,
    size: u64,
    timeouts: FilesTimeouts,
) -> Result<ManagedFileUpload, AppError> {
    let request = serialize_files_upload_request(path, size)?;
    let (mut frames, mut writer) = connect_files(local_port, identity, timeouts).await?;
    frames.set_line_limit(MAX_FRAME_BYTES);
    write_request_line(&mut writer, &request, timeouts.handshake).await?;
    let ready_line = frames
        .next(
            TokioInstant::now() + timeouts.idle,
            "The server did not accept the upload in time.",
        )
        .await?;
    parse_files_upload_ready_response(&ready_line)?;
    Ok(ManagedFileUpload {
        writer,
        frames,
        declared: size,
        received: 0,
        timeout: timeouts.idle,
        aborted: false,
    })
}

const MAX_DOWNLOAD_COMPONENT_BYTES: usize = 255;

fn is_reserved_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| suffix.len() == 1 && matches!(suffix.as_bytes()[0], b'1'..=b'9'))
}

fn truncate_component(component: &str, limit: usize) -> String {
    if component.len() <= limit {
        return component.to_owned();
    }
    let mut end = limit;
    while end > 0 && !component.is_char_boundary(end) {
        end -= 1;
    }
    component[..end].to_owned()
}

pub(crate) fn sanitize_download_name(display_name: &str) -> String {
    let cleaned: String = display_name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | ' ') {
                character
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches(['.', ' ']).to_owned();
    let mut normalized = if trimmed.is_empty() {
        "file".to_owned()
    } else {
        trimmed
    };
    if is_reserved_device_name(&normalized) {
        normalized.insert(0, '_');
    }
    normalized
}

fn portable_download_base(display_name: &str) -> String {
    let cleaned = sanitize_download_name(display_name);
    let (stem, extension) = split_extension(&cleaned);
    let extension_limit = MAX_DOWNLOAD_COMPONENT_BYTES / 2;
    let extension = if extension.len() > extension_limit {
        truncate_component(extension, extension_limit)
    } else {
        extension.to_owned()
    };
    let stem_limit = MAX_DOWNLOAD_COMPONENT_BYTES.saturating_sub(extension.len());
    let stem = truncate_component(stem, stem_limit);
    let stem = stem.trim_end_matches([' ', '.']);
    let stem = if stem.is_empty() { "file" } else { stem };
    let base = format!("{stem}{extension}");
    let trimmed = base.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        "file".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn split_extension(base: &str) -> (&str, &str) {
    match base.rfind('.') {
        Some(position) if position > 0 && position + 1 < base.len() => {
            (&base[..position], &base[position..])
        }
        _ => (base, ""),
    }
}

fn candidate_download_name(base: &str, index: u32) -> String {
    if index == 0 {
        return truncate_component(base, MAX_DOWNLOAD_COMPONENT_BYTES);
    }
    let suffix = format!(" ({index})");
    let (stem, extension) = split_extension(base);
    let extension_limit = MAX_DOWNLOAD_COMPONENT_BYTES.saturating_sub(suffix.len() + 1);
    let extension = if extension.len() > extension_limit {
        truncate_component(extension, extension_limit)
    } else {
        extension.to_owned()
    };
    let stem_limit = MAX_DOWNLOAD_COMPONENT_BYTES.saturating_sub(suffix.len() + extension.len());
    let stem = truncate_component(stem, stem_limit);
    let stem = stem.trim_end_matches([' ', '.']);
    let stem = if stem.is_empty() { "file" } else { stem };
    let candidate = format!("{stem}{suffix}{extension}");
    truncate_component(&candidate, MAX_DOWNLOAD_COMPONENT_BYTES)
}

fn unique_download_target(
    directory: &Path,
    base: &str,
) -> Result<(PathBuf, std::fs::File), AppError> {
    for index in 0..10_000u32 {
        let candidate = directory.join(candidate_download_name(base, index));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(AppError::internal("The file could not be saved.")),
        }
    }
    Err(AppError::internal("The file could not be saved."))
}

fn sync_parent_dir(directory: &Path) {
    if let Ok(handle) = std::fs::OpenOptions::new().read(true).open(directory) {
        let _ = handle.sync_all();
    }
}

/// Streams a download into a sibling `.part` file, verifies the exact byte
/// count, fsyncs, and renames it atomically under a unique portable name.
pub struct AtomicDownload {
    directory: PathBuf,
    display_name: String,
    temp_path: PathBuf,
    file: Option<std::fs::File>,
    expected: u64,
    written: u64,
    committed: bool,
}

impl AtomicDownload {
    pub fn create(directory: &Path, display_name: &str, expected: u64) -> Result<Self, AppError> {
        if expected > MAX_MANAGED_FILE_BYTES {
            return Err(AppError::configuration(
                "The file exceeds the 100 MiB limit.",
            ));
        }
        std::fs::create_dir_all(directory)
            .map_err(|_| AppError::internal("The Downloads folder could not be created."))?;
        let temp_path = directory.join(format!(".hermes-download-{}.part", uuid::Uuid::new_v4()));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
            .map_err(|_| AppError::internal("The file could not be saved."))?;
        Ok(Self {
            directory: directory.to_path_buf(),
            display_name: display_name.to_owned(),
            temp_path,
            file: Some(file),
            expected,
            written: 0,
            committed: false,
        })
    }

    pub fn finish(mut self) -> Result<PathBuf, AppError> {
        if self.written != self.expected {
            return Err(AppError::internal("The downloaded file was incomplete."));
        }
        let mut file = self
            .file
            .take()
            .ok_or_else(|| AppError::internal("The file could not be saved."))?;
        file.flush()
            .map_err(|_| AppError::internal("The file could not be saved."))?;
        file.sync_all()
            .map_err(|_| AppError::internal("The file could not be saved."))?;
        drop(file);
        let base = portable_download_base(&self.display_name);
        let (target, reservation) = unique_download_target(&self.directory, &base)?;
        drop(reservation);
        #[cfg(windows)]
        {
            // Windows refuses to rename over an existing placeholder.
            let _ = std::fs::remove_file(&target);
        }
        if std::fs::rename(&self.temp_path, &target).is_err() {
            let _ = std::fs::remove_file(&target);
            return Err(AppError::internal("The file could not be saved."));
        }
        sync_parent_dir(&self.directory);
        self.committed = true;
        Ok(target)
    }
}

impl FileSink for AtomicDownload {
    fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), AppError> {
        let next = self
            .written
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| AppError::internal("The file could not be saved."))?;
        if next > self.expected {
            return Err(extra_transfer_error());
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| AppError::internal("The file could not be saved."))?;
        file.write_all(chunk)
            .map_err(|_| AppError::internal("The file could not be saved."))?;
        self.written = next;
        Ok(())
    }

    fn abort(&mut self) {
        self.file.take();
        let _ = std::fs::remove_file(&self.temp_path);
    }
}

impl Drop for AtomicDownload {
    fn drop(&mut self) {
        if !self.committed {
            self.file.take();
            let _ = std::fs::remove_file(&self.temp_path);
        }
    }
}

#[cfg(test)]
pub(crate) async fn download_managed_file_to_directory(
    local_port: u16,
    identity: &Identity,
    remote_path: &str,
    directory: &Path,
) -> Result<String, AppError> {
    download_managed_file_to_directory_with_timeout(
        local_port,
        identity,
        remote_path,
        directory,
        FILES_TRANSFER_IDLE_TIMEOUT,
    )
    .await
}

pub(crate) async fn save_download_transfer(
    transfer: ManagedFileReadTransfer,
    directory: &Path,
) -> Result<String, AppError> {
    let header = transfer.header().clone();
    let mut download = AtomicDownload::create(directory, &header.name, header.size)?;
    transfer.copy_to(&mut download).await?;
    let saved = download.finish()?;
    let saved = if saved.is_absolute() {
        saved
    } else {
        std::env::current_dir()
            .map_err(|_| AppError::internal("The file could not be saved."))?
            .join(saved)
    };
    Ok(saved.to_string_lossy().into_owned())
}

#[cfg(test)]
pub(crate) async fn download_managed_file_to_directory_with_timeout(
    local_port: u16,
    identity: &Identity,
    remote_path: &str,
    directory: &Path,
    idle_timeout: Duration,
) -> Result<String, AppError> {
    let timeouts = FilesTimeouts {
        handshake: HANDSHAKE_TIMEOUT,
        idle: idle_timeout,
    };
    let transfer =
        open_managed_file_read_with_timeouts(local_port, identity, remote_path, timeouts).await?;
    save_download_transfer(transfer, directory).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;
    use tokio::sync::Notify;

    const NONCE: &str = "abababababababababababababababababababababababababababababababab";
    const ZERO_KEY: &str = "00000000000000000000000000000000000000000000000000000000000000003b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";

    fn test_identity() -> Identity {
        Identity::from_key_hex(ZERO_KEY).expect("identity")
    }

    fn challenge_line() -> String {
        format!("{{\"type\":\"challenge\",\"protocol\":1,\"nonce\":\"{NONCE}\"}}\n")
    }

    fn hello_line(features: &[&str]) -> String {
        format!(
            "{{\"type\":\"hello\",\"protocol\":1,\"features\":{}}}\n",
            serde_json::to_string(features).expect("features")
        )
    }

    async fn accept_hello(
        listener: &TcpListener,
        features: &[&str],
    ) -> (BufReader<OwnedReadHalf>, OwnedWriteHalf) {
        let (stream, _) = listener.accept().await.expect("accept");
        let (read, mut write) = stream.into_split();
        let mut reader = BufReader::new(read);
        write
            .write_all(challenge_line().as_bytes())
            .await
            .expect("challenge");
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        assert!(
            hello.contains("\"type\":\"hello\""),
            "client hello: {hello}"
        );
        write
            .write_all(hello_line(features).as_bytes())
            .await
            .expect("hello reply");
        (reader, write)
    }

    async fn read_request(reader: &mut BufReader<OwnedReadHalf>) -> Value {
        let mut line = String::new();
        reader.read_line(&mut line).await.expect("request");
        serde_json::from_str(line.trim()).expect("request json")
    }

    async fn bind_listener() -> (TcpListener, u16) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        (listener, port)
    }

    #[derive(Default)]
    struct RecordingSink {
        bytes: Vec<u8>,
        aborted: bool,
    }

    impl FileSink for RecordingSink {
        fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), AppError> {
            self.bytes.extend_from_slice(chunk);
            Ok(())
        }

        fn abort(&mut self) {
            self.aborted = true;
        }
    }

    fn entry_json(name: &str, path: &str, is_directory: bool, size: Option<u64>) -> Value {
        serde_json::json!({
            "name": name,
            "path": path,
            "is_directory": is_directory,
            "size": size,
            "mtime": 1700000000.0,
            "mime_type": if is_directory { Value::Null } else { Value::String("text/plain".to_owned()) },
        })
    }

    fn listing_line(extra_padding: usize) -> String {
        let mut listing = serde_json::json!({
            "type": "files_list",
            "path": "/home/user",
            "parent": null,
            "can_change_path": true,
            "roots": [
                {"label": "Home", "path": "/home/user"},
                {"label": "", "path": "/bad"},
                {"label": "Served files", "path": "/srv/files"}
            ],
            "entries": [
                entry_json("docs", "/home/user/docs", true, None),
                {"name": "broken", "path": "/home/user/broken", "is_directory": "no", "size": 1, "mtime": null, "mime_type": null},
                entry_json("report.txt", "/home/user/report.txt", false, Some(5))
            ],
            "truncated": true
        });
        if extra_padding > 0 {
            listing["padding"] = Value::String("x".repeat(extra_padding));
        }
        format!("{listing}\n")
    }

    #[tokio::test]
    async fn lists_files_with_ordered_roots_and_a_raised_line_cap() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let request = read_request(&mut reader).await;
            assert_eq!(request["type"], "files_list");
            assert!(request.get("path").is_none());
            // Above the 64 KiB base cap but under the 256 KiB listing cap.
            assert!(listing_line(70 * 1024).len() > MAX_FRAME_BYTES);
            write
                .write_all(listing_line(70 * 1024).as_bytes())
                .await
                .expect("listing");
        });

        let listing = list_managed_files(port, &test_identity(), None)
            .await
            .expect("listing");
        assert_eq!(listing.path, "/home/user");
        assert!(listing.can_change_path);
        assert_eq!(
            listing.roots,
            vec![
                crate::protocol::ManagedFileRoot {
                    label: "Home".to_owned(),
                    path: "/home/user".to_owned(),
                },
                crate::protocol::ManagedFileRoot {
                    label: "Served files".to_owned(),
                    path: "/srv/files".to_owned(),
                }
            ]
        );
        assert_eq!(listing.entries.len(), 2);
        assert_eq!(listing.entries[1].name, "report.txt");
        assert_eq!(listing.truncated, Some(true));
        server.await.expect("server");
    }

    #[tokio::test]
    async fn unsupported_server_receives_no_request_and_lists_errors_are_mapped() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, write) = accept_hello(&listener, &[]).await;
            let mut buffer = [0u8; 64];
            let read = tokio::time::timeout(Duration::from_millis(500), reader.read(&mut buffer))
                .await
                .expect("client must close")
                .expect("read");
            assert_eq!(read, 0, "unsupported server must receive no request");
            drop(write);
        });
        let error = list_managed_files(port, &test_identity(), None)
            .await
            .expect_err("unsupported");
        assert_eq!(
            error.message,
            "File management is not supported by this server."
        );
        server.await.expect("server");

        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let request = read_request(&mut reader).await;
            assert_eq!(request["path"], "/secret");
            write
                .write_all(b"{\"type\":\"error\",\"message\":\"path_forbidden\"}\n")
                .await
                .expect("error");
        });
        let error = list_managed_files(port, &test_identity(), Some("/secret"))
            .await
            .expect_err("forbidden");
        assert_eq!(error.code, ErrorCode::Server);
        assert_eq!(error.message, "That location is not available.");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn rejects_lines_above_the_listing_and_header_caps() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let request = read_request(&mut reader).await;
            assert_eq!(request["type"], "files_list");
            let line = listing_line(MAX_FILES_FRAME_BYTES);
            let _ = write.write_all(line.as_bytes()).await;
        });
        let error = list_managed_files(port, &test_identity(), None)
            .await
            .expect_err("oversized listing");
        assert_eq!(error.code, ErrorCode::Protocol);
        assert!(error.message.contains("exceeded"));
        let _ = server.await;

        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let request = read_request(&mut reader).await;
            assert_eq!(request["type"], "files_mkdir");
            let line = format!(
                "{{\"type\":\"files_mkdir\",\"path\":\"/a\",\"entry\":{},\"padding\":\"{}\"}}\n",
                entry_json("a", "/a", true, None),
                "x".repeat(MAX_FRAME_BYTES)
            );
            let _ = write.write_all(line.as_bytes()).await;
        });
        let error = create_managed_directory(port, &test_identity(), "/a")
            .await
            .expect_err("oversized header");
        assert_eq!(error.code, ErrorCode::Protocol);
        assert!(error.message.contains("exceeded"));
        let _ = server.await;
    }

    #[tokio::test]
    async fn creates_and_deletes_paths_over_dedicated_exchanges() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let request = read_request(&mut reader).await;
            assert_eq!(request["type"], "files_mkdir");
            assert_eq!(request["path"], "/home/new");
            let response = format!(
                "{{\"type\":\"files_mkdir\",\"path\":\"/home/new\",\"entry\":{}}}\n",
                entry_json("new", "/home/new", true, None)
            );
            write
                .write_all(response.as_bytes())
                .await
                .expect("mkdir response");

            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let request = read_request(&mut reader).await;
            assert_eq!(request["type"], "files_delete");
            assert_eq!(request["path"], "/home/old");
            assert_eq!(request["recursive"], true);
            write
                .write_all(b"{\"type\":\"files_delete\",\"path\":\"/home/old\",\"deleted\":true}\n")
                .await
                .expect("delete response");
        });

        let entry = create_managed_directory(port, &test_identity(), "/home/new")
            .await
            .expect("mkdir");
        assert_eq!(entry.name, "new");
        assert!(entry.is_directory);
        delete_managed_path(port, &test_identity(), "/home/old", true)
            .await
            .expect("delete");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn streams_coalesced_header_and_exact_body_bytes() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let request = read_request(&mut reader).await;
            assert_eq!(request["type"], "files_read");
            assert_eq!(request["path"], "/a/hello.txt");
            let mut bytes = br#"{"type":"files_read_start","path":"/a/hello.txt","name":"hello.txt","size":5,"mime_type":"text/plain"}"#.to_vec();
            bytes.push(b'\n');
            bytes.extend_from_slice(b"hello");
            write.write_all(&bytes).await.expect("header and body");
            drop(write);
        });

        let transfer = open_managed_file_read(port, &test_identity(), "/a/hello.txt")
            .await
            .expect("open");
        assert_eq!(transfer.header().name, "hello.txt");
        assert_eq!(transfer.header().size, 5);
        let mut sink = RecordingSink::default();
        let header = transfer.copy_to(&mut sink).await.expect("copy");
        assert_eq!(header.size, 5);
        assert_eq!(sink.bytes, b"hello");
        assert!(!sink.aborted);
        server.await.expect("server");
    }

    #[tokio::test]
    async fn read_failures_abort_sinks_and_reject_short_extra_and_oversized_headers() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            // Short stream.
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let _ = read_request(&mut reader).await;
            let mut short = br#"{"type":"files_read_start","path":"/a","name":"a","size":5,"mime_type":"text/plain"}"#.to_vec();
            short.push(b'\n');
            short.extend_from_slice(b"hel");
            write.write_all(&short).await.expect("short");
            drop(write);

            // Extra bytes coalesced with the header.
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let _ = read_request(&mut reader).await;
            let mut extra = br#"{"type":"files_read_start","path":"/a","name":"a","size":3,"mime_type":"text/plain"}"#.to_vec();
            extra.push(b'\n');
            extra.extend_from_slice(b"hello");
            write.write_all(&extra).await.expect("extra");
            drop(write);

            // Oversized header (above the 100 MiB cap).
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let _ = read_request(&mut reader).await;
            let huge = format!(
                "{{\"type\":\"files_read_start\",\"path\":\"/a\",\"name\":\"a\",\"size\":{},\"mime_type\":\"text/plain\"}}\n",
                MAX_MANAGED_FILE_BYTES + 1
            );
            write.write_all(huge.as_bytes()).await.expect("huge");
            drop(write);
        });

        let transfer = open_managed_file_read(port, &test_identity(), "/a")
            .await
            .expect("short open");
        let mut sink = RecordingSink::default();
        let error = transfer.copy_to(&mut sink).await.expect_err("short");
        assert_eq!(error.code, ErrorCode::Protocol);
        assert!(sink.aborted);

        let transfer = open_managed_file_read(port, &test_identity(), "/a")
            .await
            .expect("extra open");
        let mut sink = RecordingSink::default();
        let error = transfer.copy_to(&mut sink).await.expect_err("extra");
        assert!(error.message.contains("more bytes"));
        assert!(sink.aborted);

        let error = open_managed_file_read(port, &test_identity(), "/a")
            .await
            .err()
            .expect("oversize");
        assert_eq!(error.message, "The file exceeds the 100 MiB limit.");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn read_timeout_aborts_and_cleans_up() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let _ = read_request(&mut reader).await;
            write
                .write_all(
                    b"{\"type\":\"files_read_start\",\"path\":\"/a\",\"name\":\"a\",\"size\":5,\"mime_type\":\"text/plain\"}\nhe",
                )
                .await
                .expect("header");
            tokio::time::sleep(Duration::from_secs(2)).await;
        });
        let timeouts = FilesTimeouts {
            handshake: Duration::from_secs(2),
            idle: Duration::from_millis(50),
        };
        let transfer = open_managed_file_read_with_timeouts(port, &test_identity(), "/a", timeouts)
            .await
            .expect("open");
        let mut sink = RecordingSink::default();
        let error = transfer.copy_to(&mut sink).await.expect_err("timeout");
        assert_eq!(error.code, ErrorCode::Timeout);
        assert!(sink.aborted);
        server.abort();
    }

    #[tokio::test]
    async fn refuses_uploads_before_any_bytes_are_sent() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let request = read_request(&mut reader).await;
            assert_eq!(request["type"], "files_upload");
            assert_eq!(request["path"], "/a/new.txt");
            assert_eq!(request["size"], 5);
            write
                .write_all(b"{\"type\":\"error\",\"message\":\"path_forbidden\"}\n")
                .await
                .expect("refusal");
            let mut buffer = [0u8; 16];
            let read = tokio::time::timeout(Duration::from_millis(500), reader.read(&mut buffer))
                .await
                .expect("client must close")
                .expect("read");
            assert_eq!(read, 0, "refusal must happen before raw body bytes");
        });
        let timeouts = FilesTimeouts {
            handshake: Duration::from_secs(2),
            idle: Duration::from_millis(500),
        };
        let error =
            begin_managed_upload_with_timeouts(port, &test_identity(), "/a/new.txt", 5, timeouts)
                .await
                .err()
                .expect("refused");
        assert_eq!(error.code, ErrorCode::Server);
        assert_eq!(error.message, "That location is not available.");
        server.await.expect("server");
    }

    #[tokio::test]
    async fn uploads_exact_bytes_and_returns_the_result_entry() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let request = read_request(&mut reader).await;
            assert_eq!(request["type"], "files_upload");
            assert_eq!(request["path"], "/a/new.txt");
            assert_eq!(request["size"], 5);
            write
                .write_all(b"{\"type\":\"files_upload_ready\",\"path\":\"/a/new.txt\"}\n")
                .await
                .expect("ready");
            let mut body = [0u8; 5];
            reader.read_exact(&mut body).await.expect("body");
            assert_eq!(&body, b"hello");
            let response = format!(
                "{{\"type\":\"files_upload\",\"path\":\"/a/new.txt\",\"entry\":{}}}\n",
                entry_json("new.txt", "/a/new.txt", false, Some(5))
            );
            write.write_all(response.as_bytes()).await.expect("result");
            drop(write);
        });
        let timeouts = FilesTimeouts {
            handshake: Duration::from_secs(2),
            idle: Duration::from_millis(500),
        };
        let mut upload =
            begin_managed_upload_with_timeouts(port, &test_identity(), "/a/new.txt", 5, timeouts)
                .await
                .expect("begin");
        assert_eq!(upload.declared(), 5);
        upload.write_chunk(b"he").await.expect("first chunk");
        upload.write_chunk(b"llo").await.expect("second chunk");
        assert_eq!(upload.received(), 5);
        let entry = upload.finish().await.expect("finish");
        assert_eq!(entry.name, "new.txt");
        assert_eq!(entry.size, Some(5));
        server.await.expect("server");
    }

    #[tokio::test]
    async fn upload_rejects_extra_and_short_bytes() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let _ = read_request(&mut reader).await;
            write
                .write_all(b"{\"type\":\"files_upload_ready\",\"path\":\"/a\"}\n")
                .await
                .expect("ready");
            let mut buffer = [0u8; 16];
            let _ =
                tokio::time::timeout(Duration::from_millis(500), reader.read(&mut buffer)).await;
        });
        let timeouts = FilesTimeouts {
            handshake: Duration::from_secs(2),
            idle: Duration::from_millis(200),
        };
        let mut upload =
            begin_managed_upload_with_timeouts(port, &test_identity(), "/a", 2, timeouts)
                .await
                .expect("begin");
        let error = upload.write_chunk(b"hello").await.expect_err("extra");
        assert_eq!(error.code, ErrorCode::Configuration);
        assert!(error.message.contains("exceeds"));
        drop(upload);
        server.abort();

        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let _ = read_request(&mut reader).await;
            write
                .write_all(b"{\"type\":\"files_upload_ready\",\"path\":\"/a\"}\n")
                .await
                .expect("ready");
            let mut buffer = [0u8; 16];
            let _ =
                tokio::time::timeout(Duration::from_millis(500), reader.read(&mut buffer)).await;
        });
        let mut upload =
            begin_managed_upload_with_timeouts(port, &test_identity(), "/a", 5, timeouts)
                .await
                .expect("begin");
        upload.write_chunk(b"hel").await.expect("partial");
        let error = upload.finish().await.expect_err("short");
        assert_eq!(error.code, ErrorCode::Configuration);
        assert!(error.message.contains("before all bytes"));
        server.abort();
    }

    #[tokio::test]
    async fn upload_cancel_and_timeout_close_cleanly() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let _ = read_request(&mut reader).await;
            write
                .write_all(b"{\"type\":\"files_upload_ready\",\"path\":\"/a\"}\n")
                .await
                .expect("ready");
            let mut buffer = [0u8; 8];
            let read = tokio::time::timeout(Duration::from_millis(500), reader.read(&mut buffer))
                .await
                .expect("cancel closes")
                .expect("read");
            assert_eq!(read, 0);
        });
        let timeouts = FilesTimeouts {
            handshake: Duration::from_secs(2),
            idle: Duration::from_millis(200),
        };
        let upload = begin_managed_upload_with_timeouts(port, &test_identity(), "/a", 4, timeouts)
            .await
            .expect("begin");
        upload.cancel().await;
        server.await.expect("server");

        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let _ = read_request(&mut reader).await;
            write
                .write_all(b"{\"type\":\"files_upload_ready\",\"path\":\"/a\"}\n")
                .await
                .expect("ready");
            let mut body = [0u8; 3];
            reader.read_exact(&mut body).await.expect("body");
            tokio::time::sleep(Duration::from_secs(2)).await;
        });
        let timeouts = FilesTimeouts {
            handshake: Duration::from_secs(2),
            idle: Duration::from_millis(50),
        };
        let mut upload =
            begin_managed_upload_with_timeouts(port, &test_identity(), "/a", 3, timeouts)
                .await
                .expect("begin");
        upload.write_chunk(b"abc").await.expect("chunk");
        let error = upload.finish().await.expect_err("timeout");
        assert_eq!(error.code, ErrorCode::Timeout);
        server.abort();
    }

    async fn spawn_ready_server(
        count: usize,
    ) -> (u16, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let (listener, port) = bind_listener().await;
        let closed = Arc::new(AtomicUsize::new(0));
        let server_closed = Arc::clone(&closed);
        let server = tokio::spawn(async move {
            let mut tasks = Vec::new();
            for _ in 0..count {
                let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
                let request = read_request(&mut reader).await;
                assert_eq!(request["type"], "files_upload");
                write
                    .write_all(b"{\"type\":\"files_upload_ready\",\"path\":\"/a\"}\n")
                    .await
                    .expect("ready");
                drop(write);
                let closed = Arc::clone(&server_closed);
                tasks.push(tokio::spawn(async move {
                    let mut buffer = [0u8; 32];
                    loop {
                        match reader.read(&mut buffer).await {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                    }
                    closed.fetch_add(1, Ordering::SeqCst);
                }));
            }
            for task in tasks {
                let _ = task.await;
            }
        });
        (port, closed, server)
    }

    async fn wait_for_closed(closed: &AtomicUsize, expected: usize) {
        for _ in 0..200 {
            if closed.load(Ordering::SeqCst) >= expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "expected {expected} closed upload sockets, saw {}",
            closed.load(Ordering::SeqCst)
        );
    }

    #[tokio::test]
    async fn upload_registry_bounds_sessions_and_evicts_the_oldest_socket() {
        let (port, closed, server) = spawn_ready_server(MAX_UPLOAD_SESSIONS + 1).await;
        let registry = UploadRegistry::with_limits(MAX_UPLOAD_SESSIONS, Duration::from_secs(60));
        for index in 0..=MAX_UPLOAD_SESSIONS {
            let upload = begin_managed_upload(port, &test_identity(), "/a", 4)
                .await
                .expect("begin");
            registry.insert(format!("s{index}"), upload);
        }
        assert_eq!(registry.len(), MAX_UPLOAD_SESSIONS);
        assert!(
            registry.take("s0").is_err(),
            "oldest session must be evicted"
        );
        wait_for_closed(&closed, 1).await;
        for index in 1..=MAX_UPLOAD_SESSIONS {
            assert!(
                registry.take(&format!("s{index}")).is_ok(),
                "session {index} should remain"
            );
        }
        wait_for_closed(&closed, MAX_UPLOAD_SESSIONS + 1).await;
        server.abort();
    }

    #[tokio::test]
    async fn upload_registry_sweeps_expired_sessions_and_closes_sockets() {
        let (port, closed, server) = spawn_ready_server(2).await;
        let registry = UploadRegistry::with_limits(MAX_UPLOAD_SESSIONS, Duration::from_millis(20));
        let first = begin_managed_upload(port, &test_identity(), "/a", 4)
            .await
            .expect("first");
        registry.insert("first".to_owned(), first);
        tokio::time::sleep(Duration::from_millis(40)).await;
        registry.sweep_expired();
        wait_for_closed(&closed, 1).await;
        assert_eq!(registry.len(), 0);

        let second = begin_managed_upload(port, &test_identity(), "/a", 4)
            .await
            .expect("second");
        registry.insert("second".to_owned(), second);
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(registry.len(), 0, "len must sweep expired sessions");
        wait_for_closed(&closed, 2).await;
        server.abort();
    }

    #[tokio::test]
    async fn upload_registry_clears_on_connection_loss_and_rejects_late_operations() {
        let (port, closed, server) = spawn_ready_server(4).await;
        let registry = UploadRegistry::new();
        let timeouts = FilesTimeouts {
            handshake: Duration::from_secs(2),
            idle: Duration::from_secs(2),
        };

        let first = begin_managed_upload_with_timeouts(port, &test_identity(), "/a", 4, timeouts)
            .await
            .expect("first");
        registry.insert("first".to_owned(), first);
        registry.apply_connection_status(&ConnectionStatus::connected());
        assert_eq!(registry.len(), 1, "connected keeps live uploads");
        registry.apply_connection_status(&ConnectionStatus::error("connection lost"));
        assert!(registry.is_empty(), "connection loss clears sessions");
        wait_for_closed(&closed, 1).await;
        assert!(registry.take("first").is_err(), "late chunk rejected");

        let second = begin_managed_upload_with_timeouts(port, &test_identity(), "/a", 4, timeouts)
            .await
            .expect("second");
        registry.insert("second".to_owned(), second);
        let (upload, _epoch) = registry.take("second").expect("finish/cancel take");
        drop(upload);
        wait_for_closed(&closed, 2).await;
        assert!(
            registry.take("second").is_err(),
            "late chunk/finish rejected after finish or cancel"
        );

        let third = begin_managed_upload_with_timeouts(port, &test_identity(), "/a", 4, timeouts)
            .await
            .expect("third");
        registry.insert("third".to_owned(), third);
        registry.clear();
        assert!(registry.is_empty());
        wait_for_closed(&closed, 3).await;
        assert!(registry.take("third").is_err(), "late chunk after clear");

        let fourth = begin_managed_upload_with_timeouts(port, &test_identity(), "/a", 4, timeouts)
            .await
            .expect("fourth");
        registry.insert("fourth".to_owned(), fourth);
        let (upload, epoch) = registry.take("fourth").expect("take fourth");
        registry.clear();
        let error = registry
            .restore("fourth".to_owned(), upload, epoch)
            .expect_err("cleared epoch");
        assert_eq!(error.code, ErrorCode::NotFound);
        assert!(registry.is_empty());
        wait_for_closed(&closed, 4).await;
        server.abort();
    }

    #[tokio::test]
    async fn begin_is_rejected_and_cancelled_when_registry_clears_during_handshake() {
        let (listener, port) = bind_listener().await;
        let request_seen = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let server = tokio::spawn({
            let request_seen = Arc::clone(&request_seen);
            let release = Arc::clone(&release);
            async move {
                let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
                let request = read_request(&mut reader).await;
                assert_eq!(request["type"], "files_upload");
                request_seen.notify_one();
                release.notified().await;
                write
                    .write_all(b"{\"type\":\"files_upload_ready\",\"path\":\"/a\"}\n")
                    .await
                    .expect("ready");
                let mut buffer = [0u8; 16];
                let read =
                    tokio::time::timeout(Duration::from_millis(500), reader.read(&mut buffer))
                        .await
                        .expect("rejected upload must close")
                        .expect("read");
                assert_eq!(read, 0);
                drop(write);
            }
        });
        let registry = UploadRegistry::new();
        let identity = test_identity();
        let clear_future = async {
            request_seen.notified().await;
            registry.clear();
            release.notify_one();
        };
        let (result, ()) = tokio::join!(
            begin_registered_upload(&registry, port, &identity, "/a", 4),
            clear_future
        );
        let error = result.expect_err("clear must reject begin");
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(
            error.message,
            "The upload session has expired or was cancelled."
        );
        assert!(registry.is_empty());
        server.await.expect("server");
    }

    #[tokio::test]
    async fn upload_finish_rejects_trailing_response_frames_or_data() {
        let (listener, port) = bind_listener().await;
        let server = tokio::spawn(async move {
            for trailing in ["{\"type\":\"done\"}\n", "x"] {
                let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
                let request = read_request(&mut reader).await;
                assert_eq!(request["type"], "files_upload");
                write
                    .write_all(b"{\"type\":\"files_upload_ready\",\"path\":\"/a\"}\n")
                    .await
                    .expect("ready");
                let mut body = [0u8; 3];
                reader.read_exact(&mut body).await.expect("body");
                let response = format!(
                    "{{\"type\":\"files_upload\",\"path\":\"/a\",\"entry\":{}}}\n",
                    entry_json("a", "/a", false, Some(3))
                );
                write.write_all(response.as_bytes()).await.expect("result");
                write
                    .write_all(trailing.as_bytes())
                    .await
                    .expect("trailing");
                drop(write);
            }
        });
        let timeouts = FilesTimeouts {
            handshake: Duration::from_secs(2),
            idle: Duration::from_millis(200),
        };
        for _ in 0..2 {
            let mut upload =
                begin_managed_upload_with_timeouts(port, &test_identity(), "/a", 3, timeouts)
                    .await
                    .expect("begin");
            upload.write_chunk(b"abc").await.expect("chunk");
            let error = upload.finish().await.expect_err("trailing data");
            assert_eq!(error.code, ErrorCode::Protocol);
            assert!(error.message.contains("trailing"));
        }
        server.await.expect("server");
    }

    async fn spawn_download_server(
        name: &'static str,
        declared_size: u64,
        body: &'static [u8],
        hold: bool,
    ) -> (u16, tokio::task::JoinHandle<()>) {
        let (listener, port) = bind_listener().await;
        let handle = tokio::spawn(async move {
            let (mut reader, mut write) = accept_hello(&listener, &["managed-files"]).await;
            let request = read_request(&mut reader).await;
            assert_eq!(request["type"], "files_read");
            let header = format!(
                "{{\"type\":\"files_read_start\",\"path\":\"/remote/{name}\",\"name\":\"{name}\",\"size\":{declared_size},\"mime_type\":\"application/octet-stream\"}}\n"
            );
            let mut bytes = header.into_bytes();
            bytes.extend_from_slice(body);
            let _ = write.write_all(&bytes).await;
            if hold {
                tokio::time::sleep(Duration::from_secs(2)).await;
            } else {
                drop(write);
            }
        });
        (port, handle)
    }

    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("read dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn download_saves_atomically_under_unique_portable_names() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("report.txt"), b"original").expect("existing");
        let (port, server) = spawn_download_server("report.txt", 5, b"hello", false).await;
        let saved = download_managed_file_to_directory(
            port,
            &test_identity(),
            "/remote/report.txt",
            dir.path(),
        )
        .await
        .expect("download");
        let saved_path = PathBuf::from(&saved);
        assert!(saved_path.is_absolute());
        assert_eq!(saved_path.parent(), Some(dir.path()));
        assert_eq!(
            saved_path.file_name().and_then(|n| n.to_str()),
            Some("report (1).txt")
        );
        assert_eq!(std::fs::read(&saved_path).expect("saved"), b"hello");
        assert_eq!(
            std::fs::read(dir.path().join("report.txt")).expect("original"),
            b"original"
        );
        assert_eq!(file_names(dir.path()), vec!["report (1).txt", "report.txt"]);
        server.await.expect("server");

        let dir = tempfile::tempdir().expect("tempdir");
        let (port, server) = spawn_download_server("CON.txt", 2, b"ok", false).await;
        let saved = download_managed_file_to_directory(
            port,
            &test_identity(),
            "/remote/CON.txt",
            dir.path(),
        )
        .await
        .expect("reserved download");
        assert_eq!(
            Path::new(&saved).file_name().and_then(|n| n.to_str()),
            Some("_CON.txt")
        );
        assert_eq!(file_names(dir.path()), vec!["_CON.txt"]);
        server.await.expect("server");
    }

    #[test]
    fn sanitizes_reserved_unsafe_and_overlong_names() {
        assert_eq!(sanitize_download_name("report.txt"), "report.txt");
        assert_eq!(sanitize_download_name("../evil"), "_evil");
        assert_eq!(sanitize_download_name("a/b\\c.txt"), "a_b_c.txt");
        assert_eq!(sanitize_download_name("CON"), "_CON");
        assert_eq!(sanitize_download_name("con.txt"), "_con.txt");
        assert_eq!(sanitize_download_name("LPT1.tar"), "_LPT1.tar");
        assert_eq!(sanitize_download_name(".."), "file");
        let long = format!("{}.txt", "a".repeat(300));
        let base = portable_download_base(&long);
        assert!(base.len() <= MAX_DOWNLOAD_COMPONENT_BYTES);
        assert!(!base.is_empty());
        let candidate = candidate_download_name(&base, 12);
        assert!(candidate.len() <= MAX_DOWNLOAD_COMPONENT_BYTES);
        assert!(candidate.ends_with(".txt"));
        assert!(candidate.contains(" (12)"));
    }

    #[tokio::test]
    async fn failed_downloads_remove_partials_and_preserve_existing_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (port, server) = spawn_download_server("partial.bin", 10, b"abc", false).await;
        let error =
            download_managed_file_to_directory(port, &test_identity(), "/remote", dir.path())
                .await
                .expect_err("short download");
        assert_eq!(error.code, ErrorCode::Protocol);
        assert!(
            file_names(dir.path()).is_empty(),
            "no partial file may remain"
        );
        server.await.expect("server");

        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("report.txt"), b"keep me").expect("existing");
        let (port, server) = spawn_download_server("report.txt", 10, b"abc", false).await;
        let error =
            download_managed_file_to_directory(port, &test_identity(), "/remote", dir.path())
                .await
                .expect_err("short download");
        assert_eq!(error.code, ErrorCode::Protocol);
        assert_eq!(file_names(dir.path()), vec!["report.txt"]);
        assert_eq!(
            std::fs::read(dir.path().join("report.txt")).expect("keep"),
            b"keep me"
        );
        server.await.expect("server");

        let dir = tempfile::tempdir().expect("tempdir");
        let (port, server) =
            spawn_download_server("huge.bin", MAX_MANAGED_FILE_BYTES + 1, b"", false).await;
        let error =
            download_managed_file_to_directory(port, &test_identity(), "/remote", dir.path())
                .await
                .expect_err("oversized header");
        assert_eq!(error.message, "The file exceeds the 100 MiB limit.");
        assert!(file_names(dir.path()).is_empty());
        let _ = server.await;

        let dir = tempfile::tempdir().expect("tempdir");
        let (port, server) = spawn_download_server("stalled.bin", 5, b"he", true).await;
        let error = download_managed_file_to_directory_with_timeout(
            port,
            &test_identity(),
            "/remote",
            dir.path(),
            Duration::from_millis(50),
        )
        .await
        .expect_err("timeout");
        assert_eq!(error.code, ErrorCode::Timeout);
        assert!(
            file_names(dir.path()).is_empty(),
            "timeout must clean the .part file"
        );
        server.abort();
    }

    #[test]
    fn line_buffer_preserves_bytes_after_the_header_newline() {
        let mut buffer = LineBuffer::with_bytes(b"line\nbody".to_vec());
        let mut empty = std::io::Cursor::new(Vec::<u8>::new());
        let line = futures_lite_block_on(buffer.read_line(&mut empty, 16, Duration::from_secs(1)))
            .expect("line");
        assert_eq!(line, "line");
        assert_eq!(buffer.buffer, b"body");
    }

    fn futures_lite_block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime")
            .block_on(future)
    }
}
