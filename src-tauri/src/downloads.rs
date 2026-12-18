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
/// Records kept for the run. Above this, dead records (deleted or cancelled)
/// are dropped oldest first when a new offer arrives; live, failed and complete
/// records are never evicted, so a download card never disappears on its own.
pub const MAX_TRACKED_DOWNLOADS: usize = 200;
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

impl Inner {
    /// Drops the oldest deleted/cancelled records until a new one fits.
    fn evict_dead_records(&mut self) {
        while self.records.len() >= MAX_TRACKED_DOWNLOADS {
            let victim = self.order.iter().position(|id| {
                self.records.get(id).is_some_and(|record| {
                    matches!(
                        record.status,
                        DownloadStatus::Deleted | DownloadStatus::Cancelled
                    )
                })
            });
            let Some(index) = victim else { break };
            let id = self.order.remove(index);
            self.records.remove(&id);
        }
    }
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
            let busy = matches!(
                record.status,
                DownloadStatus::Downloading | DownloadStatus::Queued
            );
            if !busy {
                let path = stored_path(&self.directory, &offer);
                // A new offer for a known id (the server reused it) replaces a
                // record nobody can complete, so the file is downloadable
                // again; an identical repeat offer keeps the existing state.
                let replaced = record.status != DownloadStatus::Offered && record.offer != offer;
                if replaced {
                    // The bytes on disk belong to the offer being replaced,
                    // completed or partial, so they always go. Keeping them
                    // would make the next attempt resume past the new size.
                    let _ = std::fs::remove_file(&record.path);
                    record.generation += 1;
                    record.bytes = 0;
                    record.error = None;
                    record.status = DownloadStatus::Offered;
                }
                if replaced || record.status == DownloadStatus::Offered {
                    record.path = path;
                    record.offer = offer;
                }
            }
            return Self::state_of(record);
        }
        inner.evict_dead_records();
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

    /// Removes a rejected attempt's file only while that attempt still owns the
    /// record: a superseded attempt must never delete a newer attempt's output.
    fn discard_attempt(&self, id: &str, generation: u64, path: &Path) {
        let owned = self
            .lock()
            .records
            .get(id)
            .is_some_and(|record| record.generation == generation && record.path == path);
        if owned {
            let _ = std::fs::remove_file(path);
        }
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
        self.track_task(file_id, handle);
        Ok(state)
    }

    /// Keeps the task handle for `pause`/`cancel`, but never retains a handle
    /// for a transfer that already ended: `start` spawns before it inserts, so
    /// a fast transfer could otherwise leave a finished handle for the run.
    fn track_task(&self, file_id: &str, handle: tauri::async_runtime::JoinHandle<()>) {
        let mut inner = self.lock();
        if handle.inner().is_finished() {
            return;
        }
        inner.tasks.insert(file_id.to_owned(), handle);
        drop(inner);
        // The transfer can end between the check above and the insert; its own
        // removal then ran first, so the finished handle is still here.
        let finished = self
            .lock()
            .tasks
            .get(file_id)
            .is_some_and(|handle| handle.inner().is_finished());
        if finished {
            self.lock().tasks.remove(file_id);
        }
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
        let discard = {
            let manager = Arc::clone(&self);
            let id = id.clone();
            let path = destination.clone();
            move || manager.discard_attempt(&id, generation, &path)
        };
        let result = crate::client::download_file_with_progress(
            local_port,
            &self.identity,
            &offer,
            &destination,
            None,
            discard,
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
        // Last, so `track_task`'s post-insert check sees a finished handle.
        self.lock().tasks.remove(&id);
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
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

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
            preview: None,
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

    /// BUG-3: an attempt that is superseded mid-transfer must not delete the
    /// file the newer attempt completed.
    #[tokio::test]
    async fn a_superseded_attempt_cannot_remove_the_newer_file() {
        use std::sync::Arc;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::{TcpListener, TcpStream};

        const CONTENT: &[u8] = b"hello world";
        const NONCE: &str = "abababababababababababababababababababababababababababababababab";

        /// Answers the challenge and hello, returns the parsed file_get offset.
        async fn open_transfer(stream: TcpStream) -> (tokio::net::tcp::OwnedWriteHalf, u64) {
            let (read, mut write) = stream.into_split();
            let mut reader = BufReader::new(read);
            let _ = write
                .write_all(
                    format!("{{\"type\":\"challenge\",\"protocol\":1,\"nonce\":\"{NONCE}\"}}\n")
                        .as_bytes(),
                )
                .await;
            let mut hello = String::new();
            reader.read_line(&mut hello).await.expect("hello");
            let _ = write
                .write_all(
                    b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"file-transfer\"]}\n",
                )
                .await;
            let mut request = String::new();
            reader.read_line(&mut request).await.expect("file_get");
            let parsed: serde_json::Value =
                serde_json::from_str(request.trim()).expect("file_get json");
            (write, parsed["offset"].as_u64().unwrap_or(0))
        }

        fn chunk(offset: u64, data: &[u8], eof: bool) -> String {
            use base64::engine::general_purpose::STANDARD;
            use base64::Engine;
            format!(
                "{{\"type\":\"file_data\",\"file_id\":\"a\",\"offset\":{offset},\"data\":\"{}\",\"eof\":{eof}}}\n",
                STANDARD.encode(data)
            )
        }

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let release = Arc::new(tokio::sync::Notify::new());
        let server_release = Arc::clone(&release);
        tokio::spawn(async move {
            // Attempt A: a partial chunk, then (after the newer attempt
            // completed) one chunk past the offered size.
            let (mut a_write, _) = open_transfer(listener.accept().await.expect("a").0).await;
            let _ = a_write
                .write_all(chunk(0, &CONTENT[..5], false).as_bytes())
                .await;

            // Attempt B: the rest of the file, from the partial length.
            let (mut b_write, offset) = open_transfer(listener.accept().await.expect("b").0).await;
            let _ = b_write
                .write_all(chunk(offset, &CONTENT[offset as usize..], true).as_bytes())
                .await;

            server_release.notified().await;
            let _ = a_write
                .write_all(chunk(5, &[b'!'; 10], true).as_bytes())
                .await;
        });

        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        manager.register_offer(offer("a"));
        let path = stored_path(dir.path(), &offer("a"));
        // The first attempt owns generation 1 and is not tracked in `tasks`,
        // which is exactly the state the old code left when a transfer ended
        // before its handle was stored.
        manager
            .set_state("a", 0, |record| record.generation = 1)
            .expect("generation");
        let stale = {
            let manager = Arc::clone(&manager);
            let destination = path.clone();
            tokio::spawn(async move {
                manager
                    .run("a".to_owned(), offer("a"), destination, 1, port)
                    .await;
            })
        };
        // Wait until the stale attempt has written its partial bytes.
        for _ in 0..200 {
            if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) == 5 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Supersede it and let a newer attempt complete the file.
        manager.pause("a").expect("pause");
        manager.start("a", port).expect("start");
        let mut completed = false;
        for _ in 0..200 {
            if manager
                .list()
                .iter()
                .any(|state| state.id == "a" && state.status == DownloadStatus::Complete)
            {
                completed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(completed, "the newer attempt must complete");

        // Now let the stale attempt see excess data.
        release.notify_one();
        stale.await.expect("stale attempt");

        assert_eq!(
            std::fs::read(&path).expect("the newer file must survive"),
            CONTENT
        );
        let state = manager
            .list()
            .into_iter()
            .find(|state| state.id == "a")
            .expect("record");
        assert_eq!(state.status, DownloadStatus::Complete);
        assert_eq!(state.bytes, CONTENT.len() as u64);
    }

    /// Baseline/after measurement for MEM-2 (design D10). Run with
    /// `cargo test --features stub -- --ignored --nocapture`.
    #[test]
    #[ignore = "measurement, run explicitly"]
    fn measures_the_record_set_after_500_offers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        for index in 0..500 {
            manager.register_offer(offer(&format!("file-{index}")));
        }
        // Mock completion: mark every offer complete without a transfer.
        for index in 0..500 {
            manager
                .set_state(&format!("file-{index}"), 0, |record| {
                    record.status = DownloadStatus::Complete;
                })
                .expect("complete");
        }
        let len = manager.lock().records.len();
        println!("[measure downloads] records={len}");
        assert_eq!(len, 500);
    }

    #[test]
    fn the_record_set_stays_capped() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        for index in 0..MAX_TRACKED_DOWNLOADS + 50 {
            let id = format!("file-{index}");
            manager.register_offer(offer(&id));
            manager.delete(&id).expect("delete");
            assert!(manager.lock().records.len() <= MAX_TRACKED_DOWNLOADS);
        }

        // A new offer still fits and keeps the newest record.
        manager.register_offer(offer("newest"));
        assert!(manager.lock().records.len() <= MAX_TRACKED_DOWNLOADS);
        assert_eq!(
            manager.list().last().map(|state| state.id.as_str()),
            Some("newest")
        );
        let (ordered, tracked) = {
            let inner = manager.lock();
            (inner.order.len(), inner.records.len())
        };
        assert_eq!(ordered, tracked);
    }

    #[test]
    fn a_new_offer_replaces_a_completed_record() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        manager.register_offer(offer("a"));
        manager
            .set_state("a", 0, |record| {
                record.status = DownloadStatus::Complete;
                record.bytes = 11;
            })
            .expect("complete");
        std::fs::write(stored_path(dir.path(), &offer("a")), b"hello world").expect("bytes");

        // The same offer again must not reset a finished download.
        assert_eq!(
            manager.register_offer(offer("a")).status,
            DownloadStatus::Complete
        );

        // A new file under the same id must replace the stale record...
        let mut replacement = offer("a");
        replacement.name = "second.txt".to_owned();
        replacement.size = 12;
        let state = manager.register_offer(replacement);
        assert_eq!(state.status, DownloadStatus::Offered);
        assert_eq!(state.size, 12);
        assert_eq!(state.bytes, 0);
        assert_eq!(state.name, "second.txt");

        // ...and the download can start again instead of no-oping on Complete.
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        assert_eq!(
            manager.start("a", port).expect("start").status,
            DownloadStatus::Queued
        );
        manager.stop("a", DownloadStatus::Paused).expect("stop");
    }

    #[tokio::test]
    async fn a_finished_handle_is_not_retained() {
        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        manager.register_offer(offer("a"));

        // A transfer that ended before `start` could store its handle (MEM-3).
        let finished = tauri::async_runtime::spawn(async {});
        tokio::time::sleep(Duration::from_millis(20)).await;
        manager.track_task("b", finished);
        assert!(!manager.lock().tasks.contains_key("b"));

        // A live handle is kept so pause can still abort it.
        let live = tauri::async_runtime::spawn(async {
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        manager.track_task("a", live);
        assert!(manager.lock().tasks.contains_key("a"));
        manager.pause("a").expect("pause");
        assert!(manager.lock().tasks.is_empty());
    }

    /// Answers one challenge/hello/file_get and returns the writer plus the
    /// requested offset, for tests that script a real transfer.
    async fn open_file_transfer(
        stream: tokio::net::TcpStream,
    ) -> (tokio::net::tcp::OwnedWriteHalf, u64) {
        let (read, mut write) = stream.into_split();
        let mut reader = tokio::io::BufReader::new(read);
        let _ = write
            .write_all(
                b"{\"type\":\"challenge\",\"protocol\":1,\"nonce\":\"abababababababababababababababababababababababababababababababab\"}\n",
            )
            .await;
        let mut hello = String::new();
        reader.read_line(&mut hello).await.expect("hello");
        let _ = write
            .write_all(b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"file-transfer\"]}\n")
            .await;
        let mut request = String::new();
        reader.read_line(&mut request).await.expect("file_get");
        let parsed: serde_json::Value =
            serde_json::from_str(request.trim()).expect("file_get json");
        (write, parsed["offset"].as_u64().unwrap_or(0))
    }

    fn file_chunk(id: &str, offset: u64, data: &[u8], eof: bool) -> String {
        use base64::engine::general_purpose::STANDARD;
        use base64::Engine;
        format!(
            "{{\"type\":\"file_data\",\"file_id\":\"{id}\",\"offset\":{offset},\"data\":\"{}\",\"eof\":{eof}}}\n",
            STANDARD.encode(data)
        )
    }

    /// BUG-6 follow-up: re-offering the same id under the same name with a
    /// smaller size must not leave the bigger previous file on disk, or the
    /// resume offset lands past the new size and the download fails forever.
    #[tokio::test]
    async fn a_reoffer_with_the_same_name_and_a_smaller_size_downloads_again() {
        const FIRST: &[u8] = b"hello world";
        const SECOND: &[u8] = b"hey";

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            for body in [FIRST, SECOND] {
                let (stream, _) = listener.accept().await.expect("accept");
                let (mut write, offset) = open_file_transfer(stream).await;
                let _ = write
                    .write_all(file_chunk("a", offset, &body[offset as usize..], true).as_bytes())
                    .await;
            }
        });

        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        let path = stored_path(dir.path(), &offer("a"));
        manager.register_offer(offer("a"));

        manager.start("a", port).expect("first start");
        for _ in 0..200 {
            if manager.list()[0].status == DownloadStatus::Complete {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(std::fs::read(&path).expect("first file"), FIRST);

        // The server reuses the id and name for a shorter file.
        manager.register_offer(FileRef {
            size: SECOND.len() as u64,
            ..offer("a")
        });
        assert!(
            !path.exists(),
            "the replaced offer's bytes must not survive"
        );

        manager.start("a", port).expect("second start");
        for _ in 0..200 {
            if manager.list()[0].status == DownloadStatus::Complete {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            manager.list()[0].status,
            DownloadStatus::Complete,
            "the smaller re-offer must download again"
        );
        assert_eq!(std::fs::read(&path).expect("second file"), SECOND);
    }

    #[tokio::test]
    async fn a_completed_transfer_leaves_no_task_handle() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            let (read, mut write) = stream.into_split();
            let mut reader = tokio::io::BufReader::new(read);
            let _ = write
                .write_all(
                    b"{\"type\":\"challenge\",\"protocol\":1,\"nonce\":\"abababababababababababababababababababababababababababababababab\"}\n",
                )
                .await;
            let mut hello = String::new();
            reader.read_line(&mut hello).await.expect("hello");
            let _ = write
                .write_all(
                    b"{\"type\":\"hello\",\"protocol\":1,\"features\":[\"file-transfer\"]}\n",
                )
                .await;
            let mut request = String::new();
            reader.read_line(&mut request).await.expect("file_get");
            let _ = write
                .write_all(
                    b"{\"type\":\"file_data\",\"file_id\":\"a\",\"offset\":0,\"data\":\"aGVsbG8gd29ybGQ=\",\"eof\":true}\n",
                )
                .await;
        });

        let dir = tempfile::tempdir().expect("tempdir");
        let manager = manager(dir.path());
        manager.register_offer(offer("a"));
        manager.start("a", port).expect("start");
        for _ in 0..200 {
            if manager.lock().tasks.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            manager.lock().tasks.is_empty(),
            "no task handle may survive"
        );
        assert_eq!(
            manager.list()[0].status,
            DownloadStatus::Complete,
            "the transfer must have completed"
        );
    }
}
