//! Bridge to the in-process Yggdrasil node on Android.
//!
//! The node itself is the gomobile-built AAR from `android/yggstackmobile`
//! (see `scripts/build-android-aar.sh`). This module registers the Tauri
//! mobile plugin whose Kotlin commands call it, and wraps the plugin
//! handle so `sidecar::manager` can start and stop the node with the
//! same key, peers, and loopback mapping the desktop sidecar receives.
//! On desktop the plugin registers nothing and this bridge is inert.

#[cfg(target_os = "android")]
use serde::{Deserialize, Serialize};

use tauri::plugin::{Builder, TauriPlugin};
#[cfg(target_os = "android")]
use tauri::Manager;
use tauri::Runtime;

#[cfg(target_os = "android")]
use crate::errors::AppError;

/// Registers the `ygg-node` mobile plugin. The Kotlin implementation
/// lives in `gen/android/app/src/main/java/com/number0/hermes_ygg_app/YggNodePlugin.kt`.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("ygg-node")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                let handle =
                    api.register_android_plugin("com.number0.hermes_ygg_app", "YggNodePlugin")?;
                app.manage(std::sync::Arc::new(AndroidNode(handle)));
            }
            #[cfg(not(target_os = "android"))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}

#[cfg(target_os = "android")]
pub struct AndroidNode<R: Runtime>(tauri::plugin::PluginHandle<R>);

#[cfg(target_os = "android")]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartRequest<'a> {
    key_hex: &'a str,
    peers: &'a str,
    mapping: &'a str,
}

#[cfg(target_os = "android")]
#[derive(Deserialize)]
struct StartResponse {
    port: i32,
}

#[cfg(target_os = "android")]
impl<R: Runtime> AndroidNode<R> {
    /// Starts (or restarts) the in-process node. `mapping` is one
    /// yggstack local-tcp mapping or empty for no loopback listener.
    /// Returns the bound loopback port.
    pub async fn start(&self, key_hex: &str, peers: &str, mapping: &str) -> Result<i32, AppError> {
        let response: StartResponse = self
            .0
            .run_mobile_plugin_async(
                "start",
                StartRequest {
                    key_hex,
                    peers,
                    mapping,
                },
            )
            .await
            .map_err(|error| {
                AppError::sidecar(format!(
                    "The Android Yggdrasil node failed to start. ({error})"
                ))
            })?;
        Ok(response.port)
    }

    pub async fn stop(&self) -> Result<(), AppError> {
        let response: serde_json::Value = self
            .0
            .run_mobile_plugin_async("stop", serde_json::json!({}))
            .await
            .map_err(|error| {
                AppError::sidecar(format!(
                    "The Android Yggdrasil node failed to stop. ({error})"
                ))
            })?;
        let _ = response;
        Ok(())
    }
}
