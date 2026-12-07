use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::errors::AppError;

pub const MANIFEST_JSON: &str = include_str!("../../../sidecar/manifest.json");

#[derive(Debug, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub source: String,
    pub release: String,
    pub assets: BTreeMap<String, Asset>,
}

#[derive(Debug, Deserialize)]
pub struct Asset {
    pub file: String,
    pub sha256: String,
}

static MANIFEST: OnceLock<Manifest> = OnceLock::new();

pub fn manifest() -> &'static Manifest {
    MANIFEST.get_or_init(|| {
        parse_manifest(MANIFEST_JSON).expect("the embedded yggstack manifest is valid")
    })
}

pub fn parse_manifest(json: &str) -> Result<Manifest, AppError> {
    let manifest: Manifest = serde_json::from_str(json)
        .map_err(|_| AppError::sidecar("The bundled yggstack manifest is malformed."))?;
    if manifest.version.is_empty() {
        return Err(AppError::sidecar(
            "The bundled yggstack manifest has no version.",
        ));
    }
    if manifest.assets.is_empty() {
        return Err(AppError::sidecar(
            "The bundled yggstack manifest has no assets.",
        ));
    }
    for (target, asset) in &manifest.assets {
        if target.is_empty() || asset.file.is_empty() {
            return Err(AppError::sidecar(
                "The bundled yggstack manifest has an incomplete asset entry.",
            ));
        }
        if asset.sha256.len() != 64 || !asset.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(AppError::sidecar(format!(
                "The bundled yggstack manifest is missing a valid SHA-256 digest for {target}."
            )));
        }
    }
    Ok(manifest)
}

pub fn asset_for(target_triple: &str) -> Result<&'static Asset, AppError> {
    manifest().assets.get(target_triple).ok_or_else(|| {
        AppError::sidecar(format!(
            "No bundled yggstack asset is pinned for {target_triple}."
        ))
    })
}

pub fn target_triple() -> &'static str {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64"),
    )))]
    {
        "unsupported"
    }
}

pub fn binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "yggstack.exe"
    } else {
        "yggstack"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_four_desktop_assets_with_digests() {
        let manifest = manifest();
        assert_eq!(manifest.version, "1.0.7");
        assert_eq!(manifest.assets.len(), 4);
        for target in [
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "aarch64-apple-darwin",
            "x86_64-pc-windows-msvc",
        ] {
            let asset = asset_for(target).expect("pinned target");
            assert_eq!(asset.sha256.len(), 64);
        }
        assert!(asset_for("x86_64-apple-darwin").is_err());
    }

    #[test]
    fn rejects_a_manifest_without_a_digest() {
        let json =
            r#"{"version":"1","source":"s","release":"r","assets":{"x":{"file":"f","sha256":""}}}"#;
        let error = parse_manifest(json).expect_err("missing digest");
        assert!(error.message.contains("SHA-256"));
    }

    #[test]
    fn rejects_an_unknown_target() {
        assert!(asset_for("unsupported").is_err());
    }
}
