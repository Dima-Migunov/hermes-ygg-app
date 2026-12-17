use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use crate::errors::AppError;
use crate::identity::Identity;
use crate::protocol::ConnectionStatus;
use crate::sidecar::config;
use crate::ticket::Ticket;

pub type StatusCallback = Arc<dyn Fn(ConnectionStatus) + Send + Sync>;
pub type BinaryVerifier = Arc<dyn Fn(&Path) -> Result<(), AppError> + Send + Sync>;

/// How the Yggdrasil node runs: a spawned `yggstack` child process on
/// desktop, or the in-process gomobile node on Android. Both expose the
/// same loopback TCP mapping, so the rest of the manager is shared.
enum NodeBackend {
    Process(PathBuf),
    #[cfg(target_os = "android")]
    Android(Arc<crate::android_node::AndroidNode<tauri::Wry>>),
}

fn current_status(inner: &Inner) -> ConnectionStatus {
    if let Some(rtt_ms) = inner.rtt_ms {
        ConnectionStatus::connected_with_rtt(rtt_ms)
    } else if inner.local_port.is_some() {
        ConnectionStatus::connecting()
    } else {
        ConnectionStatus::disconnected()
    }
}

struct Inner {
    child: Option<Child>,
    local_port: Option<u16>,
    /// Incremented by every `start`, so a slow attempt can tell that a newer
    /// one replaced it while it was waiting.
    attempt: u64,
    ticket: Option<Ticket>,
    backoff: Duration,
    rtt_ms: Option<u64>,
    capabilities: crate::protocol::Capabilities,
    capabilities_probed: bool,
}

pub struct SidecarManager {
    backend: NodeBackend,
    identity: Identity,
    conf_path: PathBuf,
    pid_path: PathBuf,
    peers: Vec<String>,
    inner: Mutex<Inner>,
    status: StatusCallback,
    verifier: BinaryVerifier,
    backoff_initial: Duration,
    backoff_max: Duration,
    ready_timeout: Duration,
    probe_interval: Duration,
    probe_timeout: Duration,
    shutting_down: AtomicBool,
}

impl SidecarManager {
    pub fn new(
        binary: impl Into<PathBuf>,
        identity: Identity,
        state_dir: &Path,
        status: StatusCallback,
    ) -> Result<Self, AppError> {
        Self::with_backend(
            NodeBackend::Process(binary.into()),
            identity,
            state_dir,
            status,
        )
    }

    #[cfg(target_os = "android")]
    pub fn with_android_node(
        node: Arc<crate::android_node::AndroidNode<tauri::Wry>>,
        identity: Identity,
        state_dir: &Path,
        status: StatusCallback,
    ) -> Result<Self, AppError> {
        Self::with_backend(NodeBackend::Android(node), identity, state_dir, status)
    }

    fn with_backend(
        backend: NodeBackend,
        identity: Identity,
        state_dir: &Path,
        status: StatusCallback,
    ) -> Result<Self, AppError> {
        let peers = config::bundled_peers()?;
        Ok(Self {
            backend,
            identity,
            conf_path: state_dir.join("ygg.conf"),
            pid_path: state_dir.join("yggstack.pid"),
            peers,
            inner: Mutex::new(Inner {
                child: None,
                local_port: None,
                attempt: 0,
                ticket: None,
                backoff: Duration::from_millis(500),
                rtt_ms: None,
                capabilities: crate::protocol::Capabilities::default(),
                capabilities_probed: false,
            }),
            status,
            verifier: Arc::new(crate::sidecar::install::verify_bundled),
            backoff_initial: Duration::from_millis(500),
            backoff_max: Duration::from_secs(30),
            ready_timeout: Duration::from_secs(10),
            probe_interval: Duration::from_secs(30),
            probe_timeout: Duration::from_secs(5),
            shutting_down: AtomicBool::new(false),
        })
    }

    /// Shortens the retry and readiness timings for integration tests.
    pub fn with_timing(
        mut self,
        backoff_initial: Duration,
        backoff_max: Duration,
        ready_timeout: Duration,
    ) -> Self {
        self.backoff_initial = backoff_initial;
        self.backoff_max = backoff_max;
        self.ready_timeout = ready_timeout;
        self
    }

    pub fn with_verifier(mut self, verifier: BinaryVerifier) -> Self {
        self.verifier = verifier;
        self
    }

    /// Shortens the monitor's healthy probe interval and probe budget for tests.
    pub fn with_probe_timing(mut self, probe_interval: Duration, probe_timeout: Duration) -> Self {
        self.probe_interval = probe_interval;
        self.probe_timeout = probe_timeout;
        self
    }

    fn emit(&self, status: ConnectionStatus) {
        (self.status)(status);
    }

    pub async fn status(&self) -> ConnectionStatus {
        let inner = self.inner.lock().await;
        current_status(&inner)
    }

    pub async fn local_port(&self) -> Option<u16> {
        self.inner.lock().await.local_port
    }

    pub async fn capabilities(&self) -> crate::protocol::Capabilities {
        let (port, probed) = {
            let inner = self.inner.lock().await;
            (inner.local_port, inner.capabilities_probed)
        };
        let Some(port) = port else {
            return crate::protocol::Capabilities::default();
        };
        if probed {
            return self.inner.lock().await.capabilities;
        }
        // A cold Yggdrasil route can miss the start-up probe; retry lazily so
        // attachments and catalogs recover without a reconnect.
        if let Ok(info) = crate::client::probe_handshake(
            port,
            &self.identity,
            crate::client::ExchangeTimeouts {
                handshake: Duration::from_secs(5),
                turn: Duration::from_secs(5),
            },
        )
        .await
        {
            let promoted = {
                let mut inner = self.inner.lock().await;
                if inner.local_port == Some(port) {
                    inner.rtt_ms = Some(info.rtt_ms);
                    inner.capabilities = info.capabilities;
                    inner.capabilities_probed = true;
                    Some(info.rtt_ms)
                } else {
                    None
                }
            };
            if let Some(rtt_ms) = promoted {
                self.emit(ConnectionStatus::connected_with_rtt(rtt_ms));
            }
        }
        self.inner.lock().await.capabilities
    }

    /// (Re)starts one sidecar process, optionally adding the local TCP mapping.
    pub async fn start(&self, ticket: Option<Ticket>) -> Result<ConnectionStatus, AppError> {
        self.shutting_down.store(false, Ordering::SeqCst);
        // The previous child and mapping are about to be replaced, so drop its
        // verified state before cleanup can block the status for seconds.
        {
            let mut inner = self.inner.lock().await;
            inner.rtt_ms = None;
            inner.capabilities = crate::protocol::Capabilities::default();
            inner.capabilities_probed = false;
        }
        self.emit(ConnectionStatus::connecting());

        // A crash or force-quit can leave the previous node alive; two nodes
        // with one key break the mesh route, so the new run starts clean.
        #[cfg(all(unix, not(target_os = "android")))]
        {
            let pid_path = self.pid_path.clone();
            let conf_path = self.conf_path.clone();
            let _ =
                tokio::task::spawn_blocking(move || cleanup_stale_sidecar(&pid_path, &conf_path))
                    .await;
        }
        // The executable is verified before every spawn, not only at startup.
        // The Android AAR node has no executable to verify; its integrity
        // comes from the signed APK.
        #[cfg(not(target_os = "android"))]
        {
            let NodeBackend::Process(binary) = &self.backend;
            (self.verifier)(binary)?;
        }

        // The lock is released before waiting: `status()` and `local_port()`
        // must answer during a connect attempt instead of blocking for it.
        let (local_port, attempt) = {
            let mut inner = self.inner.lock().await;
            stop_child(&mut inner).await;
            inner.local_port = None;
            inner.rtt_ms = None;
            inner.capabilities = crate::protocol::Capabilities::default();
            inner.capabilities_probed = false;
            inner.attempt += 1;
            let attempt = inner.attempt;
            inner.ticket = ticket.clone();

            config::write_config(&self.conf_path, self.identity.key_hex(), &self.peers)?;

            let local_port = match &ticket {
                Some(_) => Some(select_local_port()?),
                None => None,
            };
            inner.local_port = local_port;

            match &self.backend {
                NodeBackend::Process(binary) => {
                    let args = sidecar_args(&self.conf_path, ticket.as_ref(), local_port);
                    let child = Command::new(binary)
                        .args(&args)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .kill_on_drop(true)
                        .spawn()
                        .map_err(|error| {
                            AppError::sidecar(format!(
                                "yggstack could not be started ({}).",
                                error.kind()
                            ))
                        })?;
                    if let Some(pid) = child.id() {
                        let _ = std::fs::write(&self.pid_path, pid.to_string());
                    }
                    inner.child = Some(child);
                }
                #[cfg(target_os = "android")]
                NodeBackend::Android(node) => {
                    let mapping = match (&ticket, local_port) {
                        (Some(ticket), Some(port)) => ticket.local_mapping(port),
                        _ => String::new(),
                    };
                    let peers = self.peers.join("\n");
                    node.start(self.identity.key_hex(), &peers, &mapping)
                        .await?;
                }
            }
            (local_port, attempt)
        };

        if let Some(port) = local_port {
            let ready = self.wait_until_ready(port).await;
            if let Err(error) = ready {
                {
                    let mut inner = self.inner.lock().await;
                    // A newer `start` replaced this attempt while it waited: its
                    // child and port belong to it now, so this failure must not
                    // stop them or report its own error.
                    if inner.attempt != attempt || inner.local_port != Some(port) {
                        return Ok(current_status(&inner));
                    }
                    stop_child(&mut inner).await;
                    inner.local_port = None;
                }
                self.emit(ConnectionStatus::error(error.message.clone()));
                return Err(error);
            }
            // Bounded so an offline peer delays connect by at most two seconds.
            let probe = crate::client::probe_handshake(
                port,
                &self.identity,
                crate::client::ExchangeTimeouts {
                    handshake: Duration::from_secs(2),
                    turn: Duration::from_secs(2),
                },
            )
            .await;
            let mut inner = self.inner.lock().await;
            if inner.attempt != attempt || inner.local_port != Some(port) {
                // A newer `start` replaced this attempt while it waited; that
                // call owns the status, so this one reports the current state.
                return Ok(current_status(&inner));
            }
            let status = match probe {
                Ok(info) => {
                    inner.rtt_ms = Some(info.rtt_ms);
                    inner.capabilities = info.capabilities;
                    inner.capabilities_probed = true;
                    ConnectionStatus::connected_with_rtt(info.rtt_ms)
                }
                Err(_) => {
                    // The local mapping accepts TCP before the remote agent
                    // answers. Keep the child and port for monitor retries,
                    // but never report a verified connection without a hello.
                    if inner.rtt_ms.is_none() {
                        inner.capabilities = crate::protocol::Capabilities::default();
                        inner.capabilities_probed = false;
                    }
                    current_status(&inner)
                }
            };
            drop(inner);
            self.emit(status.clone());
            return Ok(status);
        }

        // No ticket: keep the node running (it may join peers) but report
        // disconnected because there is no local mapping to connect to.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut inner = self.inner.lock().await;
        if inner.attempt != attempt {
            // Another `start` took over during the start-up pause.
            return Ok(current_status(&inner));
        }
        if let Some(child) = inner.child.as_mut() {
            if let Ok(Some(code)) = child.try_wait() {
                inner.child = None;
                inner.rtt_ms = None;
                inner.capabilities = crate::protocol::Capabilities::default();
                inner.capabilities_probed = false;
                drop(inner);
                let error =
                    AppError::sidecar(format!("yggstack exited during startup (status {code})."));
                self.emit(ConnectionStatus::error(error.message.clone()));
                return Err(error);
            }
        }
        drop(inner);
        self.emit(ConnectionStatus::disconnected());
        Ok(ConnectionStatus::disconnected())
    }

    async fn wait_until_ready(&self, port: u16) -> Result<(), AppError> {
        let deadline = tokio::time::Instant::now() + self.ready_timeout;
        loop {
            let exited = {
                let mut inner = self.inner.lock().await;
                match inner.child.as_mut() {
                    Some(child) => match child.try_wait() {
                        Ok(Some(code)) => {
                            inner.child = None;
                            Some(code)
                        }
                        _ => None,
                    },
                    None => None,
                }
            };
            if let Some(code) = exited {
                return Err(AppError::sidecar(format!(
                    "yggstack exited during startup (status {code})."
                )));
            }
            if let Ok(Ok(_)) = tokio::time::timeout(
                Duration::from_millis(250),
                TcpStream::connect(("127.0.0.1", port)),
            )
            .await
            {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(AppError::sidecar(
                    "The Yggdrasil local mapping did not become ready in time.",
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Restarts a crashed child and verifies the mapping with signed hello probes.
    pub async fn monitor(self: Arc<Self>) {
        let mut next_probe = tokio::time::Instant::now();
        let mut probe_backoff = Duration::from_secs(2);
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if self.shutting_down.load(Ordering::SeqCst) {
                return;
            }

            if tokio::time::Instant::now() >= next_probe {
                let target = {
                    let inner = self.inner.lock().await;
                    inner.local_port.map(|port| (port, inner.rtt_ms))
                };
                let mut healthy_interval = false;
                if let Some((port, previous_rtt)) = target {
                    // A cold Yggdrasil route often misses the 2 s start-up probe;
                    // keep probing so the status shows only a verified handshake.
                    match crate::client::probe_handshake(
                        port,
                        &self.identity,
                        crate::client::ExchangeTimeouts {
                            handshake: self.probe_timeout,
                            turn: self.probe_timeout,
                        },
                    )
                    .await
                    {
                        Ok(info) => {
                            let applied = {
                                let mut inner = self.inner.lock().await;
                                if inner.local_port == Some(port) {
                                    inner.rtt_ms = Some(info.rtt_ms);
                                    inner.capabilities = info.capabilities;
                                    inner.capabilities_probed = true;
                                    true
                                } else {
                                    false
                                }
                            };
                            if applied {
                                probe_backoff = Duration::from_secs(2);
                                healthy_interval = true;
                                self.emit(ConnectionStatus::connected_with_rtt(info.rtt_ms));
                            }
                        }
                        Err(_) => {
                            let demoted = {
                                let mut inner = self.inner.lock().await;
                                if inner.local_port == Some(port) && inner.rtt_ms == previous_rtt {
                                    if inner.rtt_ms.is_some() {
                                        inner.rtt_ms = None;
                                        inner.capabilities =
                                            crate::protocol::Capabilities::default();
                                        inner.capabilities_probed = false;
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            };
                            if demoted {
                                probe_backoff = Duration::from_secs(2);
                                self.emit(ConnectionStatus::connecting());
                            } else {
                                probe_backoff = (probe_backoff * 2).min(Duration::from_secs(30));
                            }
                        }
                    }
                }
                next_probe = tokio::time::Instant::now()
                    + if healthy_interval {
                        self.probe_interval
                    } else {
                        probe_backoff
                    };
            }

            let (exited, backoff) = {
                let mut inner = self.inner.lock().await;
                let exited = match inner.child.as_mut() {
                    Some(child) => matches!(child.try_wait(), Ok(Some(_))),
                    None => false,
                };
                if exited {
                    inner.child = None;
                    inner.local_port = None;
                    inner.rtt_ms = None;
                    inner.capabilities = crate::protocol::Capabilities::default();
                    inner.capabilities_probed = false;
                    let backoff = inner.backoff;
                    inner.backoff = (inner.backoff * 2).min(self.backoff_max);
                    (true, backoff)
                } else {
                    (false, Duration::ZERO)
                }
            };

            if !exited {
                continue;
            }

            self.emit(ConnectionStatus::error(
                "The Yggdrasil sidecar stopped unexpectedly. Reconnecting…",
            ));
            tokio::time::sleep(backoff).await;
            if self.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            // A saved ticket or a manual reconnect may have started a fresh
            // child during the backoff. Restarting then would kill a healthy
            // sidecar and resurrect a ticket older than the one saved now.
            let ticket = {
                let mut inner = self.inner.lock().await;
                let dead = match inner.child.as_mut() {
                    Some(child) => matches!(child.try_wait(), Ok(Some(_))),
                    None => true,
                };
                if !dead {
                    // A newer start owns the child: the backoff base belongs to
                    // the crash that never needed a restart, so reset it here.
                    inner.backoff = self.backoff_initial;
                    continue;
                }
                inner.child = None;
                inner.local_port = None;
                inner.ticket.clone()
            };
            match self.start(ticket).await {
                Ok(_) => {
                    let mut inner = self.inner.lock().await;
                    inner.backoff = self.backoff_initial;
                }
                Err(error) => self.emit(ConnectionStatus::error(error.message)),
            }
        }
    }

    pub async fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let mut inner = self.inner.lock().await;
        stop_child(&mut inner).await;
        #[cfg(target_os = "android")]
        if let NodeBackend::Android(node) = &self.backend {
            let _ = node.stop().await;
        }
        inner.local_port = None;
        inner.ticket = None;
        inner.rtt_ms = None;
        inner.capabilities = crate::protocol::Capabilities::default();
        inner.capabilities_probed = false;
        self.emit(ConnectionStatus::disconnected());
    }

    /// Stops the node for Android suspension but keeps the ticket, so
    /// `resume` reconnects exactly where the session left off.
    pub async fn suspend(&self) {
        let mut inner = self.inner.lock().await;
        stop_child(&mut inner).await;
        #[cfg(target_os = "android")]
        if let NodeBackend::Android(node) = &self.backend {
            let _ = node.stop().await;
        }
        inner.local_port = None;
        inner.rtt_ms = None;
        inner.capabilities = crate::protocol::Capabilities::default();
        inner.capabilities_probed = false;
        self.emit(ConnectionStatus::disconnected());
    }

    /// Restarts the node with the ticket kept by `suspend` (or none).
    pub async fn resume(&self) -> Result<ConnectionStatus, AppError> {
        let ticket = self.inner.lock().await.ticket.clone();
        self.start(ticket).await
    }
}

fn parse_pid(text: &str) -> Option<u32> {
    text.trim().parse::<u32>().ok().filter(|pid| *pid > 0)
}

#[cfg(all(unix, not(target_os = "android")))]
fn process_matches_conf(pid: u32, conf_path: &Path) -> bool {
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline"))
        .ok()
        .or_else(|| {
            std::process::Command::new("ps")
                .args(["-p", &pid.to_string(), "-o", "command="])
                .output()
                .ok()
                .map(|output| output.stdout)
        });
    let Some(cmdline) = cmdline else {
        return false;
    };
    String::from_utf8_lossy(&cmdline)
        .replace('\0', " ")
        .contains(&*conf_path.to_string_lossy())
}

#[cfg(all(unix, not(target_os = "android")))]
fn process_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// Terminates a yggstack left behind by an unclean exit of a previous run.
/// The PID is trusted only when its command line names this config file, so
/// a recycled PID is never killed.
#[cfg(all(unix, not(target_os = "android")))]
fn cleanup_stale_sidecar(pid_path: &Path, conf_path: &Path) {
    // shortcut: Unix only; the Windows build can still inherit an orphan after
    // a crash. Add a tasklist/`taskkill` branch when Windows crash reports appear.
    let Ok(text) = std::fs::read_to_string(pid_path) else {
        return;
    };
    let Some(pid) = parse_pid(&text) else {
        return;
    };
    if pid == std::process::id() || !process_matches_conf(pid, conf_path) {
        return;
    }
    let _ = std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if !process_alive(pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status();
}

async fn stop_child(inner: &mut Inner) {
    if let Some(mut child) = inner.child.take() {
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    }
}

pub fn select_local_port() -> Result<u16, AppError> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|_| AppError::sidecar("A local port could not be reserved."))?;
    let port = listener
        .local_addr()
        .map_err(|_| AppError::sidecar("A local port could not be read."))?
        .port();
    drop(listener);
    Ok(port)
}

pub fn sidecar_args(conf: &Path, ticket: Option<&Ticket>, local_port: Option<u16>) -> Vec<String> {
    let mut args = vec![
        "-useconffile".to_owned(),
        conf.to_string_lossy().into_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
    ];
    if let (Some(ticket), Some(port)) = (ticket, local_port) {
        args.push("-local-tcp".to_owned());
        args.push(ticket.local_mapping(port));
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ticket::parse as parse_ticket;

    const TICKET: &str = "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";

    #[test]
    fn builds_the_local_mapping_argument() {
        let ticket = parse_ticket(TICKET).expect("ticket");
        let args = sidecar_args(Path::new("/tmp/ygg.conf"), Some(&ticket), Some(4242));
        assert_eq!(
            args,
            vec![
                "-useconffile",
                "/tmp/ygg.conf",
                "-loglevel",
                "error",
                "-local-tcp",
                "127.0.0.1:4242:[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242"
            ]
        );
        assert!(!args.iter().any(|arg| arg == "-autoconf"));
    }

    #[test]
    fn omits_the_mapping_without_a_ticket() {
        let args = sidecar_args(Path::new("/tmp/ygg.conf"), None, None);
        assert!(!args.iter().any(|arg| arg == "-local-tcp"));
        assert!(!args.iter().any(|arg| arg == "-autoconf"));
    }

    #[test]
    fn selects_a_free_loopback_port() {
        let port = select_local_port().expect("port");
        assert!(port > 0);
    }

    #[test]
    fn parses_only_positive_pids() {
        assert_eq!(parse_pid("4242\n"), Some(4242));
        assert_eq!(parse_pid(" 7 "), Some(7));
        for bad in ["", "0", "-1", "12x", "1 2"] {
            assert_eq!(parse_pid(bad), None, "{bad:?}");
        }
    }

    #[cfg(all(unix, not(target_os = "android")))]
    #[test]
    fn ignores_a_pid_that_does_not_run_our_config() {
        // The test process itself is alive but was not started with this conf.
        assert!(!process_matches_conf(
            std::process::id(),
            Path::new("/nonexistent/ygg.conf")
        ));
        cleanup_stale_sidecar(
            Path::new("/nonexistent/yggstack.pid"),
            Path::new("/nonexistent/ygg.conf"),
        );
    }
}
