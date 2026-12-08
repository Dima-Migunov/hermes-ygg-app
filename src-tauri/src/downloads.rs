//! Agent-offered file downloads over the Yggdrasil chunked TCP transfer.
//!
//! At most two transfers run concurrently; the rest wait in `queued`. A paused
//! or interrupted transfer keeps its partial file and resumes from its length.
//! Offers are per connection: after a restart the registry is empty and the
//! assistant must offer the file again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::Serialize;

use crate::errors::AppError;
use crate::events::EventSink;
use crate::identity::Identity;
use crate::protocol::FileRef;

pub const MAX_CONCURRENT_DOWNLOADS: usize = 2;
pub const MAX_PREVIEW_BYTES: u64 = 16 * 1024 * 1024;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadStatus {
    Offered,
    Queued,
    Downloading,
    Paused,
    Interrupted,
    Complete,
    Failed,
    Cancelled,
    Deleted,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadState {
    pub id: String,
    pub tool_call_id: String,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub bytes: u64,
    pub status: DownloadStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

struct Record {
    offer: FileRef,
    path: PathBuf,
    bytes: u64,
    status: DownloadStatus,
    error: Option<String>,
    generation: u64,
}

/// Stores the offer under a readable, extension-bearing name so the OS can
/// choose an opener and the executable guard can see the extension.
fn stored_path(directory: &Path, offer: &FileRef) -> PathBuf {
    let safe = if crate::attachments::is_safe_name(&offer.name) {
        offer.name.as_str()
    } else {
        "download"
    };
    let path = Path::new(safe);
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let suffix = if extension.is_empty() {
        String::new()
    } else {
        format!(".{extension}")
    };
    let stem_limit = 180usize.saturating_sub(suffix.len());
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("download");
    let stem: String = stem.chars().take(stem_limit).collect();
    directory.join(format!("{}-{stem}{suffix}", offer.id))
}

struct Inner {
    order: Vec<String>,
    records: HashMap<String, Record>,
    tasks: HashMap<String, tauri::async_runtime::JoinHandle<()>>,
}

pub struct DownloadManager {
    directory: PathBuf,
    identity: Identity,
    events: Arc<dyn EventSink>,
    slots: Arc<tokio::sync::Semaphore>,
    inner: Mutex<Inner>,
}

impl DownloadManager {
    pub fn new(directory: PathBuf, identity: Identity, events: Arc<dyn EventSink>) -> Self {
        Self {
            directory,
            identity,
            events,
            slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
            inner: Mutex::new(Inner {
                order: Vec::new(),
                records: HashMap::new(),
                tasks: HashMap::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn state_of(record: &Record) -> DownloadState {
        DownloadState {
            id: record.offer.id.clone(),
            tool_call_id: String::new(),
            name: record.offer.name.clone(),
            mime: record.offer.mime.clone(),
            size: record.offer.size,
            bytes: record.bytes,
            status: record.status,
            error: record.error.clone(),
        }
    }

    pub fn register_offer(self: &Arc<Self>, offer: FileRef) -> DownloadState {
        let mut inner = self.lock();
        if let Some(record) = inner.records.get_mut(&offer.id) {
            if record.status == DownloadStatus::Offered {
                record.path = stored_path(&self.directory, &offer);
                record.offer = offer;
            }
            return Self::state_of(record);
        }
        let id = offer.id.clone();
        let path = stored_path(&self.directory, &offer);
        let record = Record {
            offer,
            path,
            bytes: 0,
            status: DownloadStatus::Offered,
            error: None,
            generation: 0,
        };
        let state = Self::state_of(&record);
        inner.order.push(id.clone());
        inner.records.insert(id, record);
        drop(inner);
        self.events.download_state(&state);
        state
    }

    pub fn list(&self) -> Vec<DownloadState> {
        let inner = self.lock();
        inner
            .order
            .iter()
            .filter_map(|id| inner.records.get(id))
            .map(Self::state_of)
            .collect()
    }

    fn set_state(
        &self,
        id: &str,
        generation: u64,
        update: impl FnOnce(&mut Record),
    ) -> Option<DownloadState> {
        let mut inner = self.lock();
        let record = inner.records.get_mut(id)?;
        if record.generation != generation {
            return None;
        }
        update(record);
        let state = Self::state_of(record);
        drop(inner);
        self.events.download_state(&state);
        Some(state)
    }

    pub fn start(
        self: &Arc<Self>,
        file_id: &str,
        local_port: u16,
    ) -> Result<DownloadState, AppError> {
        let mut inner = self.lock();
        let record = inner
            .records
            .get_mut(file_id)
            .ok_or_else(|| AppError::not_found("That file offer no longer exists."))?;
        match record.status {
            DownloadStatus::Downloading | DownloadStatus::Queued => {
                return Ok(Self::state_of(record));
            }
            DownloadStatus::Complete => return Ok(Self::state_of(record)),
            _ => {}
        }
        record.generation += 1;
        let generation = record.generation;
        record.status = DownloadStatus::Queued;
        record.error = None;
        record.bytes = std::fs::metadata(&record.path)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        let offer = record.offer.clone();
        let path = record.path.clone();
        let state = Self::state_of(record);
        drop(inner);
        self.events.download_state(&state);

        let manager = Arc::clone(self);
        let id = file_id.to_owned();
        let handle = tauri::async_runtime::spawn(async move {
            manager.run(id, offer, path, generation, local_port).await;
        });
        self.lock().tasks.insert(file_id.to_owned(), handle);
        Ok(state)
    }

    async fn run(
        self: Arc<Self>,
        id: String,
        offer: FileRef,
        destination: PathBuf,
        generation: u64,
        local_port: u16,
    ) {
        let permit = match Arc::clone(&self.slots).acquire_owned().await {
            Ok(permit) => permit,
            Err(_) => return,
        };
        if self
            .set_state(&id, generation, |record| {
                record.status = DownloadStatus::Downloading
            })
            .is_none()
        {
            return;
        }

        let _ = std::fs::create_dir_all(&self.directory);
        let mut last_emit = Instant::now();
        let manager = Arc::clone(&self);
        let id_for_progress = id.clone();
        let result = crate::client::download_file_with_progress(
            local_port,
            &self.identity,
            &offer,
            &destination,
            None,
            move |bytes| {
                if last_emit.elapsed() < PROGRESS_EMIT_INTERVAL {
                    return;
                }
                last_emit = Instant::now();
                let _ = manager.set_state(&id_for_progress, generation, |record| {
                    record.bytes = bytes;
                });
            },
        )
        .await;

        self.lock().tasks.remove(&id);
        match result {
            Ok(bytes) => {
                self.set_state(&id, generation, |record| {
                    record.bytes = bytes;
                    record.status = DownloadStatus::Complete;
                    record.error = None;
                });
            }
            Err(error) => {
                let bytes = std::fs::metadata(&destination)
                    .map(|metadata| metadata.len())
                    .unwrap_or(0);
                self.set_state(&id, generation, |record| {
                    record.bytes = bytes;
                    record.status = match error.code {
                        crate::errors::ErrorCode::Timeout => DownloadStatus::Interrupted,
                        _ => DownloadStatus::Failed,
                    };
                    record.error = Some(error.message);
                });
            }
        }
        drop(permit);
    }

    pub fn pause(&self, file_id: &str) -> Result<DownloadState, AppError> {
        self.stop(file_id, DownloadStatus::Paused)
    }

    pub fn cancel(&self, file_id: &str) -> Result<DownloadState, AppError> {
        let path = self.path_of(file_id)?;
        self.stop(file_id, DownloadStatus::Cancelled)?;
        let _ = std::fs::remove_file(path);
        self.clear_bytes(file_id, DownloadStatus::Cancelled)
    }

    fn stop(&self, file_id: &str, status: DownloadStatus) -> Result<DownloadState, AppError> {
        let mut inner = self.lock();
        if let Some(task) = inner.tasks.remove(file_id) {
            task.abort();
        }
        let record = inner
            .records
            .get_mut(file_id)
            .ok_or_else(|| AppError::not_found("That download no longer exists."))?;
        record.generation += 1;
        record.status = status;
        record.error = None;
        record.bytes = std::fs::metadata(&record.path)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        let state = Self::state_of(record);
        drop(inner);
        self.events.download_state(&state);
        Ok(state)
    }

    pub fn delete(&self, file_id: &str) -> Result<DownloadState, AppError> {
        let path = self.path_of(file_id)?;
        self.stop(file_id, DownloadStatus::Deleted)?;
        let _ = std::fs::remove_file(path);
        self.clear_bytes(file_id, DownloadStatus::Deleted)
    }

    fn clear_bytes(
        &self,
        file_id: &str,
        status: DownloadStatus,
    ) -> Result<DownloadState, AppError> {
        let mut inner = self.lock();
        let record = inner
            .records
            .get_mut(file_id)
            .ok_or_else(|| AppError::not_found("That download no longer exists."))?;
        record.bytes = 0;
        record.status = status;
        let state = Self::state_of(record);
        drop(inner);
        self.events.download_state(&state);
        Ok(state)
    }

    pub fn path_for(&self, file_id: &str) -> Result<PathBuf, AppError> {
        let inner = self.lock();
        let record = inner
            .records
            .get(file_id)
            .ok_or_else(|| AppError::not_found("That download no longer exists."))?;
        if record.status != DownloadStatus::Complete {
            return Err(AppError::configuration(
                "The file has not finished downloading.",
            ));
        }
        Ok(record.path.clone())
    }

    fn path_of(&self, file_id: &str) -> Result<PathBuf, AppError> {
        self.lock()
            .records
            .get(file_id)
            .map(|record| record.path.clone())
            .ok_or_else(|| AppError::not_found("That download no longer exists."))
    }

    pub fn preview(&self, file_id: &str) -> Result<String, AppError> {
        let path = self.path_for(file_id)?;
        let (mime, size) = {
            let inner = self.lock();
            let record = inner
                .records
                .get(file_id)
                .ok_or_else(|| AppError::not_found("That download no longer exists."))?;
            (record.offer.mime.clone(), record.offer.size)
        };
        if !matches!(
            mime.split(';').next().unwrap_or_default().trim(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ) {
            return Err(AppError::configuration("This file has no image preview."));
        }
        if size > MAX_PREVIEW_BYTES {
            return Err(AppError::configuration(
                "The image is too large to preview.",
            ));
        }
        let bytes = std::fs::read(&path)
            .map_err(|_| AppError::not_found("The downloaded file is missing."))?;
        if bytes.len() as u64 > MAX_PREVIEW_BYTES {
            return Err(AppError::configuration(
                "The image is too large to preview.",
            ));
        }
        Ok(STANDARD.encode(bytes))
    }
}

pub fn save_as(source: &Path, target: &Path) -> Result<(), AppError> {
    std::fs::copy(source, target)
        .map(|_| ())
        .map_err(|_| AppError::internal("The file could not be copied to the chosen location."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::PromptEvent;
    use crate::protocol::ConnectionStatus;
    use std::time::Duration;

    struct NullEvents;

    impl EventSink for NullEvents {
        fn prompt_event(&self, _event: PromptEvent) {}
        fn connection_status(&self, _status: ConnectionStatus) {}
        fn history_changed(&self) {}
        fn download_state(&self, _state: &DownloadState) {}
        fn updater_state(&self, _state: &crate::updater::UpdaterState) {}
        fn notice(&self, _notice: &crate::protocol::AppNotice) {}
    }

    const ZERO_KEY: &str = "00000000000000000000000000000000000000000000000000000000000000003b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";

    fn manager(directory: &Path) -> Arc<DownloadManager> {
        Arc::new(DownloadManager::new(
            directory.to_path_buf(),
            Identity::from_key_hex(ZERO_KEY).expect("identity"),
            Arc::new(NullEvents),
        ))
    }

    fn offer(id: &str) -> FileRef {
        FileRef {
            id: id.to_owned(),
            name: "report.txt".to_owned(),
            mime: "text/plain".to_owned(),
            size: 11,
            sha256: None,
        }
    }

    #[test]
    fn stores_downloads_with_a_readable_extension_bearing_name() {
        let dir = Path::new("/tmp/downloads");
        assert_eq!(
            stored_path(dir, &offer("file-1")),
            Path::new("/tmp/downloads/file-1-report.txt")
        );
        let image = FileRef {
            name: "shot.png".to_owned(),
            ..offer("file-2")
        };
        assert_eq!(
            stored_path(dir, &image),
            Path::new("/tmp/downloads/file-2-shot.png")
        );
    }

    #[test]
    fn registers_offers_and_lists_them_in_order() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        manager.register_offer(offer("a"));
        manager.register_offer(offer("b"));
        let listed = manager.list();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, "a");
        assert_eq!(listed[0].status, DownloadStatus::Offered);
        assert_eq!(listed[0].tool_call_id, "");
    }

    #[test]
    fn delete_removes_the_partial_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        manager.register_offer(offer("a"));
        let path = stored_path(dir.path(), &offer("a"));
        std::fs::write(&path, b"hello").expect("partial");
        let state = manager.delete("a").expect("delete");
        assert_eq!(state.status, DownloadStatus::Deleted);
        assert!(!path.exists());
    }

    #[test]
    fn preview_rejects_a_non_image_download() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        manager.register_offer(offer("a"));
        std::fs::write(stored_path(dir.path(), &offer("a")), b"hello").expect("file");
        // Mark complete without a transfer.
        manager
            .set_state("a", 0, |record| {
                record.status = DownloadStatus::Complete;
                record.bytes = 5;
            })
            .expect("state");
        assert!(manager.preview("a").is_err());
    }

    #[tokio::test]
    async fn queues_work_above_the_two_transfer_limit() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let mut connections = Vec::new();
            for _ in 0..3 {
                let (stream, _) = listener.accept().await.expect("accept");
                connections.push(stream);
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        for id in ["a", "b", "c"] {
            manager.register_offer(offer(id));
            manager.start(id, port).expect("start");
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        let statuses: Vec<DownloadStatus> =
            manager.list().iter().map(|state| state.status).collect();
        assert_eq!(
            statuses
                .iter()
                .filter(|status| **status == DownloadStatus::Downloading)
                .count(),
            2
        );
        assert_eq!(
            statuses
                .iter()
                .filter(|status| **status == DownloadStatus::Queued)
                .count(),
            1
        );
    }
}
