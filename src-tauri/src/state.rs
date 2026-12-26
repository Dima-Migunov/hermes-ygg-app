use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock};

use crate::catalogs::CatalogCache;
use crate::downloads::DownloadManager;
use crate::events::EventSink;
use crate::files::UploadRegistry;
use crate::identity::Identity;
use crate::prompt::PromptCoordinator;
use crate::protocol::AppNotice;
use crate::sessions::SessionStore;
use crate::sidecar::manager::SidecarManager;
use crate::storage::config::{ClientConfig, ConfigStore};
use crate::updater::UpdaterController;

pub struct AppState {
    pub app: tauri::AppHandle,
    pub identity: Identity,
    pub config_store: Arc<RwLock<ConfigStore>>,
    pub sidecar: Arc<SidecarManager>,
    pub sessions: SessionStore,
    pub coordinator: Arc<PromptCoordinator>,
    pub downloads: Arc<DownloadManager>,
    pub uploads: Arc<UploadRegistry>,
    pub updater: Arc<UpdaterController>,
    pub catalogs: CatalogCache,
    pub events: Arc<dyn EventSink>,
    pub notices: Vec<AppNotice>,
    pub data_dir: PathBuf,
    pub shutdown_started: AtomicBool,
}

impl AppState {
    pub fn config(&self) -> ClientConfig {
        self.config_store
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_cached()
    }

    pub fn write_config_store(&self) -> std::sync::RwLockWriteGuard<'_, ConfigStore> {
        self.config_store
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
