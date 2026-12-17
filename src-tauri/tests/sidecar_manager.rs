#![cfg(feature = "stub")]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes_ygg_app_lib::identity::Identity;
use hermes_ygg_app_lib::protocol::{ConnectionState, ConnectionStatus};
use hermes_ygg_app_lib::sidecar::manager::{SidecarManager, StatusCallback};
use hermes_ygg_app_lib::storage::atomic_file;
use hermes_ygg_app_lib::ticket;

/// Tests that inject `YGG_STUB_*` process-wide must not overlap.
static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const ZERO_KEY: &str = "00000000000000000000000000000000000000000000000000000000000000003b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";
const TICKET: &str = "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";

#[tokio::test]
async fn starts_restarts_and_stops_the_stub_sidecar() {
    let _serial = ENV_LOCK.lock().await;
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

/// BUG-5: a connect attempt must not block `status()` / `local_port()`. The
/// stub runs but never binds its mapping, so `start()` sits in the ready wait.
#[tokio::test]
async fn status_answers_while_start_waits_for_an_unreachable_mapping() {
    let _serial = ENV_LOCK.lock().await;
    let stub = env!("CARGO_BIN_EXE_yggstack-stub");
    let dir = tempfile::tempdir().expect("temp dir");
    let identity = Identity::from_key_hex(ZERO_KEY).expect("identity");
    atomic_file::write_private(
        &dir.path().join("ygg.key"),
        format!("{ZERO_KEY}\n").as_bytes(),
    )
    .expect("key");

    std::env::set_var("YGG_STUB_NO_LISTEN", "1");
    let manager = Arc::new(
        SidecarManager::new(
            stub,
            identity,
            dir.path(),
            Arc::new(|_: ConnectionStatus| {}),
        )
        .expect("manager")
        .with_verifier(Arc::new(
            |_: &std::path::Path| -> Result<(), hermes_ygg_app_lib::errors::AppError> { Ok(()) },
        ))
        .with_timing(
            Duration::from_millis(50),
            Duration::from_millis(200),
            Duration::from_secs(3),
        ),
    );

    let ticket = ticket::parse(TICKET).expect("ticket");
    let starting = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.start(Some(ticket)).await })
    };
    // Let `start` reach the ready wait (the mapping never accepts).
    tokio::time::sleep(Duration::from_millis(300)).await;

    let budget = Duration::from_millis(100);
    tokio::time::timeout(budget, manager.local_port())
        .await
        .expect("local_port must answer during a connect attempt");
    tokio::time::timeout(budget, manager.status())
        .await
        .expect("status must answer during a connect attempt");

    std::env::remove_var("YGG_STUB_NO_LISTEN");
    let error = starting
        .await
        .expect("start task")
        .expect_err("the mapping never becomes ready");
    assert!(error.message.contains("did not become ready"));
    assert!(manager.local_port().await.is_none());
}

/// BUG-5 follow-up: a slow attempt that times out must not stop the child a
/// newer `start` already replaced it with. The stub runs without binding its
/// mapping for attempt A, then binds normally for attempt B.
#[tokio::test]
async fn a_timed_out_start_does_not_stop_the_newer_child() {
    let _serial = ENV_LOCK.lock().await;
    let stub = env!("CARGO_BIN_EXE_yggstack-stub");
    let dir = tempfile::tempdir().expect("temp dir");
    let identity = Identity::from_key_hex(ZERO_KEY).expect("identity");
    atomic_file::write_private(
        &dir.path().join("ygg.key"),
        format!("{ZERO_KEY}\n").as_bytes(),
    )
    .expect("key");

    let manager = Arc::new(
        SidecarManager::new(
            stub,
            identity,
            dir.path(),
            Arc::new(|_: ConnectionStatus| {}),
        )
        .expect("manager")
        .with_verifier(Arc::new(
            |_: &std::path::Path| -> Result<(), hermes_ygg_app_lib::errors::AppError> { Ok(()) },
        ))
        .with_timing(
            Duration::from_millis(50),
            Duration::from_millis(200),
            Duration::from_secs(3),
        ),
    );

    // Attempt A: the stub never binds, so the ready wait runs to its timeout.
    std::env::set_var("YGG_STUB_NO_LISTEN", "1");
    let slow = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move {
            manager
                .start(Some(ticket::parse(TICKET).expect("ticket")))
                .await
        })
    };
    // Let the child read the environment and reach its no-listen loop.
    tokio::time::sleep(Duration::from_millis(300)).await;
    // The pre-start stale cleanup reads this pid file and would kill attempt
    // A's child before A can time out; removing it keeps the scenario to the
    // real race (B replaces A through `stop_child`).
    std::fs::remove_file(dir.path().join("yggstack.pid")).expect("pid file");
    std::env::remove_var("YGG_STUB_NO_LISTEN");

    // Attempt B: a valid ticket that really maps, while A still waits.
    let connected = manager
        .start(Some(ticket::parse(TICKET).expect("ticket")))
        .await
        .expect("the newer start must connect");
    assert_eq!(connected.state, ConnectionState::Connected);
    let port = manager.local_port().await.expect("a mapped port");

    // A now times out. It must leave B's child and port alone.
    let late = slow.await.expect("slow start task");
    // The stale attempt reports the current (connected) state, not its failure.
    assert_eq!(late.expect("stale start").state, ConnectionState::Connected);
    assert_eq!(
        manager.local_port().await,
        Some(port),
        "the stale attempt must not clear the newer mapping"
    );
    assert_eq!(
        manager.status().await.state,
        ConnectionState::Connected,
        "the stale attempt must not report its own failure"
    );
    // The newer child is still running: its mapping still accepts connections.
    tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("the newer child must still listen");
    manager.shutdown().await;
}

/// A ticket saved while the monitor waits out a crash backoff must win: the
/// monitor's restart re-reads the current ticket and must not kill the mapped
/// sidecar a newer `start` already brought up. Without the re-check the
/// restart spawns a ticketless child and the app stays disconnected until the
/// operator restarts it — the first-connect failure seen in the manual smoke.
#[tokio::test]
async fn a_monitor_restart_keeps_the_ticket_saved_while_it_waits() {
    let _serial = ENV_LOCK.lock().await;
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

    let manager = Arc::new(
        SidecarManager::new(
            stub,
            identity,
            dir.path(),
            Arc::new(|_: ConnectionStatus| {}),
        )
        .expect("manager")
        .with_verifier(Arc::new(
            |_: &std::path::Path| -> Result<(), hermes_ygg_app_lib::errors::AppError> { Ok(()) },
        ))
        .with_timing(
            Duration::from_millis(1_500),
            Duration::from_millis(3_000),
            Duration::from_secs(2),
        ),
    );

    // The boot start has no ticket and its child exits after 400 ms, clear of
    // `start`'s own 200 ms startup check.
    std::env::set_var("YGG_STUB_EXIT_AFTER_MS", "400");
    manager.start(None).await.expect("boot start");
    std::env::remove_var("YGG_STUB_EXIT_AFTER_MS");

    let monitor = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.monitor().await })
    };

    // Let the monitor detect the exit and begin its 1.5 s backoff.
    tokio::time::sleep(Duration::from_millis(600)).await;

    // The operator saves a ticket during that backoff: the mapped child starts
    // and `start` probes the stub handshake.
    let started = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move {
            manager
                .start(Some(ticket::parse(TICKET).expect("ticket")))
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    let port = manager
        .local_port()
        .await
        .expect("the mapping binds at once");

    // The monitor's stale restart would run about here.
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(
        manager.local_port().await,
        Some(port),
        "the monitor must keep the mapped sidecar a newer start brought up"
    );
    tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("the mapped child must still listen");

    let status = started.await.expect("start task").expect("mapped start");
    assert_eq!(status.state, ConnectionState::Connected);

    manager.shutdown().await;
    monitor.abort();
    std::env::remove_var("YGG_STUB_ARGS");
}

async fn wait_for_state(manager: &SidecarManager, expected: ConnectionState) -> ConnectionStatus {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let status = manager.status().await;
        if status.state == expected {
            return status;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "status stayed {:?}, expected {:?}",
            status,
            expected
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A local mapping that accepts TCP without answering the challenge is not a
/// usable agent connection: the status must not claim Connected.
#[tokio::test]
async fn a_silent_mapping_is_not_reported_connected() {
    let _serial = ENV_LOCK.lock().await;
    let stub = env!("CARGO_BIN_EXE_yggstack-stub");
    let dir = tempfile::tempdir().expect("temp dir");
    let identity = Identity::from_key_hex(ZERO_KEY).expect("identity");
    atomic_file::write_private(
        &dir.path().join("ygg.key"),
        format!("{ZERO_KEY}\n").as_bytes(),
    )
    .expect("key");

    std::env::set_var("YGG_STUB_SILENT_ACCEPTS", "1000");
    let manager = Arc::new(
        SidecarManager::new(
            stub,
            identity,
            dir.path(),
            Arc::new(|_: ConnectionStatus| {}),
        )
        .expect("manager")
        .with_verifier(Arc::new(
            |_: &std::path::Path| -> Result<(), hermes_ygg_app_lib::errors::AppError> { Ok(()) },
        ))
        .with_timing(
            Duration::from_millis(50),
            Duration::from_millis(200),
            Duration::from_secs(3),
        ),
    );

    let status = manager
        .start(Some(ticket::parse(TICKET).expect("ticket")))
        .await
        .expect("mapped start");
    std::env::remove_var("YGG_STUB_SILENT_ACCEPTS");

    assert_eq!(status.state, ConnectionState::Connecting);
    assert_eq!(status.rtt_ms, None);
    let current = manager.status().await;
    assert_eq!(current.state, ConnectionState::Connecting);
    assert_eq!(current.rtt_ms, None);
    assert!(
        manager.local_port().await.is_some(),
        "the silent mapping must stay available for retries"
    );
    manager.shutdown().await;
}

/// Once the agent answers the challenge, the monitor promotes the same
/// mapping to Connected with the measured handshake RTT.
#[tokio::test]
async fn a_silent_start_promotes_when_the_monitor_handshake_answers() {
    let _serial = ENV_LOCK.lock().await;
    let stub = env!("CARGO_BIN_EXE_yggstack-stub");
    let dir = tempfile::tempdir().expect("temp dir");
    let identity = Identity::from_key_hex(ZERO_KEY).expect("identity");
    atomic_file::write_private(
        &dir.path().join("ygg.key"),
        format!("{ZERO_KEY}\n").as_bytes(),
    )
    .expect("key");

    // Accept 1 is the readiness TCP check and accept 2 is `start`'s probe.
    std::env::set_var("YGG_STUB_SILENT_ACCEPTS", "2");
    let manager = Arc::new(
        SidecarManager::new(
            stub,
            identity,
            dir.path(),
            Arc::new(|_: ConnectionStatus| {}),
        )
        .expect("manager")
        .with_verifier(Arc::new(
            |_: &std::path::Path| -> Result<(), hermes_ygg_app_lib::errors::AppError> { Ok(()) },
        ))
        .with_timing(
            Duration::from_millis(50),
            Duration::from_millis(200),
            Duration::from_secs(3),
        ),
    );

    let status = manager
        .start(Some(ticket::parse(TICKET).expect("ticket")))
        .await
        .expect("mapped start");
    std::env::remove_var("YGG_STUB_SILENT_ACCEPTS");
    assert_eq!(status.state, ConnectionState::Connecting);

    let monitor = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.monitor().await })
    };
    let connected = wait_for_state(&manager, ConnectionState::Connected).await;
    assert!(connected.rtt_ms.is_some(), "connected must carry an RTT");
    assert!(manager.local_port().await.is_some());

    manager.shutdown().await;
    monitor.abort();
}

/// Periodic health probing catches an agent that stopped answering and drops
/// the stale Connected status and RTT until the handshake works again.
#[tokio::test]
async fn a_periodic_probe_failure_leaves_a_connected_status() {
    let _serial = ENV_LOCK.lock().await;
    let stub = env!("CARGO_BIN_EXE_yggstack-stub");
    let dir = tempfile::tempdir().expect("temp dir");
    let identity = Identity::from_key_hex(ZERO_KEY).expect("identity");
    atomic_file::write_private(
        &dir.path().join("ygg.key"),
        format!("{ZERO_KEY}\n").as_bytes(),
    )
    .expect("key");

    // Readiness and the start-up probe are answered; later probes are silent.
    std::env::set_var("YGG_STUB_SILENT_AFTER", "2");
    let manager = Arc::new(
        SidecarManager::new(
            stub,
            identity,
            dir.path(),
            Arc::new(|_: ConnectionStatus| {}),
        )
        .expect("manager")
        .with_verifier(Arc::new(
            |_: &std::path::Path| -> Result<(), hermes_ygg_app_lib::errors::AppError> { Ok(()) },
        ))
        .with_timing(
            Duration::from_millis(50),
            Duration::from_millis(200),
            Duration::from_secs(3),
        )
        .with_probe_timing(Duration::from_millis(80), Duration::from_millis(120)),
    );

    let status = manager
        .start(Some(ticket::parse(TICKET).expect("ticket")))
        .await
        .expect("mapped start");
    std::env::remove_var("YGG_STUB_SILENT_AFTER");
    assert_eq!(status.state, ConnectionState::Connected);
    assert!(status.rtt_ms.is_some());

    let monitor = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move { manager.monitor().await })
    };
    let demoted = wait_for_state(&manager, ConnectionState::Connecting).await;
    assert_eq!(demoted.rtt_ms, None);
    assert!(manager.local_port().await.is_some());

    manager.shutdown().await;
    monitor.abort();
}

/// Replacing the sidecar drops the old mapping: the previous connection's
/// RTT must not leak into the new attempt's status.
#[tokio::test]
async fn a_restart_clears_the_previous_connections_rtt() {
    let _serial = ENV_LOCK.lock().await;
    let stub = env!("CARGO_BIN_EXE_yggstack-stub");
    let dir = tempfile::tempdir().expect("temp dir");
    let identity = Identity::from_key_hex(ZERO_KEY).expect("identity");
    atomic_file::write_private(
        &dir.path().join("ygg.key"),
        format!("{ZERO_KEY}\n").as_bytes(),
    )
    .expect("key");

    let manager = Arc::new(
        SidecarManager::new(
            stub,
            identity,
            dir.path(),
            Arc::new(|_: ConnectionStatus| {}),
        )
        .expect("manager")
        .with_verifier(Arc::new(
            |_: &std::path::Path| -> Result<(), hermes_ygg_app_lib::errors::AppError> { Ok(()) },
        ))
        .with_timing(
            Duration::from_millis(50),
            Duration::from_millis(200),
            Duration::from_secs(3),
        ),
    );

    let connected = manager
        .start(Some(ticket::parse(TICKET).expect("ticket")))
        .await
        .expect("first start");
    assert_eq!(connected.state, ConnectionState::Connected);
    assert!(connected.rtt_ms.is_some());

    std::env::set_var("YGG_STUB_SILENT_ACCEPTS", "2");
    let restarting = {
        let manager = Arc::clone(&manager);
        tokio::spawn(async move {
            manager
                .start(Some(ticket::parse(TICKET).expect("ticket")))
                .await
        })
    };
    // The previous RTT must clear while the new start-up probe is still
    // waiting, not only once that probe finishes.
    let deadline = tokio::time::Instant::now() + Duration::from_millis(1_500);
    let mut cleared_during_start = false;
    while tokio::time::Instant::now() < deadline {
        let status = manager.status().await;
        if status.state == ConnectionState::Connecting && status.rtt_ms.is_none() {
            cleared_during_start = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let restarted = restarting
        .await
        .expect("restart task")
        .expect("mapped restart");
    std::env::remove_var("YGG_STUB_SILENT_ACCEPTS");
    assert!(
        cleared_during_start,
        "restart kept the previous connection status while the probe waited"
    );
    assert_eq!(restarted.state, ConnectionState::Connecting);
    assert_eq!(restarted.rtt_ms, None);

    manager.shutdown().await;
}
