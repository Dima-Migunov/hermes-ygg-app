use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, RwLock};

use crate::events::EventSink;
use crate::identity::Identity;
use crate::prompt::PromptCoordinator;
use crate::sessions::SessionStore;
use crate::sidecar::manager::SidecarManager;
use crate::storage::config::{ClientConfig, ConfigStore};

pub struct AppState {
    pub identity: Identity,
    pub config_store: Arc<RwLock<ConfigStore>>,
    pub sidecar: Arc<SidecarManager>,
    pub sessions: SessionStore,
    pub coordinator: Arc<PromptCoordinator>,
    pub events: Arc<dyn EventSink>,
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
