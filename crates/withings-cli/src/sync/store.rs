//! The sync directory on disk: the run lock, atomic file replacement, and
//! reading what is stored. Ported from `ouraring sync`'s store.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use jiff::civil::Date;

use crate::error::CliError;

/// Held for the whole run so that two syncs never write the same directory.
pub const LOCK_FILE: &str = ".withings-sync.lock";
/// Temporary files are `.<file name>.<pid>.tmp`: hidden, and never matching
/// the `*.jsonl` names that are read as data.
const TEMP_PREFIX: &str = ".";
const TEMP_SUFFIX: &str = ".tmp";
const DATA_SUFFIX: &str = ".jsonl";

/// An output directory locked for this run. The lock is released when this
/// is dropped (or the process ends, however it ends).
#[derive(Debug)]
pub struct OutDir {
    root: PathBuf,
    _lock: File,
}

impl OutDir {
    /// Creates `root` if needed (mode 0700), takes the lock without waiting,
    /// and deletes the temporary files a crashed run left behind in `root`
    /// and in the day-file directories named by `day_dirs`. An existing
    /// directory keeps its mode.
    pub fn open(root: &Path, day_dirs: &[&str]) -> Result<Self, CliError> {
        create_dir(root)?;
        let lock_path = root.join(LOCK_FILE);
        let lock = private_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| io_error("open the lock file", &lock_path, &e))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(CliError::other(format!(
                    "another `withings sync` is writing to {} (it holds {}); let it finish, \
                     or check for a stuck process",
                    root.display(),
                    lock_path.display()
                )));
            }
            Err(TryLockError::Error(e)) => {
                return Err(io_error("lock", &lock_path, &e));
            }
        }
        let out = Self {
            root: root.to_owned(),
            _lock: lock,
        };
        remove_temp_files(root)?;
        for name in day_dirs {
            let dir = out.day_dir(name);
            if dir.is_dir() {
                remove_temp_files(&dir)?;
            }
        }
        Ok(out)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<root>/<name>.jsonl`.
    pub fn data_file(&self, name: &str) -> PathBuf {
        self.root.join(format!("{name}{DATA_SUFFIX}"))
    }

    /// `<root>/<name>/`.
    pub fn day_dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// `<root>/<name>/<day>.jsonl`.
    pub fn day_file(&self, name: &str, day: Date) -> PathBuf {
        self.day_dir(name).join(format!("{day}{DATA_SUFFIX}"))
    }

    /// Creates `<root>/<name>/` (mode 0700) unless it exists.
    pub fn create_day_dir(&self, name: &str) -> Result<(), CliError> {
        create_dir(&self.day_dir(name))
    }
}

fn remove_temp_files(dir: &Path) -> Result<(), CliError> {
    let entries = fs::read_dir(dir).map_err(|e| io_error("read", dir, &e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io_error("read", dir, &e))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(TEMP_PREFIX)
            && name.ends_with(TEMP_SUFFIX)
            && entry.file_type().is_ok_and(|t| t.is_file())
        {
            let path = entry.path();
            fs::remove_file(&path)
                .map_err(|e| io_error("remove the leftover temporary file", &path, &e))?;
        }
    }
    Ok(())
}

/// The file's text, or `None` if it does not exist.
pub fn read_text(path: &Path) -> Result<Option<String>, CliError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error("read", path, &e)),
    }
}

/// Replaces `path` with `bytes` unless it already holds exactly them, so a
/// run against unchanged data rewrites nothing. Returns whether it wrote.
pub fn replace_if_changed(path: &Path, bytes: &[u8]) -> Result<bool, CliError> {
    match fs::read(path) {
        Ok(current) if current == bytes => return Ok(false),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_error("read", path, &e)),
    }
    write_atomically(path, bytes)?;
    Ok(true)
}

/// Replaces `path` with `bytes` so that a reader sees either the old file
/// or the new one, never a part: write a temporary file in the same
/// directory (mode 0600), flush it to disk, rename it over `path`, then
/// flush the directory entry. The replaced file therefore has mode 0600
/// too, whatever the old one had.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), CliError> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("data");
    let temp = dir.join(format!(
        "{TEMP_PREFIX}{name}.{}{TEMP_SUFFIX}",
        std::process::id()
    ));
    let result = write_new(&temp, bytes)
        .and_then(|()| fs::rename(&temp, path))
        .and_then(|()| sync_dir(dir));
    if let Err(e) = result {
        let _ = fs::remove_file(&temp);
        return Err(io_error("write", path, &e));
    }
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = private_options().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) -> io::Result<()> {
    Ok(())
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options
}

/// Creates `dir` and its missing parents with mode 0700; an existing
/// directory is left as it is (its mode included).
fn create_dir(dir: &Path) -> Result<(), CliError> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder
        .create(dir)
        .map_err(|e| io_error("create the directory", dir, &e))
}

pub fn io_error(action: &str, path: &Path, error: &io::Error) -> CliError {
    CliError::other(format!(
        "could not {action} {} ({error}); check that the path is right and writable",
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn atomic_writes_replace_the_file_and_leave_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        write_atomically(&path, b"one\n").unwrap();
        // A reader that opened the old file keeps reading the old file: the
        // new one is renamed over it, not written into it.
        let mut reader = File::open(&path).unwrap();
        write_atomically(&path, b"two\n").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two\n");
        let mut old = String::new();
        io::Read::read_to_string(&mut reader, &mut old).unwrap();
        assert_eq!(old, "one\n");
        assert_eq!(names(dir.path()), ["a.jsonl"]);
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn an_unchanged_file_is_not_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        assert!(
            replace_if_changed(&path, b"").unwrap(),
            "a missing file is written"
        );
        assert_eq!(fs::read(&path).unwrap(), b"");
        let mut reader = File::open(&path).unwrap();
        assert!(!replace_if_changed(&path, b"").unwrap());
        assert!(replace_if_changed(&path, b"x\n").unwrap());
        assert!(!replace_if_changed(&path, b"x\n").unwrap());
        // The first replacement was a rename: the reader still sees the old file.
        let mut old = String::new();
        io::Read::read_to_string(&mut reader, &mut old).unwrap();
        assert_eq!(old, "");
    }

    #[test]
    fn a_second_open_fails_fast_while_the_first_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("out");
        let first = OutDir::open(&root, &[]).unwrap();
        let error = OutDir::open(&root, &[]).unwrap_err();
        assert!(
            error.to_string().contains("another `withings sync`"),
            "{error}"
        );
        drop(first);
        OutDir::open(&root, &[]).unwrap();
    }

    #[test]
    fn open_removes_leftover_temporary_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("sleep")).unwrap();
        for name in [
            ".measurements.jsonl.42.tmp",
            "sleep/.2026-11-01.jsonl.42.tmp",
            "measurements.jsonl",
            "keep.tmp",
            ".hidden",
        ] {
            fs::write(root.join(name), "x").unwrap();
        }
        let _out = OutDir::open(root, &["sleep", "intraday"]).unwrap();
        assert!(!root.join(".measurements.jsonl.42.tmp").exists());
        assert!(!root.join("sleep/.2026-11-01.jsonl.42.tmp").exists());
        for kept in ["measurements.jsonl", "keep.tmp", ".hidden", LOCK_FILE] {
            assert!(root.join(kept).exists(), "{kept}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn new_directories_are_private_and_existing_ones_keep_their_mode() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let fresh = dir.path().join("fresh/out");
        let out = OutDir::open(&fresh, &[]).unwrap();
        out.create_day_dir("sleep").unwrap();
        assert_eq!(mode(&fresh), 0o700);
        assert_eq!(mode(&fresh.join("sleep")), 0o700);
        assert_eq!(mode(&fresh.join(LOCK_FILE)), 0o600);

        let shared = dir.path().join("shared");
        fs::create_dir_all(shared.join("sleep")).unwrap();
        for path in [&shared, &shared.join("sleep")] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o775)).unwrap();
        }
        let out = OutDir::open(&shared, &["sleep"]).unwrap();
        out.create_day_dir("sleep").unwrap();
        assert_eq!(mode(&shared), 0o775);
        assert_eq!(mode(&shared.join("sleep")), 0o775);
    }
}
