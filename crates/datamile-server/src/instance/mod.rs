use std::fs::{File, OpenOptions, Permissions, TryLockError};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use thiserror::Error;

#[cfg(test)]
mod tests;

/// The daemon's version, compared by a CLI before it delegates anything.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

const STATE_DIR_MODE: u32 = 0o700;
const LOCK_FILE_MODE: u32 = 0o600;

#[derive(Debug, Error)]
pub enum InstanceError {
    #[error("another datamile holds the instance lock ({path}): {holder}")]
    Busy { path: PathBuf, holder: String },

    #[error("cannot use the instance lock {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("cannot read the instance lock pid at {path}: {message}")]
    Pid { path: PathBuf, message: String },
}

/// The lock path comes from `$HOME` only: `XDG_STATE_HOME` is ignored on
/// purpose, so cron, systemd, SSH and a desktop session all see one lock.
#[must_use]
pub fn lock_path() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".local/state/datamile/instance.lock"))
}

/// Exclusive, kernel-held lock for the whole life of the holder.
#[derive(Debug)]
pub struct InstanceLock {
    file: File,
}

impl InstanceLock {
    /// Takes the lock or reports who holds it. Liveness is the lock itself; the
    /// pid in the file is only there for the error message.
    pub fn acquire() -> Result<Self, InstanceError> {
        let path = lock_path().ok_or_else(|| InstanceError::Io {
            path: PathBuf::from("~/.local/state/datamile/instance.lock"),
            source: std::io::Error::other("$HOME is not set"),
        })?;

        Self::acquire_at(&path)
    }

    /// Same lock, at an explicit path, so tests never touch `$HOME`.
    pub(crate) fn acquire_at(path: &Path) -> Result<Self, InstanceError> {
        create_dir(path)?;

        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(LOCK_FILE_MODE)
            .open(path)
            .map_err(|source| InstanceError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        std::fs::set_permissions(path, Permissions::from_mode(LOCK_FILE_MODE)).map_err(
            |source| InstanceError::Io {
                path: path.to_path_buf(),
                source,
            },
        )?;

        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(InstanceError::Busy {
                    holder: holder_description(path),
                    path: path.to_path_buf(),
                });
            }
            Err(TryLockError::Error(source)) => {
                return Err(InstanceError::Io {
                    path: path.to_path_buf(),
                    source,
                });
            }
        }

        let mut lock = Self { file };
        lock.write_pid().map_err(|source| InstanceError::Io {
            path: path.to_path_buf(),
            source,
        })?;

        Ok(lock)
    }

    /// Whether a daemon is live, without keeping the lock.
    pub fn holder() -> Result<Option<u32>, InstanceError> {
        let Some(path) = lock_path() else {
            return Ok(None);
        };
        Self::holder_at(&path)
    }

    pub(crate) fn holder_at(path: &Path) -> Result<Option<u32>, InstanceError> {
        match Self::acquire_at(path) {
            Ok(_lock) => Ok(None),
            Err(InstanceError::Busy { .. }) => {
                read_pid(path)
                    .map(Some)
                    .map_err(|error| InstanceError::Pid {
                        path: path.to_path_buf(),
                        message: error.to_string(),
                    })
            }
            Err(e) => Err(e),
        }
    }

    fn write_pid(&mut self) -> std::io::Result<()> {
        let pid = std::process::id();
        self.file.set_len(0)?;
        self.file.write_all(pid.to_string().as_bytes())?;
        self.file.flush()
    }
}

fn create_dir(lock: &Path) -> Result<(), InstanceError> {
    let Some(dir) = lock.parent() else {
        return Ok(());
    };

    create_state_dir(dir).map_err(|source| InstanceError::Io {
        path: dir.to_path_buf(),
        source,
    })
}

/// Makes sure the daemon state directory exists with mode `0700`.
pub(crate) fn create_state_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    builder.mode(STATE_DIR_MODE);
    builder.create(dir)?;
    std::fs::set_permissions(dir, Permissions::from_mode(STATE_DIR_MODE))
}

enum PidError {
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
    },
}

impl std::fmt::Display for PidError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(
                    formatter,
                    "cannot read pid file {}: {source}",
                    path.display()
                )
            }
            Self::Parse { path } => {
                write!(
                    formatter,
                    "pid file {} does not hold a process id",
                    path.display()
                )
            }
        }
    }
}

fn read_pid(path: &Path) -> Result<u32, PidError> {
    let mut content = String::new();
    File::open(path)
        .and_then(|mut file| file.read_to_string(&mut content))
        .map_err(|source| PidError::Read {
            path: path.to_path_buf(),
            source,
        })?;

    content.trim().parse().map_err(|_| PidError::Parse {
        path: path.to_path_buf(),
    })
}

fn holder_description(path: &Path) -> String {
    match read_pid(path) {
        Ok(pid) => format!("pid {pid}"),
        Err(error) => error.to_string(),
    }
}
