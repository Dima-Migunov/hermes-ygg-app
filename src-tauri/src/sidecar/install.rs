use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::errors::AppError;
use crate::sidecar::manifest;

pub fn sha256_file(path: &Path) -> Result<String, AppError> {
    let bytes = std::fs::read(path).map_err(|error| {
        AppError::sidecar(format!(
            "The bundled yggstack is unreadable ({}).",
            error.kind()
        ))
    })?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn verify_digest(path: &Path, expected: &str) -> Result<(), AppError> {
    let actual = sha256_file(path)?;
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(AppError::sidecar(
            "The bundled yggstack failed its integrity check. Reinstall the application.",
        ))
    }
}

/// Verifies the executable before every spawn.
pub fn verify_bundled(path: &Path) -> Result<(), AppError> {
    let asset = manifest::asset_for(manifest::target_triple())?;

    #[cfg(all(target_os = "macos", not(debug_assertions)))]
    {
        verify_macos_signature(path)
    }
    #[cfg(not(all(target_os = "macos", not(debug_assertions))))]
    {
        verify_digest(path, &asset.sha256)
    }
}

#[cfg(all(target_os = "macos", not(debug_assertions)))]
fn verify_macos_signature(path: &Path) -> Result<(), AppError> {
    let bundle = path
        .ancestors()
        .find(|ancestor| {
            ancestor
                .extension()
                .is_some_and(|extension| extension == "app")
        })
        .ok_or_else(|| AppError::sidecar("The application bundle could not be located."))?;
    let status = std::process::Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(bundle)
        .status()
        .map_err(|_| AppError::sidecar("The macOS code signature could not be verified."))?;
    if status.success() {
        Ok(())
    } else {
        Err(AppError::sidecar(
            "The bundled yggstack failed its code signature check. Reinstall the application.",
        ))
    }
}

/// Locates the sidecar next to the executable, falling back to the Cargo
/// binaries directory in development builds.
pub fn locate_bundled() -> Result<PathBuf, AppError> {
    let executable = std::env::current_exe()
        .map_err(|_| AppError::sidecar("The application executable could not be located."))?;
    let directory = executable
        .parent()
        .ok_or_else(|| AppError::sidecar("The application directory could not be located."))?;

    let candidates = [
        directory.join(manifest::binary_name()),
        directory.join(format!("yggstack-{}", manifest::target_triple())),
    ];
    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    #[cfg(debug_assertions)]
    {
        let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("binaries")
            .join(format!("yggstack-{}", manifest::target_triple()));
        if dev.is_file() {
            return Ok(dev);
        }
    }

    Err(AppError::sidecar(
        "The bundled yggstack executable is missing. Reinstall the application.",
    ))
}

pub fn locate_and_verify() -> Result<PathBuf, AppError> {
    let path = locate_bundled()?;
    verify_bundled(&path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_matching_digest_and_rejects_a_mismatch() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("yggstack");
        std::fs::write(&path, b"stub").expect("write");
        let digest = sha256_file(&path).expect("digest");

        verify_digest(&path, &digest).expect("matching digest");
        let error = verify_digest(&path, &"0".repeat(64)).expect_err("mismatch");
        assert!(error.message.contains("integrity"));
    }
}
