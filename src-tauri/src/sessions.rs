use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::{AppError, ErrorCode};
use crate::protocol::{is_valid_id, is_valid_session_id};
use crate::storage::atomic_file;

pub const FALLBACK_TITLE: &str = "New chat";
pub const TITLE_LIMIT: usize = 60;
pub const PROMPT_HISTORY_LIMIT: usize = 100;
pub const MAX_ATTACHMENT_BYTES: usize = crate::protocol::MAX_ATTACHMENT_BYTES as usize;

/// Per-store persistence work, counted in tests only (design D10).
#[cfg(test)]
#[derive(Debug, Default, Clone, Copy)]
pub struct WriteStats {
    pub document_bytes: usize,
    pub index_bytes: usize,
    pub document_writes: usize,
    pub index_writes: usize,
}

#[cfg(test)]
impl WriteStats {
    /// `atomic_file::write_private` fsyncs the file and its directory.
    pub fn fsyncs(&self) -> usize {
        2 * (self.document_writes + self.index_writes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredError {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageStatus {
    Complete,
    Streaming,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredAttachment {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredFileRef {
    pub id: String,
    pub tool_call_id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_file_preview"
    )]
    pub preview: Option<String>,
}

fn deserialize_file_preview<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value
        .and_then(|raw| raw.as_str().map(str::to_owned))
        .filter(|preview| crate::protocol::valid_file_ref_preview(preview)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredMessage {
    pub id: String,
    pub role: MessageRole,
    pub content: String,
    pub created_at: String,
    pub status: MessageStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<StoredError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_state: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<StoredAttachment>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<StoredFileRef>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionIndex {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_session_id: Option<String>,
    #[serde(default)]
    pub sessions: Vec<SessionSummary>,
}

impl Default for SessionIndex {
    fn default() -> Self {
        Self {
            version: 1,
            active_session_id: None,
            sessions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub session: SessionSummary,
    pub messages: Vec<StoredMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionDocument {
    id: String,
    title: String,
    created_at: String,
    updated_at: String,
    #[serde(default, skip_serializing_if = "is_false")]
    custom_title: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prompt_history: Vec<String>,
    messages: Vec<StoredMessage>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl SessionDocument {
    fn summary(&self) -> SessionSummary {
        SessionSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
        }
    }

    fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            session: self.summary(),
            messages: self.messages.clone(),
        }
    }
}

struct Inner {
    directory: PathBuf,
    documents: BTreeMap<String, SessionDocument>,
    active: Option<String>,
    warnings: Vec<String>,
    /// Bytes of the last index written for this store, so an index that did not
    /// change (a document write that leaves `updatedAt` alone) is not rewritten.
    last_index: Option<Vec<u8>>,
    /// Persistence work for this store; read only by the measurement test.
    #[cfg(test)]
    stats: WriteStats,
}

#[derive(Clone)]
pub struct SessionStore {
    inner: Arc<Mutex<Inner>>,
}

impl SessionStore {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                directory: directory.into(),
                documents: BTreeMap::new(),
                active: None,
                warnings: Vec::new(),
                last_index: None,
                #[cfg(test)]
                stats: WriteStats::default(),
            })),
        }
    }

    pub fn initialize(&self) -> Result<(), AppError> {
        let mut inner = self.lock();
        atomic_file::prepare_private_dir(&inner.directory).map_err(|error| {
            AppError::internal(format!(
                "The chat history directory could not be prepared ({}).",
                error.kind()
            ))
        })?;

        let entries = std::fs::read_dir(&inner.directory).map_err(|error| {
            AppError::internal(format!(
                "The chat history directory could not be read ({}).",
                error.kind()
            ))
        })?;
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => continue,
            };
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                continue;
            }
            // The index is a JSON file too, but it is not a chat document.
            if path == index_path(&inner.directory) {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|value| value.to_str()) else {
                continue;
            };
            if !is_valid_session_id(id) {
                continue;
            }
            let document = match atomic_file::read_private(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<SessionDocument>(&bytes).ok())
            {
                Some(document) if document.id == id => document,
                _ => {
                    inner
                        .warnings
                        .push("A saved chat could not be read; it was left untouched.".to_owned());
                    continue;
                }
            };
            inner.documents.insert(id.to_owned(), document);
        }

        // A streaming status means the previous run stopped mid-turn.
        let mut recovered = Vec::new();
        for document in inner.documents.values_mut() {
            for message in &mut document.messages {
                if message.status == MessageStatus::Streaming {
                    message.status = MessageStatus::Interrupted;
                    recovered.push(document.id.clone());
                    break;
                }
            }
        }
        let recovered: Vec<String> = recovered;
        for id in &recovered {
            persist(&mut inner, id)?;
        }

        if inner.documents.is_empty() {
            let document = new_document();
            let id = document.id.clone();
            inner.documents.insert(id.clone(), document);
            inner.active = Some(id.clone());
            persist(&mut inner, &id)?;
        } else if inner.active.is_none() {
            inner.active = newest_id(&inner.documents);
        }
        let index = load_index(&inner.directory);
        match index {
            Ok(Some(saved)) => {
                if saved
                    .active_session_id
                    .as_deref()
                    .is_some_and(|id| inner.documents.contains_key(id))
                {
                    inner.active = saved.active_session_id.clone();
                }
            }
            Ok(None) => persist_index(&mut inner)?,
            Err(()) => inner.warnings.push(
                "The chat history index could not be read; it was left untouched.".to_owned(),
            ),
        }
        Ok(())
    }

    pub fn warnings(&self) -> Vec<String> {
        self.lock().warnings.clone()
    }

    pub fn list(&self) -> Vec<SessionSummary> {
        let inner = self.lock();
        let mut sessions: Vec<SessionSummary> = inner
            .documents
            .values()
            .map(SessionDocument::summary)
            .collect();
        sessions.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
        sessions
    }

    pub fn create(&self) -> Result<SessionSummary, AppError> {
        let mut inner = self.lock();
        let document = new_document();
        let summary = document.summary();
        inner.documents.insert(summary.id.clone(), document);
        inner.active = Some(summary.id.clone());
        persist(&mut inner, &summary.id)?;
        Ok(summary)
    }

    pub fn rename(&self, session_id: &str, title: &str) -> Result<SessionSummary, AppError> {
        validate_id(session_id)?;
        let title = title.trim();
        if title.is_empty() || title.chars().count() > TITLE_LIMIT {
            return Err(AppError::configuration(
                "The title must be 1-60 characters.",
            ));
        }
        let mut inner = self.lock();
        let timestamp = now_iso();
        let document = inner
            .documents
            .get_mut(session_id)
            .ok_or_else(|| AppError::not_found("That chat does not exist."))?;
        document.title = title.to_owned();
        document.custom_title = true;
        document.updated_at = timestamp;
        let summary = document.summary();
        persist(&mut inner, session_id)?;
        Ok(summary)
    }

    /// Deletes one session and returns the active session after removal.
    ///
    /// All-or-nothing: the filesystem goes first, so a removal failure leaves
    /// memory and the index untouched; an index write that fails after the
    /// in-memory map changed is rolled back before the error is returned.
    pub fn delete(&self, session_id: &str) -> Result<SessionSummary, AppError> {
        validate_id(session_id)?;
        let mut inner = self.lock();
        if !inner.documents.contains_key(session_id) {
            return Err(AppError::not_found("That chat does not exist."));
        }

        let path = session_path(&inner.directory, session_id);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(AppError::internal(format!(
                    "The chat history could not be deleted ({}).",
                    error.kind()
                )))
            }
        }
        let attachments = attachments_path(&inner.directory, session_id);
        match std::fs::remove_dir_all(&attachments) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(AppError::internal(format!(
                    "The chat history could not be deleted ({}).",
                    error.kind()
                )))
            }
        }

        // Only now does the in-memory state change; `removed` keeps the
        // document so a failed index write can put it back.
        let previous_active = inner.active.clone();
        let Some(removed) = inner.documents.remove(session_id) else {
            return Err(AppError::not_found("That chat does not exist."));
        };
        if inner.active.as_deref() == Some(session_id) {
            inner.active = newest_id(&inner.documents);
        }
        let created = if inner.documents.is_empty() {
            let document = new_document();
            let id = document.id.clone();
            inner.documents.insert(id.clone(), document);
            inner.active = Some(id.clone());
            Some(id)
        } else {
            None
        };
        let written = match &created {
            Some(id) => persist(&mut inner, id),
            None => persist_index(&mut inner),
        };
        if let Err(error) = written {
            if let Some(id) = created {
                inner.documents.remove(&id);
            }
            inner.documents.insert(session_id.to_owned(), removed);
            inner.active = previous_active;
            return Err(error);
        }
        inner
            .active
            .as_ref()
            .and_then(|id| inner.documents.get(id))
            .map(SessionDocument::summary)
            .ok_or_else(|| AppError::internal("The active chat could not be selected."))
    }

    pub fn activate(&self, session_id: &str) -> Result<SessionSnapshot, AppError> {
        validate_id(session_id)?;
        let mut inner = self.lock();
        let snapshot = inner
            .documents
            .get(session_id)
            .map(SessionDocument::snapshot)
            .ok_or_else(|| AppError::not_found("That chat does not exist."))?;
        inner.active = Some(session_id.to_owned());
        persist_index(&mut inner)?;
        Ok(snapshot)
    }

    pub fn get(&self, session_id: &str) -> Result<SessionSnapshot, AppError> {
        validate_id(session_id)?;
        let inner = self.lock();
        inner
            .documents
            .get(session_id)
            .map(SessionDocument::snapshot)
            .ok_or_else(|| AppError::not_found("That chat does not exist."))
    }

    pub fn prompt_history(&self, session_id: &str) -> Result<Vec<String>, AppError> {
        validate_id(session_id)?;
        let inner = self.lock();
        inner
            .documents
            .get(session_id)
            .map(|document| document.prompt_history.clone())
            .ok_or_else(|| AppError::not_found("That chat does not exist."))
    }

    pub fn snapshot_of_active(&self) -> Option<SessionSnapshot> {
        let inner = self.lock();
        inner
            .active
            .as_ref()
            .and_then(|id| inner.documents.get(id))
            .map(SessionDocument::snapshot)
    }

    pub fn append_user_message(
        &self,
        session_id: &str,
        text: &str,
        attachments: &[StoredAttachment],
    ) -> Result<StoredMessage, AppError> {
        validate_id(session_id)?;
        let mut inner = self.lock();
        let timestamp = now_iso();
        let document = inner
            .documents
            .get_mut(session_id)
            .ok_or_else(|| AppError::not_found("That chat does not exist."))?;

        let is_first_user_message = !document
            .messages
            .iter()
            .any(|message| message.role == MessageRole::User);
        let message = StoredMessage {
            id: Uuid::new_v4().to_string(),
            role: MessageRole::User,
            content: text.to_owned(),
            created_at: timestamp.clone(),
            status: MessageStatus::Complete,
            error: None,
            metadata: None,
            tool_calls: None,
            ui_state: None,
            attachments: (!attachments.is_empty()).then(|| attachments.to_vec()),
            files: None,
        };
        if !text.trim().is_empty()
            && document.prompt_history.last().map(String::as_str) != Some(text)
        {
            document.prompt_history.push(text.to_owned());
            if document.prompt_history.len() > PROMPT_HISTORY_LIMIT {
                let excess = document.prompt_history.len() - PROMPT_HISTORY_LIMIT;
                document.prompt_history.drain(..excess);
            }
        }
        document.messages.push(message.clone());
        document.updated_at = timestamp;
        if is_first_user_message && !document.custom_title {
            document.title = derive_title(text);
        }
        persist(&mut inner, session_id)?;
        Ok(message)
    }

    pub fn begin_assistant_message(&self, session_id: &str) -> Result<StoredMessage, AppError> {
        validate_id(session_id)?;
        let mut inner = self.lock();
        let timestamp = now_iso();
        let document = inner
            .documents
            .get_mut(session_id)
            .ok_or_else(|| AppError::not_found("That chat does not exist."))?;
        let message = StoredMessage {
            id: Uuid::new_v4().to_string(),
            role: MessageRole::Assistant,
            content: String::new(),
            created_at: timestamp.clone(),
            status: MessageStatus::Streaming,
            error: None,
            metadata: None,
            tool_calls: None,
            ui_state: None,
            attachments: None,
            files: None,
        };
        document.messages.push(message.clone());
        document.updated_at = timestamp;
        persist(&mut inner, session_id)?;
        Ok(message)
    }

    pub fn append_delta(&self, session_id: &str, message_id: &str, content: &str) {
        let mut inner = self.lock();
        let Some(document) = inner.documents.get_mut(session_id) else {
            return;
        };
        let Some(message) = document
            .messages
            .iter_mut()
            .find(|message| message.id == message_id)
        else {
            return;
        };
        message.content.push_str(content);
        document.updated_at = now_iso();
    }

    /// Attaches bounded response metadata to a message; malformed data is dropped.
    pub fn set_message_metadata(
        &self,
        session_id: &str,
        message_id: &str,
        metadata: serde_json::Value,
    ) -> Result<(), AppError> {
        if !metadata.is_object() {
            return Ok(());
        }
        let size = serde_json::to_vec(&metadata)
            .map(|bytes| bytes.len())
            .unwrap_or(usize::MAX);
        if size > crate::protocol::MAX_METADATA_BYTES {
            return Ok(());
        }
        self.update_message(session_id, message_id, |message| {
            message.metadata = Some(metadata);
        })
    }

    /// Appends one bounded tool-call record to a message.
    pub fn append_tool_call(
        &self,
        session_id: &str,
        message_id: &str,
        call: serde_json::Value,
    ) -> Result<(), AppError> {
        if !call.is_object() {
            return Ok(());
        }
        self.update_message(session_id, message_id, |message| {
            let mut calls = match message.tool_calls.take() {
                Some(serde_json::Value::Array(calls)) => calls,
                _ => Vec::new(),
            };
            if calls.len() >= 100 {
                return;
            }
            calls.push(call);
            let candidate = serde_json::Value::Array(calls);
            if serde_json::to_vec(&candidate)
                .map(|bytes| bytes.len() > 256 * 1024)
                .unwrap_or(true)
            {
                return;
            }
            message.tool_calls = Some(candidate);
        })
    }

    /// Appends one file offer to an assistant message, deduplicated by id.
    pub fn append_file_ref(
        &self,
        session_id: &str,
        message_id: &str,
        mut file: StoredFileRef,
    ) -> Result<(), AppError> {
        if file
            .preview
            .as_deref()
            .is_some_and(|preview| !crate::protocol::valid_file_ref_preview(preview))
        {
            file.preview = None;
        }
        self.update_message(session_id, message_id, |message| {
            let files = message.files.get_or_insert_with(Vec::new);
            if files.len() >= 100 || files.iter().any(|entry| entry.id == file.id) {
                return;
            }
            files.push(file);
        })
    }

    /// Stores bounded UI state with the message.
    pub fn set_ui_state(
        &self,
        session_id: &str,
        message_id: &str,
        state: serde_json::Value,
    ) -> Result<(), AppError> {
        if !state.is_object() {
            return Ok(());
        }
        if serde_json::to_vec(&state)
            .map(|bytes| bytes.len() > 256 * 1024)
            .unwrap_or(true)
        {
            return Ok(());
        }
        self.update_message(session_id, message_id, |message| {
            message.ui_state = Some(state);
        })
    }

    fn update_message(
        &self,
        session_id: &str,
        message_id: &str,
        update: impl FnOnce(&mut StoredMessage),
    ) -> Result<(), AppError> {
        validate_id(session_id)?;
        let mut inner = self.lock();
        let document = inner
            .documents
            .get_mut(session_id)
            .ok_or_else(|| AppError::not_found("That chat does not exist."))?;
        let message = document
            .messages
            .iter_mut()
            .find(|message| message.id == message_id)
            .ok_or_else(|| AppError::not_found("That message does not exist."))?;
        update(message);
        document.updated_at = now_iso();
        persist(&mut inner, session_id)
    }

    pub fn complete_assistant(&self, session_id: &str, message_id: &str) -> Result<(), AppError> {
        self.finish(session_id, message_id, MessageStatus::Complete, None)
    }

    pub fn fail_assistant(
        &self,
        session_id: &str,
        message_id: &str,
        code: ErrorCode,
        message: &str,
    ) -> Result<(), AppError> {
        self.finish(
            session_id,
            message_id,
            MessageStatus::Failed,
            Some(StoredError {
                code: code.as_str().to_owned(),
                message: message.to_owned(),
            }),
        )
    }

    pub fn fail_pending(
        &self,
        session_id: &str,
        code: ErrorCode,
        message: &str,
    ) -> Result<(), AppError> {
        let mut inner = self.lock();
        let Some(document) = inner.documents.get_mut(session_id) else {
            return Ok(());
        };
        for entry in document.messages.iter_mut().rev() {
            if entry.status == MessageStatus::Streaming {
                entry.status = MessageStatus::Failed;
                entry.error = Some(StoredError {
                    code: code.as_str().to_owned(),
                    message: message.to_owned(),
                });
                break;
            }
        }
        document.updated_at = now_iso();
        persist(&mut inner, session_id)
    }

    pub fn interrupt_streaming(&self) {
        let mut inner = self.lock();
        let ids: Vec<String> = inner
            .documents
            .iter()
            .filter(|(_, document)| {
                document
                    .messages
                    .iter()
                    .any(|message| message.status == MessageStatus::Streaming)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(document) = inner.documents.get_mut(&id) {
                for message in &mut document.messages {
                    if message.status == MessageStatus::Streaming {
                        message.status = MessageStatus::Interrupted;
                    }
                }
                let _ = persist(&mut inner, &id);
            }
        }
    }

    fn finish(
        &self,
        session_id: &str,
        message_id: &str,
        status: MessageStatus,
        error: Option<StoredError>,
    ) -> Result<(), AppError> {
        validate_id(session_id)?;
        let mut inner = self.lock();
        let document = inner
            .documents
            .get_mut(session_id)
            .ok_or_else(|| AppError::not_found("That chat does not exist."))?;
        let Some(message) = document
            .messages
            .iter_mut()
            .find(|message| message.id == message_id)
        else {
            return Err(AppError::not_found("That message does not exist."));
        };
        message.status = status;
        message.error = error;
        document.updated_at = now_iso();
        persist(&mut inner, session_id)
    }

    /// Persistence work performed by this store (measurement tests only).
    #[cfg(test)]
    fn write_stats(&self) -> WriteStats {
        self.lock().stats
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn validate_id(session_id: &str) -> Result<(), AppError> {
    if is_valid_session_id(session_id) {
        Ok(())
    } else {
        Err(AppError::configuration("Invalid session id."))
    }
}

fn new_document() -> SessionDocument {
    let timestamp = now_iso();
    SessionDocument {
        id: Uuid::new_v4().to_string(),
        title: FALLBACK_TITLE.to_owned(),
        created_at: timestamp.clone(),
        updated_at: timestamp,
        custom_title: false,
        prompt_history: Vec::new(),
        messages: Vec::new(),
    }
}

fn newest_id(documents: &BTreeMap<String, SessionDocument>) -> Option<String> {
    documents
        .values()
        .max_by(|left, right| left.updated_at.cmp(&right.updated_at))
        .map(|document| document.id.clone())
}

fn persist(inner: &mut Inner, session_id: &str) -> Result<(), AppError> {
    let Some(document) = inner.documents.get(session_id) else {
        return Ok(());
    };
    let bytes = serde_json::to_vec(document)
        .map_err(|_| AppError::internal("The chat history could not be encoded."))?;
    #[cfg(test)]
    {
        inner.stats.document_bytes += bytes.len();
        inner.stats.document_writes += 1;
    }
    let path = session_path(&inner.directory, session_id);
    write_off_worker(path, bytes, "The chat history could not be saved")?;
    persist_index(inner)
}

/// Runs one fsync-backed write on the blocking pool instead of the caller's
/// async worker, so a persistence write never stalls unrelated futures.
/// `block_in_place` lets the runtime move the worker's remaining tasks away.
fn write_off_worker(path: PathBuf, bytes: Vec<u8>, message: &'static str) -> Result<(), AppError> {
    let failure =
        |error: std::io::Error| AppError::internal(format!("{message} ({}).", error.kind()));
    let write = move || atomic_file::write_private(&path, &bytes);
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            let joined =
                tokio::task::block_in_place(|| handle.block_on(tokio::task::spawn_blocking(write)));
            match joined {
                Ok(result) => result.map_err(failure),
                Err(_) => Err(AppError::internal(format!("{message}."))),
            }
        }
        _ => write().map_err(failure),
    }
}

pub fn attachments_path(directory: &Path, session_id: &str) -> PathBuf {
    directory.join("attachments").join(session_id)
}

impl SessionStore {
    /// Stores attachment bytes under the session's private directory.
    pub fn save_attachment(
        &self,
        session_id: &str,
        attachment_id: &str,
        bytes: &[u8],
    ) -> Result<PathBuf, AppError> {
        validate_id(session_id)?;
        if !is_valid_id(attachment_id) {
            return Err(AppError::configuration("Invalid attachment id."));
        }
        if bytes.is_empty() || bytes.len() > MAX_ATTACHMENT_BYTES {
            return Err(AppError::configuration("Invalid attachment size."));
        }
        let inner = self.lock();
        if !inner.documents.contains_key(session_id) {
            return Err(AppError::not_found("That chat does not exist."));
        }
        let directory = attachments_path(&inner.directory, session_id);
        atomic_file::prepare_private_dir(&directory).map_err(|error| {
            AppError::internal(format!(
                "The attachment directory could not be prepared ({}).",
                error.kind()
            ))
        })?;
        let path = directory.join(format!("{attachment_id}.bin"));
        atomic_file::write_private(&path, bytes).map_err(|error| {
            AppError::internal(format!(
                "The attachment could not be saved ({}).",
                error.kind()
            ))
        })?;
        Ok(path)
    }

    /// Reads at most `max_bytes` of a stored attachment.
    pub fn read_attachment(
        &self,
        session_id: &str,
        attachment_id: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, AppError> {
        validate_id(session_id)?;
        if !is_valid_id(attachment_id) {
            return Err(AppError::configuration("Invalid attachment id."));
        }
        let inner = self.lock();
        if !inner.documents.contains_key(session_id) {
            return Err(AppError::not_found("That chat does not exist."));
        }
        let path =
            attachments_path(&inner.directory, session_id).join(format!("{attachment_id}.bin"));
        let bytes = atomic_file::read_private(&path)
            .map_err(|_| AppError::not_found("That attachment does not exist."))?;
        if bytes.len() > max_bytes {
            return Err(AppError::configuration(
                "The attachment exceeds the preview limit.",
            ));
        }
        Ok(bytes)
    }
}

fn persist_index(inner: &mut Inner) -> Result<(), AppError> {
    let mut sessions: Vec<SessionSummary> = inner
        .documents
        .values()
        .map(SessionDocument::summary)
        .collect();
    sessions.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    let index = SessionIndex {
        version: 1,
        active_session_id: inner.active.clone(),
        sessions,
    };
    let bytes = serde_json::to_vec(&index)
        .map_err(|_| AppError::internal("The chat history index could not be encoded."))?;
    if inner.last_index.as_deref() == Some(bytes.as_slice()) {
        return Ok(());
    }
    #[cfg(test)]
    {
        inner.stats.index_bytes += bytes.len();
        inner.stats.index_writes += 1;
    }
    let written = bytes.clone();
    write_off_worker(
        index_path(&inner.directory),
        bytes,
        "The chat history index could not be saved",
    )?;
    inner.last_index = Some(written);
    Ok(())
}

fn load_index(directory: &Path) -> Result<Option<SessionIndex>, ()> {
    let path = index_path(directory);
    if !path.exists() {
        return Ok(None);
    }
    let bytes = atomic_file::read_private(&path).map_err(|_| ())?;
    let parsed: SessionIndex = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if parsed.version != 1 {
        return Err(());
    }
    Ok(Some(parsed))
}

pub fn index_path(directory: &Path) -> PathBuf {
    directory.join("index.json")
}

pub fn session_path(directory: &Path, session_id: &str) -> PathBuf {
    directory.join(format!("{session_id}.json"))
}

pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn derive_title(text: &str) -> String {
    let normalized: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return FALLBACK_TITLE.to_owned();
    }
    if normalized.chars().count() <= TITLE_LIMIT {
        return normalized;
    }
    let mut shortened: String = normalized.chars().take(TITLE_LIMIT - 1).collect();
    shortened.push('…');
    shortened
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_lists_and_reloads_sessions() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        assert_eq!(store.list().len(), 1);

        let created = store.create().expect("create");
        assert_eq!(store.list().len(), 2);
        let snapshot = store.activate(&created.id).expect("activate");
        assert_eq!(snapshot.session.id, created.id);

        let restarted = SessionStore::new(dir.path());
        restarted.initialize().expect("reload");
        let ids: Vec<String> = restarted.list().into_iter().map(|s| s.id).collect();
        assert!(ids.contains(&created.id));
    }

    #[test]
    fn appends_messages_and_derives_the_title() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        let user = store
            .append_user_message(&session.id, "  Hello   Yggdrasil  ", &[])
            .expect("user");
        assert_eq!(user.content, "  Hello   Yggdrasil  ");
        let assistant = store
            .begin_assistant_message(&session.id)
            .expect("assistant");
        store.append_delta(&session.id, &assistant.id, "Hi");
        store.append_delta(&session.id, &assistant.id, " there");
        store
            .complete_assistant(&session.id, &assistant.id)
            .expect("complete");

        let snapshot = store.get(&session.id).expect("snapshot");
        assert_eq!(snapshot.session.title, "Hello Yggdrasil");
        assert_eq!(snapshot.messages.len(), 2);
        assert_eq!(snapshot.messages[1].content, "Hi there");
        assert_eq!(snapshot.messages[1].status, MessageStatus::Complete);
    }

    #[test]
    fn persists_file_ref_previews_and_drops_invalid_stored_previews() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        let assistant = store
            .begin_assistant_message(&session.id)
            .expect("assistant");
        let valid = "/9j/AA==".to_owned();
        store
            .append_file_ref(
                &session.id,
                &assistant.id,
                StoredFileRef {
                    id: "file-1".to_owned(),
                    tool_call_id: String::new(),
                    name: "photo.png".to_owned(),
                    mime: "image/png".to_owned(),
                    size: 4096,
                    preview: Some(valid.clone()),
                },
            )
            .expect("file ref");
        store
            .append_file_ref(
                &session.id,
                &assistant.id,
                StoredFileRef {
                    id: "file-invalid-append".to_owned(),
                    tool_call_id: String::new(),
                    name: "bad.png".to_owned(),
                    mime: "image/png".to_owned(),
                    size: 1024,
                    preview: Some("not base64!".to_owned()),
                },
            )
            .expect("invalid preview append");
        let snapshot = store.get(&session.id).expect("snapshot");
        let files = snapshot.messages[0].files.as_ref().expect("files");
        assert_eq!(files[0].preview.as_deref(), Some(valid.as_str()));
        assert_eq!(files[1].preview, None);

        let restarted = SessionStore::new(dir.path());
        restarted.initialize().expect("reload");
        let snapshot = restarted.get(&session.id).expect("reloaded");
        let files = snapshot.messages[0].files.as_ref().expect("files");
        assert_eq!(files[0].preview.as_deref(), Some(valid.as_str()));
        assert_eq!(files[1].preview, None);

        let path = session_path(dir.path(), &session.id);
        let mut raw: serde_json::Value =
            serde_json::from_slice(&atomic_file::read_private(&path).expect("read")).expect("json");
        let stored_files = raw["messages"][0]["files"].as_array_mut().expect("files");
        stored_files.truncate(1);
        stored_files[0]["preview"] = serde_json::json!("not base64!");
        stored_files.push(serde_json::json!({
            "id": "file-2",
            "toolCallId": "",
            "name": "legacy.jpg",
            "mime": "image/jpeg",
            "size": 2048,
        }));
        stored_files.push(serde_json::json!({
            "id": "file-3",
            "toolCallId": "",
            "name": "typed.png",
            "mime": "image/png",
            "size": 1024,
            "preview": 7,
        }));
        stored_files.push(serde_json::json!({
            "id": "file-4",
            "toolCallId": "",
            "name": "valid.jpg",
            "mime": "image/jpeg",
            "size": 1024,
            "preview": "/9j/AA==",
        }));
        atomic_file::write_private(&path, &serde_json::to_vec(&raw).expect("encode"))
            .expect("write");

        let reloaded = SessionStore::new(dir.path());
        reloaded.initialize().expect("reload edited");
        let snapshot = reloaded.get(&session.id).expect("reloaded edited");
        let files = snapshot.messages[0].files.as_ref().expect("files");
        assert_eq!(
            files
                .iter()
                .map(|file| file.id.as_str())
                .collect::<Vec<_>>(),
            vec!["file-1", "file-2", "file-3", "file-4"]
        );
        assert!(files[0].preview.is_none());
        assert!(files[1].preview.is_none());
        assert!(files[2].preview.is_none());
        assert_eq!(files[3].preview.as_deref(), Some("/9j/AA=="));
    }

    #[test]
    fn marks_a_streaming_message_interrupted_after_restart() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        store
            .begin_assistant_message(&session.id)
            .expect("assistant");

        let restarted = SessionStore::new(dir.path());
        restarted.initialize().expect("reload");
        let snapshot = restarted.get(&session.id).expect("snapshot");
        assert_eq!(snapshot.messages[0].status, MessageStatus::Interrupted);
    }

    #[test]
    fn preserves_partial_text_on_failure() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        let assistant = store
            .begin_assistant_message(&session.id)
            .expect("assistant");
        store.append_delta(&session.id, &assistant.id, "partial");
        store
            .fail_assistant(&session.id, &assistant.id, ErrorCode::Timeout, "timed out")
            .expect("fail");
        let snapshot = store.get(&session.id).expect("snapshot");
        assert_eq!(snapshot.messages[0].content, "partial");
        assert_eq!(snapshot.messages[0].status, MessageStatus::Failed);
        assert_eq!(
            snapshot.messages[0].error.as_ref().expect("error").code,
            "timeout"
        );
    }

    #[test]
    fn rejects_unsafe_session_ids() {
        for id in ["../escape", "a/b", "", "a..b"] {
            assert!(validate_id(id).is_err(), "{id:?} must be rejected");
        }
    }

    #[test]
    fn persists_metadata_tool_calls_and_ui_state_across_restart() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        let assistant = store
            .begin_assistant_message(&session.id)
            .expect("assistant");
        store
            .set_message_metadata(
                &session.id,
                &assistant.id,
                serde_json::json!({
                    "schema": 1,
                    "generated_at": "2026-12-08T10:00:00.000Z",
                    "latency_ms": 5
                }),
            )
            .expect("metadata");
        store
            .append_tool_call(
                &session.id,
                &assistant.id,
                serde_json::json!({"id": "c1", "name": "read_file"}),
            )
            .expect("tool");
        store
            .set_ui_state(
                &session.id,
                &assistant.id,
                serde_json::json!({"open": true}),
            )
            .expect("ui");
        // Malformed optional payloads are ignored, not fatal.
        assert!(store
            .set_message_metadata(&session.id, &assistant.id, serde_json::json!("bad"))
            .is_ok());
        store
            .complete_assistant(&session.id, &assistant.id)
            .expect("complete");

        let restarted = SessionStore::new(dir.path());
        restarted.initialize().expect("reload");
        let message = restarted.get(&session.id).expect("snapshot").messages[0].clone();
        assert_eq!(message.metadata.expect("metadata")["latency_ms"], 5);
        assert_eq!(message.tool_calls.expect("tools")[0]["name"], "read_file");
        assert_eq!(message.ui_state.expect("ui")["open"], true);
    }

    #[test]
    fn stores_and_reads_session_attachments() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        store
            .save_attachment(&session.id, "a1", b"hello")
            .expect("save");
        assert_eq!(
            store
                .read_attachment(&session.id, "a1", 1024)
                .expect("read"),
            b"hello"
        );
        assert!(store.read_attachment(&session.id, "missing", 1024).is_err());
        assert!(store.read_attachment(&session.id, "a1", 2).is_err());
        let long_id = "a".repeat(65);
        for bad in ["../x", "a/b", "", long_id.as_str()] {
            assert!(
                store.save_attachment(&session.id, bad, b"x").is_err(),
                "{bad:?} must be rejected"
            );
            assert!(store.read_attachment(&session.id, bad, 1024).is_err());
        }
        assert!(store.save_attachment("missing", "a1", b"x").is_err());
        store.delete(&session.id).expect("delete");
        assert!(!attachments_path(dir.path(), &session.id).exists());
    }

    #[test]
    fn prompt_history_is_bounded_deduplicated_and_survives_restart() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        store
            .append_user_message(&session.id, "one", &[])
            .expect("one");
        store
            .append_user_message(&session.id, "two", &[])
            .expect("two");
        store
            .append_user_message(&session.id, "two", &[])
            .expect("dup");
        for index in 0..PROMPT_HISTORY_LIMIT + 5 {
            store
                .append_user_message(&session.id, &format!("prompt {index}"), &[])
                .expect("bound");
        }

        let restarted = SessionStore::new(dir.path());
        restarted.initialize().expect("reload");
        let history = restarted.prompt_history(&session.id).expect("history");
        assert_eq!(history.len(), PROMPT_HISTORY_LIMIT);
        assert_eq!(history.last().map(String::as_str), Some("prompt 104"));
        let snapshot = restarted.get(&session.id).expect("snapshot");
        assert_eq!(snapshot.session.title, "one");
    }

    #[test]
    fn rename_sets_a_custom_title_that_survives_new_messages() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        let renamed = store.rename(&session.id, "  Project X  ").expect("rename");
        assert_eq!(renamed.title, "Project X");
        store
            .append_user_message(&session.id, "hello there", &[])
            .expect("append");
        assert_eq!(
            store.get(&session.id).expect("snapshot").session.title,
            "Project X"
        );
        assert!(store.rename(&session.id, "  ").is_err());
        assert!(store
            .rename(&session.id, &"x".repeat(TITLE_LIMIT + 1))
            .is_err());
    }

    #[test]
    fn delete_removes_the_file_and_selects_the_most_recent_remaining() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let first = store.list()[0].id.clone();
        let second = store.create().expect("create").id;
        store
            .append_user_message(&first, "older", &[])
            .expect("append first");
        store
            .append_user_message(&second, "newer", &[])
            .expect("append second");

        let active = store.delete(&second).expect("delete");
        assert_eq!(active.id, first);
        assert_eq!(store.list().len(), 1);
        assert!(!session_path(dir.path(), &second).exists());

        let recreated = store.delete(&first).expect("delete last");
        assert_eq!(store.list().len(), 1);
        assert_eq!(recreated.id, store.list()[0].id);
        assert!(store.delete("missing").is_err());
    }

    #[test]
    fn loads_the_current_release_shape_and_writes_an_index() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("legacy.json");
        let legacy = serde_json::json!({
            "id": "legacy",
            "title": "Legacy chat",
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-02T00:00:00.000Z",
            "messages": [{
                "id": "m1",
                "role": "user",
                "content": "hello",
                "createdAt": "2026-01-01T00:00:00.000Z",
                "status": "complete",
                "futureField": {"ignored": true}
            }],
            "futureDocumentField": 1
        });
        atomic_file::write_private(&path, &serde_json::to_vec(&legacy).expect("legacy"))
            .expect("write");

        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let snapshot = store.get("legacy").expect("legacy");
        assert_eq!(snapshot.messages[0].content, "hello");
        assert_eq!(snapshot.session.title, "Legacy chat");
        let index: SessionIndex =
            serde_json::from_slice(&std::fs::read(index_path(dir.path())).expect("index"))
                .expect("index json");
        assert!(index.sessions.iter().any(|session| session.id == "legacy"));
    }

    #[test]
    fn restores_the_active_session_from_the_index() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let first = store.list()[0].id.clone();
        let second = store.create().expect("create").id;
        store.activate(&first).expect("activate");

        let restarted = SessionStore::new(dir.path());
        restarted.initialize().expect("reload");
        assert_eq!(
            restarted.snapshot_of_active().expect("active").session.id,
            first
        );
        assert_ne!(first, second);
    }

    #[test]
    fn preserves_a_corrupt_index_and_reports_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let path = index_path(dir.path());
        atomic_file::write_private(&path, b"not json").expect("write");

        let restarted = SessionStore::new(dir.path());
        restarted.initialize().expect("reload");
        assert_eq!(std::fs::read(&path).expect("preserved"), b"not json");
        assert!(restarted
            .warnings()
            .iter()
            .any(|warning| warning.contains("index")));
    }

    #[test]
    fn does_not_warn_about_the_index_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        atomic_file::write_private(
            &index_path(dir.path()),
            br#"{"version":1,"activeSessionId":null,"sessions":[]}"#,
        )
        .expect("write index");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        assert!(!store
            .warnings()
            .iter()
            .any(|warning| warning.contains("saved chat")));
    }

    #[test]
    fn a_failed_deletion_changes_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        store
            .append_user_message(&session.id, "keep me", &[])
            .expect("append");

        // A directory where the transcript file should be makes removal fail.
        let path = session_path(dir.path(), &session.id);
        std::fs::remove_file(&path).expect("clear");
        std::fs::create_dir(&path).expect("obstacle");

        assert!(store.delete(&session.id).is_err());
        assert!(store.list().iter().any(|entry| entry.id == session.id));
        let snapshot = store.get(&session.id).expect("still readable");
        assert_eq!(snapshot.messages.len(), 1);
        assert_eq!(snapshot.messages[0].content, "keep me");
        let index: SessionIndex =
            serde_json::from_slice(&std::fs::read(index_path(dir.path())).expect("index"))
                .expect("index json");
        assert!(index.sessions.iter().any(|entry| entry.id == session.id));
    }

    #[test]
    fn a_failed_deletion_is_retryable_and_leaves_no_stray_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        store
            .append_user_message(&session.id, "keep me", &[])
            .expect("append");
        let path = session_path(dir.path(), &session.id);
        std::fs::remove_file(&path).expect("clear");
        std::fs::create_dir(&path).expect("obstacle");

        assert!(store.delete(&session.id).is_err());
        std::fs::remove_dir(&path).expect("clear the obstacle");
        store.delete(&session.id).expect("retry");
        assert!(!store.list().iter().any(|entry| entry.id == session.id));
        assert!(!path.exists());
        let strays: Vec<String> = std::fs::read_dir(dir.path())
            .expect("dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp"))
            .collect();
        assert!(strays.is_empty(), "stray files: {strays:?}");
    }

    #[test]
    fn loads_a_pretty_printed_legacy_document() {
        let dir = tempfile::tempdir().expect("temp dir");
        let document = serde_json::json!({
            "id": "pretty",
            "title": "Pretty chat",
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-02T00:00:00.000Z",
            "messages": [{
                "id": "m1",
                "role": "user",
                "content": "spaced out",
                "createdAt": "2026-01-01T00:00:00.000Z",
                "status": "complete"
            }]
        });
        atomic_file::write_private(
            &session_path(dir.path(), "pretty"),
            &serde_json::to_vec_pretty(&document).expect("pretty"),
        )
        .expect("write");

        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        assert_eq!(
            store.get("pretty").expect("legacy").messages[0].content,
            "spaced out"
        );
    }

    #[test]
    fn an_unchanged_index_is_not_rewritten() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        store
            .begin_assistant_message(&session.id)
            .expect("assistant");

        // A recovery write changes the document but not `updatedAt`, so the
        // index bytes stay identical and the index must not be written again.
        let before = store.write_stats().index_writes;
        store.interrupt_streaming();
        assert_eq!(store.write_stats().index_writes, before);

        // A session-visible change still writes it, exactly once.
        store.create().expect("create second");
        assert_eq!(store.write_stats().index_writes, before + 1);
    }

    #[test]
    fn concurrent_writers_keep_the_index_valid() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let first = store.create().expect("create").id;
        let second = store.create().expect("create").id;

        std::thread::scope(|scope| {
            for id in [&first, &second] {
                let store = store.clone();
                scope.spawn(move || {
                    for index in 0..25 {
                        store
                            .append_user_message(id, &format!("prompt {index}"), &[])
                            .expect("append");
                    }
                });
            }
        });

        let index: SessionIndex =
            serde_json::from_slice(&std::fs::read(index_path(dir.path())).expect("index"))
                .expect("valid index");
        assert_eq!(index.sessions.len(), store.list().len());
        assert_eq!(store.get(&first).expect("first").messages.len(), 25);
        assert_eq!(store.get(&second).expect("second").messages.len(), 25);

        let restarted = SessionStore::new(dir.path());
        restarted.initialize().expect("reload");
        assert_eq!(restarted.get(&first).expect("first").messages.len(), 25);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn persists_from_a_multi_thread_runtime() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        store
            .append_user_message(&session.id, "off worker", &[])
            .expect("append");

        let restarted = SessionStore::new(dir.path());
        restarted.initialize().expect("reload");
        assert_eq!(
            restarted.get(&session.id).expect("snapshot").messages[0].content,
            "off worker"
        );
    }

    #[test]
    fn skips_a_corrupt_session_file_without_deleting_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let path = session_path(dir.path(), "corrupt");
        atomic_file::write_private(&path, b"not json").expect("write");
        let restarted = SessionStore::new(dir.path());
        restarted.initialize().expect("reload");
        assert!(path.exists());
        assert!(restarted
            .warnings()
            .iter()
            .any(|warning| warning.contains("saved chat")));
    }

    /// Measurement for PERF-5/HYG-2 (design D10). Run with
    /// `cargo test --features stub -- --ignored --nocapture`.
    #[test]
    #[ignore = "measurement, run explicitly"]
    fn measures_persistence_work_for_200_tool_calls() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        store.initialize().expect("init");
        let session = store.create().expect("create");
        let assistant = store
            .begin_assistant_message(&session.id)
            .expect("assistant");
        store.append_delta(&session.id, &assistant.id, "collecting\n");

        let before = store.write_stats();
        for index in 0..200 {
            store
                .append_tool_call(
                    &session.id,
                    &assistant.id,
                    serde_json::json!({
                        "id": format!("call-{index}"),
                        "name": "read_file",
                        "arguments": {"path": "src-tauri/src/client.rs", "start": index},
                    }),
                )
                .expect("tool call");
        }
        let stats = store.write_stats();
        println!(
            "[measure sessions] document_bytes={} index_bytes={} document_writes={} index_writes={} fsyncs={}",
            stats.document_bytes - before.document_bytes,
            stats.index_bytes - before.index_bytes,
            stats.document_writes - before.document_writes,
            stats.index_writes - before.index_writes,
            stats.fsyncs() - before.fsyncs()
        );
        assert!(stats.document_bytes > before.document_bytes);
    }
}
