//! Vault file handling: permission checks on load and private atomic saves.

#[cfg(windows)]
mod windows;

use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

/// Read vault state, refusing files other users can read or write.
pub fn load(path: &Path) -> Result<Vec<u8>, String> {
    read(path)?.ok_or_else(|| format!("Vault file not found: {}", path.display()))
}

/// Read vault state, treating a missing file as an empty vault.
pub fn load_or_empty(path: &Path) -> Result<Vec<u8>, String> {
    Ok(read(path)?.unwrap_or_default())
}

fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let read_error = |error| format!("Failed to read vault file {}: {error}", path.display());
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(None);
        }
        #[cfg(windows)]
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            return Err(format!("{} ({error})", owner_only_error(path)));
        }
        Err(error) => return Err(read_error(error)),
    };
    check_permissions(path, &file)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(read_error)?;
    Ok(Some(bytes))
}

/// Save through a same-directory temporary file and rename, so readers see
/// either the old or the new state. Callers save before writing any tokens.
pub fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let name = path
        .file_name()
        .ok_or_else(|| format!("Invalid vault file path: {}", path.display()))?;
    let mut temporary = PathBuf::from(directory);
    temporary.push(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));

    write_temporary(&temporary, bytes)?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "Failed to write vault file {}: {error}",
            path.display()
        ));
    }
    Ok(())
}

fn write_temporary(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let write_error = |error| format!("Failed to write vault file {}: {error}", path.display());
    let mut file = create_private(path).map_err(write_error)?;
    // Verify before writing, since a filesystem may not honor the requested permissions.
    let result = check_permissions(path, &file).and_then(|()| {
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(write_error)
    });
    if result.is_err() {
        drop(file);
        let _ = fs::remove_file(path);
    }
    result
}

#[cfg(unix)]
fn create_private(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(windows)]
use windows::create_private;

#[cfg(not(any(unix, windows)))]
fn create_private(_: &Path) -> std::io::Result<File> {
    Err(std::io::Error::new(
        ErrorKind::Unsupported,
        "Private vault files are not supported on this platform",
    ))
}

#[cfg(unix)]
fn check_permissions(path: &Path, file: &File) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = file
        .metadata()
        .map_err(|error| format!("Failed to read vault file {}: {error}", path.display()))?;
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "Vault file is accessible by other users; run chmod 600 {}",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn check_permissions(path: &Path, file: &File) -> Result<(), String> {
    match windows::is_owner_only(file) {
        Ok(true) => Ok(()),
        Ok(false) => Err(owner_only_error(path)),
        Err(error) => Err(format!("{} ({error})", owner_only_error(path))),
    }
}

#[cfg(windows)]
fn owner_only_error(path: &Path) -> String {
    format!(
        "Vault file is not owner-only: {}; use a vault on a filesystem with an owner-only ACL",
        path.display()
    )
}

#[cfg(not(any(unix, windows)))]
fn check_permissions(_: &Path, _: &File) -> Result<(), String> {
    Err("Private vault files are not supported on this platform".to_string())
}
