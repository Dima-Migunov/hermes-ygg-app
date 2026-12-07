use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::{AppError, ErrorCode};
use crate::protocol::is_valid_session_id;
use crate::storage::atomic_file;

pub const FALLBACK_TITLE: &str = "New chat";
pub const TITLE_LIMIT: usize = 60;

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
pub struct StoredMessage {
    pub id: String,
    pub role: MessageRole,
    pub content: String,
    pub created_at: String,
    pub status: MessageStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<StoredError>,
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
    messages: Vec<StoredMessage>,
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
            persist(&inner, id)?;
        }

        if inner.documents.is_empty() {
            let document = new_document();
            let id = document.id.clone();
            inner.documents.insert(id.clone(), document);
            inner.active = Some(id.clone());
            persist(&inner, &id)?;
        } else if inner.active.is_none() {
            inner.active = newest_id(&inner.documents);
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
        persist(&inner, &summary.id)?;
        Ok(summary)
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
        };
        document.messages.push(message.clone());
        document.updated_at = timestamp;
        if is_first_user_message {
            document.title = derive_title(text);
        }
        persist(&inner, session_id)?;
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
        };
        document.messages.push(message.clone());
        document.updated_at = timestamp;
        persist(&inner, session_id)?;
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
        persist(&inner, session_id)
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
                let _ = persist(&inner, &id);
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
        persist(&inner, session_id)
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
        messages: Vec::new(),
    }
}

fn newest_id(documents: &BTreeMap<String, SessionDocument>) -> Option<String> {
    documents
        .values()
        .max_by(|left, right| left.updated_at.cmp(&right.updated_at))
        .map(|document| document.id.clone())
}

fn persist(inner: &Inner, session_id: &str) -> Result<(), AppError> {
    let Some(document) = inner.documents.get(session_id) else {
        return Ok(());
    };
    let bytes = serde_json::to_vec_pretty(document)
        .map_err(|_| AppError::internal("The chat history could not be encoded."))?;
    atomic_file::write_private(&session_path(&inner.directory, session_id), &bytes).map_err(
        |error| {
            AppError::internal(format!(
                "The chat history could not be saved ({}).",
                error.kind()
            ))
        },
    )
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
            .append_user_message(&session.id, "  Hello   Yggdrasil  ")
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
}
