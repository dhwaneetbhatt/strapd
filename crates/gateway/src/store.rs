use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime},
};

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use strapd_core::sanitize::Vault;

const MAGIC: &[u8; 4] = b"SGV\x01";
const HEADER: usize = 20;
const FRAME: usize = 4 + 32;
const NONCE: usize = 24;
const TAG: usize = 16;
const MAX_RECORD: usize = 64 * 1024 * 1024;
pub const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub type Error = &'static str;
pub type Log = Arc<Mutex<EncryptedLog>>;

pub struct Store {
    directory: PathBuf,
    cipher: XChaCha20Poly1305,
    frame_key: [u8; 32],
}

impl Store {
    pub fn new(directory: PathBuf, key: &[u8; 32]) -> Result<Self, Error> {
        private_directory(&directory)?;
        Ok(Self {
            directory,
            cipher: XChaCha20Poly1305::new(key.into()),
            frame_key: blake3::derive_key("strapd-gateway vault frame v1", key),
        })
    }

    pub fn prune(&self) -> Result<usize, Error> {
        prune(&self.directory)
    }

    pub fn load(&self, id: &str) -> Result<(Vault, Log), Error> {
        let name = session_name(id);
        let path = self.directory.join(&name);
        let mut file = match private_file_options().open(&path) {
            Ok(file) => lock_file(file, &path, false)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                create_vault(&path, &self.directory)?
            }
            Err(_) => return Err("session file unavailable"),
        };
        let mut header = [0; HEADER];
        file.read_exact(&mut header)
            .map_err(|_| "invalid vault header")?;
        if &header[..4] != MAGIC {
            return Err("invalid vault header");
        }
        let mut log = EncryptedLog {
            file,
            cipher: self.cipher.clone(),
            frame_key: self.frame_key,
            header,
            name,
            sequence: 0,
        };
        let mut vault = Vault::default();
        log.load(&mut vault)?;
        log.touch()?;
        Ok((vault, Arc::new(Mutex::new(log))))
    }
}

pub struct EncryptedLog {
    file: File,
    cipher: XChaCha20Poly1305,
    frame_key: [u8; 32],
    header: [u8; HEADER],
    name: String,
    sequence: u64,
}

impl Drop for EncryptedLog {
    fn drop(&mut self) {
        // A child can briefly inherit the descriptor during fork before exec closes it.
        let _ = self.file.unlock();
    }
}

impl EncryptedLog {
    fn aad(&self, length: u32) -> Vec<u8> {
        [
            self.header.as_slice(),
            self.name.as_bytes(),
            &self.sequence.to_le_bytes(),
            &length.to_le_bytes(),
        ]
        .concat()
    }

    fn load(&mut self, vault: &mut Vault) -> Result<(), Error> {
        let size = self
            .file
            .metadata()
            .map_err(|_| "vault metadata unavailable")?
            .len();
        let mut offset = HEADER as u64;
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(|_| "vault seek failed")?;
        while size - offset >= FRAME as u64 {
            let mut frame = [0; FRAME];
            self.file
                .read_exact(&mut frame)
                .map_err(|_| "vault read failed")?;
            let length = u32::from_le_bytes(frame[..4].try_into().expect("frame length"));
            let tag = blake3::Hash::from_bytes(frame[4..].try_into().expect("frame tag"));
            if tag != self.frame_tag(length) {
                return Err("vault frame authentication failed");
            }
            let bytes = length as usize;
            if !(NONCE + TAG + 4..=MAX_RECORD).contains(&bytes) {
                return Err("invalid vault record size");
            }
            if size - offset - (FRAME as u64) < u64::from(length) {
                break;
            }
            let mut record = vec![0; bytes];
            self.file
                .read_exact(&mut record)
                .map_err(|_| "vault read failed")?;
            let (nonce, ciphertext) = record.split_at(NONCE);
            let plaintext = self
                .cipher
                .decrypt(
                    XNonce::from_slice(nonce),
                    Payload {
                        msg: ciphertext,
                        aad: &self.aad(length),
                    },
                )
                .map_err(|_| "vault record authentication failed")?;
            vault
                .apply_delta(&plaintext)
                .map_err(|_| "invalid vault record contents")?;
            self.sequence += 1;
            offset += FRAME as u64 + u64::from(length);
        }
        if offset < size {
            self.file
                .set_len(offset)
                .map_err(|_| "vault tail recovery failed")?;
        }
        self.file
            .seek(SeekFrom::End(0))
            .map_err(|_| "vault seek failed")?;
        Ok(())
    }

    fn frame_tag(&self, length: u32) -> blake3::Hash {
        blake3::keyed_hash(&self.frame_key, &self.aad(length))
    }

    pub fn touch(&self) -> Result<(), Error> {
        self.file
            .set_modified(SystemTime::now())
            .map_err(|_| "vault activity update failed")
    }

    fn append(&mut self, plaintext: &[u8]) -> Result<(), Error> {
        let size = plaintext
            .len()
            .checked_add(NONCE + TAG)
            .filter(|&size| size <= MAX_RECORD)
            .ok_or("vault record too large")? as u32;
        let mut nonce = [0; NONCE];
        getrandom::fill(&mut nonce).map_err(|_| "entropy unavailable")?;
        let ciphertext = self
            .cipher
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &self.aad(size),
                },
            )
            .map_err(|_| "vault record encryption failed")?;
        let tag = self.frame_tag(size);
        self.file
            .write_all(&size.to_le_bytes())
            .and_then(|()| self.file.write_all(tag.as_bytes()))
            .and_then(|()| self.file.write_all(&nonce))
            .and_then(|()| self.file.write_all(&ciphertext))
            .map_err(|_| "vault write failed")?;
        self.sequence += 1;
        Ok(())
    }
}

type WriteJob = (Log, Vec<u8>);

pub struct Writer {
    queue: Option<mpsc::SyncSender<WriteJob>>,
    worker: Option<thread::JoinHandle<()>>,
    failed: Arc<AtomicBool>,
}

impl Writer {
    pub fn new() -> Result<Self, Error> {
        let (send, receive) = mpsc::sync_channel::<WriteJob>(64);
        let failed = Arc::new(AtomicBool::new(false));
        let state = failed.clone();
        let worker = thread::Builder::new()
            .name("gateway-vault".into())
            .spawn(move || {
                let mut opened = Vec::<std::sync::Weak<Mutex<EncryptedLog>>>::new();
                for (log, mut record) in receive {
                    if !opened
                        .iter()
                        .any(|prior| prior.ptr_eq(&Arc::downgrade(&log)))
                    {
                        opened.push(Arc::downgrade(&log));
                    }
                    let result = log
                        .lock()
                        .map_err(|_| "vault lock failed")
                        .and_then(|mut log| log.append(&record));
                    record.fill(0);
                    if result.is_err() {
                        state.store(true, Ordering::Release);
                        eprintln!("strapd-gateway: session vault write failed");
                        break;
                    }
                }
                for log in opened.into_iter().filter_map(|log| log.upgrade()) {
                    if log.lock().map_or(true, |log| log.file.sync_all().is_err()) {
                        state.store(true, Ordering::Release);
                        eprintln!("strapd-gateway: session vault flush failed");
                    }
                }
            })
            .map_err(|_| "vault writer unavailable")?;
        Ok(Self {
            queue: Some(send),
            worker: Some(worker),
            failed,
        })
    }

    pub fn check(&self) -> Result<(), Error> {
        if self.failed.load(Ordering::Acquire) {
            return Err("vault writer unavailable");
        }
        Ok(())
    }

    pub fn append(&self, log: Log, delta: Vec<u8>) -> Result<(), Error> {
        self.check()?;
        self.queue
            .as_ref()
            .ok_or("vault writer unavailable")?
            .try_send((log, delta))
            .map_err(|_| "vault writer unavailable")
    }

    pub fn finish(&mut self) -> Result<(), Error> {
        self.queue.take();
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| "vault writer failed")?;
        }
        self.check()
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

pub fn directory() -> Result<PathBuf, Error> {
    if cfg!(target_os = "linux")
        && let Some(state) = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    {
        return Ok(state.join("strapd-gateway/sessions"));
    }
    default_directory()
}

fn default_directory() -> Result<PathBuf, Error> {
    let home = std::env::home_dir().ok_or("user home directory unavailable")?;
    let state = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else {
        ".local/state"
    };
    Ok(home.join(state).join("strapd-gateway/sessions"))
}

pub fn install_key() -> Result<[u8; 32], Error> {
    // Keep one lock for the keystore entry even if vaults use a custom state directory.
    let directory = default_directory()?;
    private_directory(&directory)?;
    let _lock = install_lock(&directory)?;
    let entry =
        keyring::Entry::new("strapd-gateway", "install-key").map_err(|_| "keystore unavailable")?;
    match entry.get_secret() {
        Ok(mut bytes) => {
            let key = bytes
                .as_slice()
                .try_into()
                .map_err(|_| "invalid install key");
            bytes.fill(0);
            key
        }
        Err(keyring::Error::NoEntry) => {
            let mut key = [0; 32];
            getrandom::fill(&mut key).map_err(|_| "entropy unavailable")?;
            entry.set_secret(&key).map_err(|_| "keystore unavailable")?;
            Ok(key)
        }
        Err(_) => Err("keystore unavailable"),
    }
}

fn session_name(id: &str) -> String {
    format!("{}.vault", blake3::hash(id.as_bytes()).to_hex())
}

fn private_directory(path: &Path) -> Result<(), Error> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|_| "session directory unavailable")?;
    let metadata = fs::symlink_metadata(path).map_err(|_| "session directory unavailable")?;
    // SAFETY: geteuid has no arguments or memory preconditions.
    let owner = unsafe { libc::geteuid() };
    if !metadata.is_dir() || metadata.uid() != owner || metadata.mode() & 0o777 != 0o700 {
        return Err("session directory must be private");
    }
    Ok(())
}

pub(super) fn install_lock(directory: &Path) -> Result<File, Error> {
    let path = directory.join("install.lock");
    let file = private_file_options()
        .create(true)
        .open(&path)
        .map_err(|_| "session file unavailable")?;
    lock_file(file, &path, true)
}

fn private_file_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    options
}

fn locked_vault(path: &Path) -> Result<File, Error> {
    let file = private_file_options()
        .open(path)
        .map_err(|_| "session file unavailable")?;
    lock_file(file, path, false)
}

fn create_vault(path: &Path, directory: &Path) -> Result<File, Error> {
    let mut staged = tempfile::Builder::new()
        .prefix(".vault-")
        .tempfile_in(directory)
        .map_err(|_| "session file unavailable")?;
    let mut header = [0; HEADER];
    header[..4].copy_from_slice(MAGIC);
    getrandom::fill(&mut header[4..]).map_err(|_| "entropy unavailable")?;
    staged
        .write_all(&header)
        .and_then(|()| staged.as_file().sync_data())
        .map_err(|_| "vault header write failed")?;
    staged
        .as_file()
        .lock()
        .map_err(|_| "session lock unavailable")?;
    match staged.persist_noclobber(path) {
        Ok(mut file) => {
            file.rewind().map_err(|_| "vault seek failed")?;
            lock_file(file, path, false)
        }
        Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => locked_vault(path),
        Err(_) => Err("session file unavailable"),
    }
}

fn lock_file(file: File, path: &Path, wait: bool) -> Result<File, Error> {
    if wait {
        file.lock().map_err(|_| "session lock unavailable")?;
    } else {
        file.try_lock().map_err(|_| "session is in use")?;
    }
    let metadata = file.metadata().map_err(|_| "session file unavailable")?;
    let at_path = fs::symlink_metadata(path).map_err(|_| "session file unavailable")?;
    // SAFETY: geteuid has no arguments or memory preconditions.
    let owner = unsafe { libc::geteuid() };
    if !metadata.is_file()
        || metadata.uid() != owner
        || metadata.mode() & 0o777 != 0o600
        || metadata.ino() != at_path.ino()
        || metadata.dev() != at_path.dev()
        || metadata.nlink() != 1
    {
        return Err("session file must be private");
    }
    Ok(file)
}

pub fn prune(directory: &Path) -> Result<usize, Error> {
    private_directory(directory)?;
    let mut deleted = 0;
    for entry in fs::read_dir(directory).map_err(|_| "session directory unavailable")? {
        let path = entry.map_err(|_| "session directory unavailable")?.path();
        if path.extension().is_none_or(|ext| ext != "vault") {
            continue;
        }
        let Ok(file) = locked_vault(&path) else {
            continue;
        };
        let modified = file
            .metadata()
            .and_then(|metadata| metadata.modified())
            .and_then(|time| time.elapsed().map_err(io::Error::other));
        if modified.is_ok_and(|age| age >= RETENTION) {
            fs::remove_file(path).map_err(|_| "session removal failed")?;
            deleted += 1;
        }
    }
    Ok(deleted)
}

pub fn remove(directory: &Path, id: &str) -> Result<(), Error> {
    private_directory(directory)?;
    let path = directory.join(session_name(id));
    let _lock = locked_vault(&path)?;
    fs::remove_file(path).map_err(|_| "session removal failed")
}

#[cfg(test)]
#[path = "tests/persistence.rs"]
mod tests;
