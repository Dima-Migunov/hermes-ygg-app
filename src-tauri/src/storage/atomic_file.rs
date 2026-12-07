use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::hexutil;

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

/// Creates the application data directory with owner-only permissions.
pub fn prepare_private_dir(path: &Path) -> io::Result<()> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the data directory is a symbolic link",
            ));
        }
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the data path is not a directory",
            ));
        }
    }
    fs::create_dir_all(path)?;
    restrict_dir(path)
}

/// Writes a file atomically: a temporary sibling is flushed, synced, and
/// renamed over the destination, so a crash never leaves a partial document.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path has no parent"))?;
    fs::create_dir_all(parent)?;
    let suffix = hexutil::encode(&rand::random::<[u8; 8]>());
    let temporary = parent.join(format!(".{}.{suffix}.tmp", file_name(path)));

    let result = (|| -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        restrict_file(&temporary)?;
        drop(file);
        fs::rename(&temporary, path)?;
        sync_dir(parent);
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Reads a private file, refusing symlinks and group/world-readable modes.
pub fn read_private(path: &Path) -> io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the file is a symbolic link",
        ));
    }
    #[cfg(unix)]
    {
        if metadata.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the file must not grant group or other permissions",
            ));
        }
    }
    fs::read(path)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned())
}

#[cfg(unix)]
fn restrict_file(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict_file(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn restrict_dir(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn restrict_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn sync_dir(path: &Path) {
    if let Ok(handle) = OpenOptions::new().read(true).open(path) {
        let _ = handle.sync_all();
    }
}

pub fn sibling(path: &Path, name: &str) -> PathBuf {
    path.parent()
        .map(|parent| parent.join(name))
        .unwrap_or_else(|| PathBuf::from(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_replaces_a_private_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.json");
        write_private(&path, b"{\"one\":1}").expect("first write");
        assert_eq!(fs::read(&path).expect("read"), b"{\"one\":1}");
        write_private(&path, b"{\"two\":2}").expect("replace");
        assert_eq!(fs::read(&path).expect("read"), b"{\"two\":2}");
        assert_eq!(read_private(&path).expect("private read"), b"{\"two\":2}");
    }

    #[cfg(unix)]
    #[test]
    fn enforces_owner_only_permissions() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("ygg.key");
        write_private(&path, b"secret").expect("write");
        let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("chmod");
        assert!(
            read_private(&path).is_err(),
            "group-readable key must be refused"
        );
    }

    #[cfg(unix)]
    #[test]
    fn creates_owner_only_directories() {
        let dir = tempfile::tempdir().expect("temp dir");
        let nested = dir.path().join("state");
        prepare_private_dir(&nested).expect("prepare");
        let mode = fs::metadata(&nested)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_symlinked_key() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().expect("temp dir");
        let real = dir.path().join("real.key");
        write_private(&real, b"secret").expect("write");
        let link = dir.path().join("ygg.key");
        symlink(&real, &link).expect("symlink");
        assert!(
            read_private(&link).is_err(),
            "symlinked key must be refused"
        );
    }
}
