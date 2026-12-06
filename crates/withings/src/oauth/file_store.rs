use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use super::state::random_token;
use super::{StoreLock, TokenSet, TokenStore};
use crate::{Error, Result};

#[cfg(unix)]
const FILE_MODE: u32 = 0o600;
#[cfg(unix)]
const DIR_MODE: u32 = 0o700;

/// A [`TokenStore`] that keeps the tokens in a JSON file (the shape documented
/// on [`TokenSet`]).
///
/// - **Atomic saves:** the tokens are written to a temporary file in the same
///   directory, flushed to disk, then renamed over the token file, so a crash
///   never leaves a half-written file.
/// - **Permissions (Unix):** the token file is created with mode `0600`, and
///   missing parent directories with mode `0700`; existing directories are not
///   changed. On other platforms the file inherits the directory's
///   permissions, so put it in a directory only the user can read.
/// - **Cross-process locking:** [`lock`](TokenStore::lock) takes an exclusive
///   advisory lock on a sidecar file, `<path>.lock` (the token file itself is
///   replaced on every save, so it cannot carry the lock). Processes that
///   share the token file through `FileTokenStore` therefore refresh one at a
///   time. Advisory locks are unreliable on some network file systems (NFS,
///   SMB): keep the file on a local disk.
///
/// Use one file per Withings application and user.
///
/// # Errors
///
/// `load`, `save` and `lock` return [`Error::TokenStore`] naming the file
/// and what to do when it cannot be read, parsed, written or locked. A
/// missing token file loads as `None`.
///
/// # Panics
///
/// The file is read and written on Tokio's blocking thread pool, so polling
/// [`load`](TokenStore::load), [`save`](TokenStore::save) or
/// [`lock`](TokenStore::lock) outside a Tokio 1.x runtime panics.
#[derive(Clone)]
pub struct FileTokenStore {
    path: PathBuf,
}

impl FileTokenStore {
    /// A store backed by the file at `path`, which need not exist yet.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The token file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock_path(&self) -> PathBuf {
        with_suffix(&self.path, ".lock")
    }
}

impl fmt::Debug for FileTokenStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileTokenStore")
            .field("path", &self.path)
            .finish()
    }
}

impl TokenStore for FileTokenStore {
    async fn load(&self) -> Result<Option<TokenSet>> {
        let path = self.path.clone();
        blocking(move || load(&path)).await
    }

    async fn save(&self, tokens: &TokenSet) -> Result<()> {
        let path = self.path.clone();
        let tokens = tokens.clone();
        blocking(move || save(&path, &tokens)).await
    }

    async fn lock(&self) -> Result<StoreLock> {
        let lock_path = self.lock_path();
        // `File::lock` blocks the thread until the lock is free. If the caller
        // stops waiting, the task still finishes and drops the file, which
        // releases the lock.
        let file = blocking(move || lock(&lock_path)).await?;
        Ok(StoreLock::new(LockedFile(file)))
    }
}

/// Holds an exclusive lock on the sidecar file until dropped.
struct LockedFile(File);

impl Drop for LockedFile {
    fn drop(&mut self) {
        // Closing the file releases the lock as well; unlocking first makes
        // the release independent of when the descriptor is closed.
        let _ = self.0.unlock();
    }
}

async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    match tokio::task::spawn_blocking(job).await {
        Ok(result) => result,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => Err(Error::token_store(format!(
            "the token file task was cancelled ({e}); the runtime is shutting down, retry in a \
             running program"
        ))),
    }
}

fn load(path: &Path) -> Result<Option<TokenSet>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(Error::token_store(format!(
                "could not read the token file {} ({e}); check that it is readable by this user",
                path.display()
            )));
        }
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|e| {
        // Report only the position: serde's message can quote file content,
        // and this file holds secrets.
        Error::token_store(format!(
            "the token file {} is corrupt ({:?} error at line {}, column {}); delete it and \
             log in again",
            path.display(),
            e.classify(),
            e.line(),
            e.column()
        ))
    })
}

fn save(path: &Path, tokens: &TokenSet) -> Result<()> {
    let failed = |what: &str, e: io::Error| {
        Error::token_store(format!(
            "could not {what} for the token file {} ({e}); check that the directory exists \
             or can be created, is writable by this user, and that the disk is not full",
            path.display()
        ))
    };
    let dir = parent_dir(path);
    create_dir(dir).map_err(|e| failed("create the directory", e))?;
    let json = serde_json::to_vec(tokens).expect("a TokenSet always serializes to JSON");
    let temp = with_suffix(path, &format!(".tmp-{}", random_token()?));
    let written = write_synced(&temp, &json).and_then(|()| fs::rename(&temp, path));
    if let Err(e) = written {
        let _ = fs::remove_file(&temp);
        return Err(failed("write a new version", e));
    }
    sync_dir(dir).map_err(|e| failed("flush the directory", e))
}

fn lock(lock_path: &Path) -> Result<File> {
    let failed = |e: io::Error| {
        Error::token_store(format!(
            "could not lock {} ({e}); check that its directory is writable by this user",
            lock_path.display()
        ))
    };
    create_dir(parent_dir(lock_path)).map_err(failed)?;
    let file = private_options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)
        .map_err(failed)?;
    file.lock().map_err(failed)?;
    Ok(file)
}

fn write_synced(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = private_options().write(true).create_new(true).open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

/// Options that create files readable only by the owner (on Unix).
fn private_options() -> OpenOptions {
    #[allow(unused_mut)]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, FILE_MODE);
    options
}

fn create_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, DIR_MODE);
    builder.create(dir)
}

/// Makes the rename durable: on Unix a rename is only on disk once the
/// directory itself is synced.
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}
