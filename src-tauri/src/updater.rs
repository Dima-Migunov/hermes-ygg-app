#[cfg(desktop)]
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::Serialize;
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;
#[cfg(desktop)]
use tauri_plugin_updater::UpdaterExt;

use crate::events::EventSink;

pub const RELEASE_PAGE_URL: &str = "https://github.com/Dima-Migunov/hermes-ygg-app/releases/latest";

const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(5);
const CHECK_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdaterPhase {
    Idle,
    Available,
    Downloading,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterState {
    pub phase: UpdaterPhase,
    pub current_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub release_url: String,
}

impl UpdaterState {
    fn idle(current_version: &str) -> Self {
        Self {
            phase: UpdaterPhase::Idle,
            current_version: current_version.to_owned(),
            version: None,
            progress: None,
            error: None,
            release_url: RELEASE_PAGE_URL.to_owned(),
        }
    }

    #[cfg(any(desktop, test))]
    fn available(current_version: &str, version: &str) -> Self {
        Self {
            phase: UpdaterPhase::Available,
            current_version: current_version.to_owned(),
            version: Some(version.to_owned()),
            progress: None,
            error: None,
            release_url: RELEASE_PAGE_URL.to_owned(),
        }
    }

    #[cfg(desktop)]
    fn downloading(current_version: &str, version: &str, progress: Option<u8>) -> Self {
        Self {
            phase: UpdaterPhase::Downloading,
            current_version: current_version.to_owned(),
            version: Some(version.to_owned()),
            progress,
            error: None,
            release_url: RELEASE_PAGE_URL.to_owned(),
        }
    }

    #[cfg(desktop)]
    fn ready(current_version: &str, version: &str) -> Self {
        Self {
            phase: UpdaterPhase::Ready,
            current_version: current_version.to_owned(),
            version: Some(version.to_owned()),
            progress: Some(100),
            error: None,
            release_url: RELEASE_PAGE_URL.to_owned(),
        }
    }

    fn failed(current_version: &str, version: Option<&str>, error: &str) -> Self {
        Self {
            phase: UpdaterPhase::Failed,
            current_version: current_version.to_owned(),
            version: version.map(str::to_owned),
            progress: None,
            error: Some(error.to_owned()),
            release_url: RELEASE_PAGE_URL.to_owned(),
        }
    }
}

pub struct UpdaterController {
    app: AppHandle,
    events: Arc<dyn EventSink>,
    current_version: String,
    state: RwLock<UpdaterState>,
    check_lock: tokio::sync::Mutex<()>,
    #[cfg(desktop)]
    pending: tokio::sync::Mutex<Option<tauri_plugin_updater::Update>>,
}

impl UpdaterController {
    pub fn new(app: AppHandle, events: Arc<dyn EventSink>, current_version: String) -> Self {
        let state = RwLock::new(UpdaterState::idle(&current_version));
        Self {
            app,
            events,
            current_version,
            state,
            check_lock: tokio::sync::Mutex::new(()),
            #[cfg(desktop)]
            pending: tokio::sync::Mutex::new(None),
        }
    }

    pub fn state(&self) -> UpdaterState {
        self.state
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn publish(&self, state: UpdaterState) -> UpdaterState {
        {
            let mut current = self
                .state
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *current = state.clone();
        }
        self.events.updater_state(&state);
        state
    }

    /// Checks for a newer signed release. A missing updater key or an offline
    /// network leaves the app in its current state.
    pub async fn check(&self) -> UpdaterState {
        let _guard = self.check_lock.lock().await;
        let current = self.state();
        if matches!(
            current.phase,
            UpdaterPhase::Available | UpdaterPhase::Downloading | UpdaterPhase::Ready
        ) {
            return current;
        }

        #[cfg(desktop)]
        {
            let Ok(updater) = self.app.updater() else {
                return current;
            };
            match updater.check().await {
                Ok(Some(update)) => {
                    let version = update.version.clone();
                    *self.pending.lock().await = Some(update);
                    self.publish(UpdaterState::available(&self.current_version, &version))
                }
                Ok(None) => self.publish(UpdaterState::idle(&self.current_version)),
                Err(error) => {
                    eprintln!("Update check failed: {error}");
                    current
                }
            }
        }

        #[cfg(not(desktop))]
        {
            current
        }
    }

    /// Downloads and installs the pending update only on explicit consent.
    pub async fn install(self: &Arc<Self>) -> UpdaterState {
        #[cfg(desktop)]
        {
            let update = self.pending.lock().await.take();
            let Some(update) = update else {
                return self.state();
            };
            let version = update.version.clone();
            let update = update.restart_after_install(false);
            self.publish(UpdaterState::downloading(
                &self.current_version,
                &version,
                Some(0),
            ));

            let last_progress = Arc::new(AtomicU8::new(0));
            let controller = Arc::clone(self);
            let progress_version = version.clone();
            let on_chunk = move |downloaded: usize, total: Option<u64>| {
                let Some(total) = total.filter(|total| *total > 0) else {
                    return;
                };
                let percent = ((downloaded as u64).saturating_mul(100) / total).min(100) as u8;
                if last_progress.swap(percent, Ordering::Relaxed) != percent {
                    controller.publish(UpdaterState::downloading(
                        &controller.current_version,
                        &progress_version,
                        Some(percent),
                    ));
                }
            };

            match update.download_and_install(on_chunk, || {}).await {
                Ok(()) => self.publish(UpdaterState::ready(&self.current_version, &version)),
                Err(error) => {
                    let message = format!("The update could not be installed. ({error})");
                    eprintln!("{message}");
                    self.publish(UpdaterState::failed(
                        &self.current_version,
                        Some(&version),
                        &message,
                    ))
                }
            }
        }

        #[cfg(not(desktop))]
        {
            let message = "Installing updates inside the app is not supported on Android.";
            self.publish(UpdaterState::failed(
                &self.current_version,
                self.state().version.as_deref(),
                message,
            ))
        }
    }

    /// Restarts into the installed version after the renderer confirms.
    pub fn restart(&self) -> Result<(), String> {
        #[cfg(desktop)]
        {
            if self.state().phase != UpdaterPhase::Ready {
                return Err("No installed update is waiting for a restart.".to_owned());
            }
            self.app.request_restart();
            Ok(())
        }
        #[cfg(not(desktop))]
        {
            Err("Restarting into an update is not supported on Android.".to_owned())
        }
    }

    pub fn open_release_page(&self) -> Result<(), String> {
        self.app
            .opener()
            .open_url(RELEASE_PAGE_URL, None::<String>)
            .map_err(|error| error.to_string())
    }

    pub fn spawn_scheduler(self: Arc<Self>) {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(STARTUP_CHECK_DELAY).await;
            loop {
                self.check().await;
                tokio::time::sleep(CHECK_INTERVAL).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serializes_the_notice_state_with_renderer_field_names() {
        assert_eq!(
            serde_json::to_value(UpdaterState::available("0.2.0", "0.3.0")).expect("state"),
            json!({
                "phase": "available",
                "currentVersion": "0.2.0",
                "version": "0.3.0",
                "releaseUrl": RELEASE_PAGE_URL
            })
        );
        assert_eq!(
            serde_json::to_value(UpdaterState::failed("0.2.0", Some("0.3.0"), "broken"))
                .expect("state"),
            json!({
                "phase": "failed",
                "currentVersion": "0.2.0",
                "version": "0.3.0",
                "error": "broken",
                "releaseUrl": RELEASE_PAGE_URL
            })
        );
    }

    #[test]
    fn checks_after_a_short_delay_and_then_every_twelve_hours() {
        assert!(STARTUP_CHECK_DELAY < CHECK_INTERVAL);
        assert_eq!(CHECK_INTERVAL, Duration::from_secs(43_200));
    }
}
