pub mod android_node;
pub mod attachments;
pub mod catalogs;
pub mod client;
pub mod commands;
pub mod downloads;
pub mod errors;
pub mod events;
pub mod files;
pub mod hexutil;
pub mod identity;
pub mod line_decoder;
pub mod prompt;
pub mod protocol;
pub mod sessions;
pub mod sidecar;
pub mod state;
pub mod storage;
pub mod ticket;
pub mod updater;

#[cfg(desktop)]
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};

use tauri::webview::{NewWindowResponse, WebviewWindowBuilder};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl};
#[cfg(desktop)]
use tauri_plugin_dialog::DialogExt;

use crate::catalogs::CatalogCache;
use crate::downloads::DownloadManager;
use crate::errors::AppError;
use crate::events::{EventSink, TauriEventSink};
use crate::prompt::PromptCoordinator;
use crate::protocol::AppNotice;
use crate::protocol::ConnectionStatus;
use crate::sessions::SessionStore;
use crate::sidecar::config as sidecar_config;
#[cfg(desktop)]
use crate::sidecar::install;
use crate::sidecar::manager::SidecarManager;
use crate::state::AppState;
use crate::storage::atomic_file;
use crate::storage::config::{config_path, ConfigStore};
use crate::updater::UpdaterController;

/// The frozen IPC command surface (`IpcApi`). `generate_handler!` takes bare
/// identifiers, so it lists them itself; the registry test below compares that
/// list against this one so adding or dropping a command is a deliberate edit
/// here too.
#[cfg(test)]
#[rustfmt::skip]
const COMMANDS: &[&str] = &[
    "identity_get",
    "config_get",
    "config_save",
    "connection_status",
    "connection_connect",
    "connection_disconnect",
    "sessions_list",
    "sessions_create",
    "sessions_activate",
    "sessions_get",
    "sessions_get_active",
    "prompt_history",
    "sessions_rename",
    "sessions_delete",
    "prompt_send",
    "prompt_respond",
    "prompt_cancel",
    "clipboard_write",
    "attachment_supported",
    "commands_catalog",
    "models_catalog",
    "model_select",
    "attachment_read",
    "clipboard_read_image",
    "files_list",
    "files_create_directory",
    "files_delete",
    "files_download",
    "files_upload_begin",
    "files_upload_chunk",
    "files_upload_finish",
    "files_upload_cancel",
    "downloads_list",
    "download_start",
    "download_pause",
    "download_resume",
    "download_cancel",
    "download_delete",
    "download_open",
    "download_save_as",
    "download_preview",
    "notices_get",
    "updater_check",
    "updater_install",
    "updater_restart",
    "updater_open_release_page",
];

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(android_node::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init());
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    let app = builder
        .invoke_handler(tauri::generate_handler![
            commands::identity_get,
            commands::config_get,
            commands::config_save,
            commands::connection_status,
            commands::connection_connect,
            commands::connection_disconnect,
            commands::sessions_list,
            commands::sessions_create,
            commands::sessions_activate,
            commands::sessions_get,
            commands::sessions_get_active,
            commands::prompt_history,
            commands::sessions_rename,
            commands::sessions_delete,
            commands::prompt_send,
            commands::prompt_respond,
            commands::prompt_cancel,
            commands::clipboard_write,
            commands::attachment_supported,
            commands::commands_catalog,
            commands::models_catalog,
            commands::model_select,
            commands::attachment_read,
            commands::clipboard_read_image,
            commands::files_list,
            commands::files_create_directory,
            commands::files_delete,
            commands::files_download,
            commands::files_upload_begin,
            commands::files_upload_chunk,
            commands::files_upload_finish,
            commands::files_upload_cancel,
            commands::downloads_list,
            commands::download_start,
            commands::download_pause,
            commands::download_resume,
            commands::download_cancel,
            commands::download_delete,
            commands::download_open,
            commands::download_save_as,
            commands::download_preview,
            commands::notices_get,
            commands::updater_check,
            commands::updater_install,
            commands::updater_restart,
            commands::updater_open_release_page,
        ])
        .setup(|app| {
            if let Err(error) = setup_app(app) {
                handle_startup_failure(app, &error);
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building the application");

    app.run(handle_run_event);
}

fn setup_app(app: &mut tauri::App) -> Result<(), AppError> {
    let data_dir = app.path().app_data_dir().map_err(|error| {
        AppError::configuration(format!(
            "The application data directory could not be resolved. ({error})"
        ))
    })?;
    atomic_file::prepare_private_dir(&data_dir).map_err(|error| {
        AppError::internal(format!(
            "The application data directory could not be prepared ({}).",
            error.kind()
        ))
    })?;

    // Validate the peer snapshot before generating a key: a broken bootstrap
    // must not create a new identity.
    sidecar_config::bundled_peers()?;
    #[cfg(desktop)]
    let binary = install::locate_and_verify()?;
    #[cfg(desktop)]
    let identity = sidecar_config::ensure_identity(
        &binary,
        &data_dir.join("ygg.key"),
        &data_dir.join("ygg.conf"),
    )?;
    // On Android there is no sidecar executable to generate the key with;
    // the Rust generator writes the identical seed||public hex form.
    #[cfg(not(desktop))]
    let identity = crate::identity::Identity::load_or_generate(&data_dir.join("ygg.key"), || {
        Ok(crate::identity::generate_key_hex())
    })?;

    let mut notices = Vec::new();
    let mut config_store = ConfigStore::new(config_path(&data_dir));
    config_store.load()?;
    if let Some(warning) = config_store.warning() {
        eprintln!("{warning}");
        notices.push(AppNotice::warning(warning.to_owned()));
    }
    let initial_ticket = config_store
        .get_cached()
        .ticket
        .as_deref()
        .map(ticket::parse)
        .transpose();
    let config_store = Arc::new(RwLock::new(config_store));

    let sessions = SessionStore::new(data_dir.join("sessions"));
    sessions.initialize()?;
    for warning in sessions.warnings() {
        eprintln!("{warning}");
        notices.push(AppNotice::warning(warning));
    }

    let events: Arc<dyn EventSink> = Arc::new(TauriEventSink::new(app.handle().clone()));
    let status_callback: crate::sidecar::manager::StatusCallback = {
        let events = Arc::clone(&events);
        let handle = app.handle().clone();
        let uploads_handle = app.handle().clone();
        Arc::new(move |status: ConnectionStatus| {
            if let Some(state) = uploads_handle.try_state::<AppState>() {
                state.uploads.apply_connection_status(&status);
            }
            if let Some(window) = handle.get_webview_window("main") {
                let label = match status.state {
                    protocol::ConnectionState::Disconnected => "Disconnected",
                    protocol::ConnectionState::Connecting => "Connecting…",
                    protocol::ConnectionState::Connected => "Connected",
                    protocol::ConnectionState::Error => "Error",
                };
                let _ = window.set_title(&format!(
                    "Hermes Ygg: {} - {label}",
                    env!("CARGO_PKG_VERSION")
                ));
            }
            events.connection_status(status);
        })
    };
    #[cfg(desktop)]
    let sidecar = Arc::new(SidecarManager::new(
        binary,
        identity.clone(),
        &data_dir,
        status_callback,
    )?);
    #[cfg(mobile)]
    let sidecar = {
        let node = app
            .state::<Arc<crate::android_node::AndroidNode<tauri::Wry>>>()
            .inner()
            .clone();
        Arc::new(SidecarManager::with_android_node(
            node,
            identity.clone(),
            &data_dir,
            status_callback,
        )?)
    };
    let downloads = Arc::new(DownloadManager::new(
        data_dir.join("downloads"),
        identity.clone(),
        Arc::clone(&events),
    ));
    let uploads = Arc::new(crate::files::UploadRegistry::new());
    let coordinator = Arc::new(PromptCoordinator::new(
        identity.clone(),
        Arc::clone(&sidecar),
        sessions.clone(),
        Arc::clone(&downloads),
        Arc::clone(&events),
    ));
    let updater = Arc::new(UpdaterController::new(
        app.handle().clone(),
        Arc::clone(&events),
        env!("CARGO_PKG_VERSION").to_owned(),
    ));
    updater.clone().spawn_scheduler();

    app.manage(AppState {
        app: app.handle().clone(),
        identity,
        config_store,
        sidecar: Arc::clone(&sidecar),
        sessions,
        coordinator: Arc::clone(&coordinator),
        downloads,
        uploads: Arc::clone(&uploads),
        updater,
        catalogs: CatalogCache::new(),
        events: Arc::clone(&events),
        notices,
        data_dir,
        shutdown_started: std::sync::atomic::AtomicBool::new(false),
    });

    create_main_window(app)?;
    events.connection_status(ConnectionStatus::disconnected());

    tauri::async_runtime::spawn({
        let sidecar = Arc::clone(&sidecar);
        async move { sidecar.monitor().await }
    });

    // Periodic sweep so abandoned upload sessions close their sockets even when
    // no further registry operation arrives.
    let sweeper_uploads = Arc::clone(&uploads);
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(crate::files::UPLOAD_SWEEP_INTERVAL).await;
            sweeper_uploads.sweep_expired();
        }
    });

    match initial_ticket {
        Ok(ticket) => {
            let sidecar = Arc::clone(&sidecar);
            let events = Arc::clone(&events);
            tauri::async_runtime::spawn(async move {
                if let Err(error) = sidecar.start(ticket).await {
                    events.connection_status(ConnectionStatus::error(error.message));
                }
            });
        }
        Err(error) => events.connection_status(ConnectionStatus::error(error.message)),
    }

    Ok(())
}

#[cfg(desktop)]
const DESKTOP_INITIAL_WIDTH: f64 = 1180.0;
#[cfg(desktop)]
const DESKTOP_INITIAL_HEIGHT: f64 = 780.0;
#[cfg(desktop)]
const DESKTOP_MIN_WIDTH: f64 = 360.0;
#[cfg(desktop)]
const DESKTOP_MIN_HEIGHT: f64 = 600.0;

#[cfg(desktop)]
fn window_background_color(theme: Option<tauri::Theme>) -> tauri::window::Color {
    match theme {
        Some(tauri::Theme::Light) => tauri::window::Color(0xf7, 0xf8, 0xfa, 0xff),
        _ => tauri::window::Color(0x10, 0x14, 0x18, 0xff),
    }
}

#[cfg(desktop)]
fn create_main_window(app: &tauri::App) -> Result<(), AppError> {
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title(format!(
            "Hermes Ygg: {} - Disconnected",
            env!("CARGO_PKG_VERSION")
        ))
        .inner_size(DESKTOP_INITIAL_WIDTH, DESKTOP_INITIAL_HEIGHT)
        .min_inner_size(DESKTOP_MIN_WIDTH, DESKTOP_MIN_HEIGHT)
        .disable_drag_drop_handler()
        .visible(true)
        .theme(None)
        .background_color(window_background_color(None))
        .on_navigation(navigation_allowed)
        .on_new_window(|_url, _features| NewWindowResponse::Deny)
        .build()
        .map_err(|error| {
            AppError::internal(format!("The main window could not be created. ({error})"))
        })?;

    let _ = window.set_background_color(Some(window_background_color(window.theme().ok())));
    Ok(())
}

#[cfg(mobile)]
fn create_main_window(app: &tauri::App) -> Result<(), AppError> {
    WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .disable_drag_drop_handler()
        .on_navigation(navigation_allowed)
        .on_new_window(|_url, _features| NewWindowResponse::Deny)
        .build()
        .map(|_| ())
        .map_err(|error| {
            AppError::internal(format!("The main window could not be created. ({error})"))
        })
}

fn navigation_allowed(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" => true,
        "http" | "https" => {
            let host = url.host_str().unwrap_or_default();
            if host == "tauri.localhost" {
                return true;
            }
            cfg!(debug_assertions) && host == "localhost" && url.port() == Some(1420)
        }
        _ => false,
    }
}

#[cfg(desktop)]
fn handle_startup_failure(app: &mut tauri::App, error: &AppError) {
    app.dialog()
        .message(&error.message)
        .title("Hermes Ygg could not start")
        .blocking_show();
    std::process::exit(1);
}

#[cfg(mobile)]
fn handle_startup_failure(_app: &mut tauri::App, error: &AppError) {
    eprintln!("Hermes Ygg could not start: {}", error.message);
}

#[cfg(desktop)]
fn handle_run_event(app_handle: &AppHandle, event: RunEvent) {
    if let RunEvent::ExitRequested { api, .. } = event {
        let (coordinator, sidecar) = {
            let Some(state) = app_handle.try_state::<AppState>() else {
                return;
            };
            if state.shutdown_started.swap(true, Ordering::SeqCst) {
                return;
            }
            state.uploads.clear();
            (Arc::clone(&state.coordinator), Arc::clone(&state.sidecar))
        };

        api.prevent_exit();
        let handle = app_handle.clone();
        tauri::async_runtime::spawn(async move {
            coordinator.shutdown().await;
            sidecar.shutdown().await;
            handle.exit(0);
        });
    }
}

#[cfg(mobile)]
fn handle_run_event(app_handle: &AppHandle, event: RunEvent) {
    enum Lifecycle {
        Suspend,
        Resume,
    }

    let lifecycle = match event {
        RunEvent::WindowEvent {
            event: tauri::WindowEvent::Suspended,
            ..
        } => Lifecycle::Suspend,
        RunEvent::WindowEvent {
            event: tauri::WindowEvent::Resumed,
            ..
        } => Lifecycle::Resume,
        _ => return,
    };

    let Some(state) = app_handle.try_state::<AppState>() else {
        return;
    };
    let coordinator = Arc::clone(&state.coordinator);
    let sidecar = Arc::clone(&state.sidecar);
    if matches!(lifecycle, Lifecycle::Suspend) {
        state.uploads.clear();
    }

    static LIFECYCLE_LOCK: std::sync::OnceLock<Arc<tokio::sync::Mutex<()>>> =
        std::sync::OnceLock::new();
    let lock = Arc::clone(LIFECYCLE_LOCK.get_or_init(|| Arc::new(tokio::sync::Mutex::new(()))));

    tauri::async_runtime::spawn(async move {
        let _guard = lock.lock().await;
        match lifecycle {
            Lifecycle::Suspend => {
                // Cancel any in-flight prompt and stop the node; the
                // ticket is kept so resume reconnects as before.
                coordinator.shutdown().await;
                sidecar.suspend().await;
            }
            Lifecycle::Resume => {
                let _ = sidecar.resume().await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_window_geometry_stays_compact_capable() {
        assert_eq!(DESKTOP_INITIAL_WIDTH, 1180.0);
        assert_eq!(DESKTOP_INITIAL_HEIGHT, 780.0);
    }

    #[test]
    fn release_configuration_hardens_the_webview() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("config json");
        assert_eq!(config["app"]["withGlobalTauri"], false);
        let csp = config["app"]["security"]["csp"]
            .as_str()
            .unwrap_or_default();
        assert!(csp.contains("default-src 'self'"));
        assert!(!csp.contains("http://localhost:1420"));
        assert_eq!(
            config["bundle"]["externalBin"],
            serde_json::json!(["binaries/yggstack"])
        );
    }

    #[test]
    fn registers_exactly_the_frozen_command_set() {
        let source = include_str!("lib.rs");
        let mut registered: Vec<&str> = source
            .lines()
            .filter_map(|line| line.trim().strip_prefix("commands::"))
            .map(|line| line.trim_end_matches(','))
            .collect();
        registered.sort_unstable();
        let mut expected = COMMANDS.to_vec();
        expected.sort_unstable();
        assert_eq!(
            registered, expected,
            "the handler list must match COMMANDS; update both together"
        );
    }
}
