#![cfg(feature = "stub")]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes_ygg_app_lib::identity::Identity;
use hermes_ygg_app_lib::protocol::{ConnectionState, ConnectionStatus};
use hermes_ygg_app_lib::sidecar::manager::{SidecarManager, StatusCallback};
use hermes_ygg_app_lib::storage::atomic_file;
use hermes_ygg_app_lib::ticket;

const ZERO_KEY: &str = "00000000000000000000000000000000000000000000000000000000000000003b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";
const TICKET: &str = "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";

#[tokio::test]
async fn starts_restarts_and_stops_the_stub_sidecar() {
    let stub = env!("CARGO_BIN_EXE_yggstack-stub");
    let dir = tempfile::tempdir().expect("temp dir");
    let identity = Identity::from_key_hex(ZERO_KEY).expect("identity");
    atomic_file::write_private(
        &dir.path().join("ygg.key"),
        format!("{ZERO_KEY}\n").as_bytes(),
    )
    .expect("key");

    let args_log = dir.path().join("args.log");
    std::env::set_var("YGG_STUB_ARGS", &args_log);

    let statuses = Arc::new(Mutex::new(Vec::new()));
    let sink: StatusCallback = {
        let statuses = Arc::clone(&statuses);
        Arc::new(move |status: ConnectionStatus| {
            statuses.lock().expect("status lock").push(status.state);
        })
    };

    // The default verifier refuses the stub: its digest is not in the pinned manifest.
    let refusing = SidecarManager::new(stub, identity.clone(), dir.path(), Arc::clone(&sink))
        .expect("manager")
        .with_timing(
            Duration::from_millis(50),
            Duration::from_millis(200),
            Duration::from_secs(1),
        );
    let error = refusing
        .start(Some(ticket::parse(TICKET).expect("ticket")))
        .await
        .expect_err("digest mismatch");
    assert!(
        error.message.contains("integrity") || error.message.contains("missing"),
        "unexpected error: {}",
        error.message
    );
    assert!(!args_log.exists(), "a refused executable must never run");

    let manager = Arc::new(
        SidecarManager::new(stub, identity, dir.path(), sink)
            .expect("manager")
            .with_verifier(Arc::new(
                |_: &std::path::Path| -> Result<(), hermes_ygg_app_lib::errors::AppError> {
                    Ok(())
                },
            ))
            .with_timing(
                Duration::from_millis(50),
                Duration::from_millis(200),
                Duration::from_secs(3),
            ),
    );

    let ticket = ticket::parse(TICKET).expect("ticket");
    let status = manager.start(Some(ticket)).await.expect("start");
    assert_eq!(status.state, ConnectionState::Connected);
    assert!(manager.local_port().await.is_some());

    let arguments = std::fs::read_to_string(&args_log).expect("args");
    assert!(arguments.contains("-local-tcp"));
    assert!(arguments.contains("127.0.0.1:"));
    assert!(!arguments.contains("-autoconf"));

    manager.shutdown().await;
    assert!(manager.local_port().await.is_none());

    // A crash is restarted with backoff while the monitor is running.
    std::env::set_var("YGG_STUB_EXIT_AFTER_MS", "300");
    let monitor = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.monitor().await })
    };
    manager
        .start(Some(ticket::parse(TICKET).expect("ticket")))
        .await
        .expect("restart");
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    manager.shutdown().await;
    monitor.abort();
    std::env::remove_var("YGG_STUB_EXIT_AFTER_MS");

    let arguments = std::fs::read_to_string(&args_log).expect("args");
    let starts = arguments
        .lines()
        .filter(|line| line.contains("-local-tcp"))
        .count();
    assert!(
        starts >= 2,
        "the monitor must restart the child: {arguments}"
    );
    assert!(statuses
        .lock()
        .expect("status lock")
        .contains(&ConnectionState::Error));
}
