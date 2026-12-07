use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};

use crate::errors::AppError;
use crate::identity::Identity;
use crate::storage::atomic_file;

pub const PEERS_SNAPSHOT: &str = include_str!("../../../sidecar/peers.txt");
const PEER_SCHEMES: [&str; 7] = ["tcp", "tls", "quic", "ws", "wss", "socks", "http"];

/// A static base config. `-autoconf` is never used: it would generate a new
/// identity on every start.
fn base_config() -> Value {
    json!({
        "Peers": [],
        "InterfacePeers": {},
        "Listen": [],
        "AdminListen": "none",
        "MulticastInterfaces": [],
        "AllowedPublicKeys": [],
        "GroupPassword": "",
        "IfName": "auto",
        "IfMTU": 65535,
        "NodeInfoPrivacy": false,
        "NodeInfo": null
    })
}

pub fn parse_peers(text: &str) -> Result<Vec<String>, AppError> {
    let mut peers = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let valid_scheme = PEER_SCHEMES
            .iter()
            .any(|scheme| line.starts_with(&format!("{scheme}://")));
        if !valid_scheme || line.chars().any(char::is_whitespace) {
            return Err(AppError::sidecar(
                "The bundled Yggdrasil peer snapshot contains an invalid peer URI.",
            ));
        }
        peers.push(line.to_owned());
    }
    if peers.is_empty() {
        return Err(AppError::sidecar(
            "The bundled Yggdrasil peer snapshot is empty.",
        ));
    }
    Ok(peers)
}

pub fn bundled_peers() -> Result<Vec<String>, AppError> {
    parse_peers(PEERS_SNAPSHOT)
}

pub fn compose_config(key_hex: &str, peers: &[String]) -> Result<Value, AppError> {
    if peers.is_empty() {
        return Err(AppError::sidecar(
            "The Yggdrasil peer snapshot is empty; refusing to start an isolated node.",
        ));
    }
    let mut config = base_config();
    config["PrivateKey"] = json!(key_hex);
    config["Peers"] = json!(peers);
    Ok(config)
}

pub fn write_config(path: &Path, key_hex: &str, peers: &[String]) -> Result<(), AppError> {
    let config = compose_config(key_hex, peers)?;
    let payload = format!(
        "{}\n",
        serde_json::to_string_pretty(&config)
            .map_err(|_| AppError::sidecar("The Yggdrasil config could not be encoded."))?
    );
    atomic_file::write_private(path, payload.as_bytes()).map_err(|error| {
        AppError::sidecar(format!(
            "The Yggdrasil config could not be written ({}).",
            error.kind()
        ))
    })
}

pub fn run_helper(binary: &Path, args: &[&str]) -> Result<String, AppError> {
    let output = Command::new(binary).args(args).output().map_err(|error| {
        AppError::sidecar(format!("yggstack could not run ({}).", error.kind()))
    })?;
    if !output.status.success() {
        return Err(AppError::sidecar(
            "yggstack failed to prepare the Yggdrasil configuration.",
        ));
    }
    String::from_utf8(output.stdout)
        .map(|text| text.trim().to_owned())
        .map_err(|_| AppError::sidecar("yggstack returned non-UTF-8 output."))
}

/// Generates the first identity exactly the way the channel does.
pub fn generate_key(binary: &Path) -> Result<String, AppError> {
    let output = run_helper(binary, &["-genconf", "-json"])?;
    let config: Value = serde_json::from_str(&output)
        .map_err(|_| AppError::sidecar("yggstack -genconf did not return JSON."))?;
    let key = config
        .get("PrivateKey")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::sidecar("yggstack -genconf did not return a private key."))?;
    Identity::from_key_hex(key)?;
    Ok(key.to_owned())
}

pub fn ensure_identity(
    binary: &Path,
    key_path: &Path,
    _conf_path: &Path,
) -> Result<Identity, AppError> {
    Identity::load_or_generate(key_path, || generate_key(binary))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "00000000000000000000000000000000000000000000000000000000000000003b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";

    #[test]
    fn parses_the_bundled_snapshot() {
        let peers = bundled_peers().expect("bundled peers");
        assert!(!peers.is_empty());
        assert!(peers.iter().all(|peer| peer.contains("://")));
    }

    #[test]
    fn rejects_empty_or_malformed_snapshots() {
        assert!(parse_peers("# only comments\n\n").is_err());
        assert!(parse_peers("not-a-uri\n").is_err());
        assert!(parse_peers("tcp://peer with space:1234\n").is_err());
    }

    #[test]
    fn composes_a_static_config_with_the_key_and_peers() {
        let peers = vec!["tls://peer.example:443".to_owned()];
        let config = compose_config(KEY, &peers).expect("config");
        assert_eq!(config["PrivateKey"], KEY);
        assert_eq!(config["Peers"], json!(peers));
        assert_eq!(config["AdminListen"], "none");
        assert_eq!(config["MulticastInterfaces"], json!([]));
        assert!(config.get("PrivateKeyPath").is_none());
    }

    #[test]
    fn refuses_an_empty_peer_list() {
        assert!(compose_config(KEY, &[]).is_err());
    }

    #[test]
    fn writes_an_owner_only_config() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("ygg.conf");
        write_config(&path, KEY, &["tls://peer.example:443".to_owned()]).expect("write");
        let config: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
        assert_eq!(config["PrivateKey"], KEY);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
