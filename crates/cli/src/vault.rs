//! Vault file handling: permission check on load, atomic 0600 save on write.

use std::{
    fs::{self, File, OpenOptions},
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
        Err(error) => return Err(read_error(error)),
    };
    let metadata = file.metadata().map_err(read_error)?;
    check_permissions(path, &metadata)?;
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
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options
        .open(path)
        .map_err(|error| format!("Failed to write vault file {}: {error}", path.display()))?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(format!(
            "Failed to write vault file {}: {error}",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn check_permissions(path: &Path, metadata: &fs::Metadata) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(format!(
            "Vault file is accessible by other users; run chmod 600 {}",
            path.display()
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_permissions(_: &Path, _: &fs::Metadata) -> Result<(), String> {
    Ok(())
}
