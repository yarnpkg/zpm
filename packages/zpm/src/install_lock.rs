//! The lock that keeps the installs of a project from running at the same
//! time: concurrent Yarn commands (think of tasks running in parallel, each
//! of them calling `yarn run`) would otherwise all find the project needing
//! an install and write the same files at the same time.
//!
//! Whoever holds the lock may run scripts that call Yarn on the same project
//! (builds calling `yarn run`, ...) and wait for them: those processes must
//! not wait for the lock in turn, or neither would ever finish. The holder
//! thus lists the lock in the environment of the scripts it spawns (see
//! `ScriptEnvironment::new`), and the processes finding it there consider it
//! theirs as well.

use std::sync::Mutex;

use zpm_utils::{Path, ToFileString};

use crate::error::Error;

/// Lists (one per line) the install locks held by the processes that
/// spawned the current one.
pub const INSTALL_LOCK_ENV_NAME: &str = "YARN_INSTALL_LOCK_HOLDER";

/// The install locks this process holds.
static HELD_LOCKS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn inherited_locks() -> Vec<String> {
    std::env::var(INSTALL_LOCK_ENV_NAME)
        .map(|value| value.lines().filter(|line| !line.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// The value to give to `INSTALL_LOCK_ENV_NAME` in the environment of the
/// processes this one spawns; `None` when it doesn't hold any lock (they
/// then inherit what this process inherited, if anything).
pub fn env_value() -> Option<String> {
    let held
        = HELD_LOCKS.lock().unwrap();

    if held.is_empty() {
        return None;
    }

    let mut locks
        = inherited_locks();

    for lock in held.iter() {
        if !locks.contains(lock) {
            locks.push(lock.clone());
        }
    }

    Some(locks.join("\n"))
}

/// Holds the install lock of a project until dropped. Taking a lock this
/// process (or one of its parents) already holds is a no-op.
pub struct InstallLock {
    held: Option<(String, std::fs::File)>,
}

impl InstallLock {
    /// Takes the lock, waiting for as long as another process holds it.
    /// Returns whether it had to wait (in which case the project probably
    /// got installed in the meantime).
    pub async fn acquire(lock_path: Path) -> Result<(InstallLock, bool), Error> {
        let key
            = lock_path.to_file_string();

        if HELD_LOCKS.lock().unwrap().contains(&key) {
            return Ok((InstallLock {held: None}, false));
        }

        // The environment may outlive the lock it lists (a daemon started
        // from a build script keeps it for as long as it runs), so it's only
        // trusted while the lock is actually held by someone
        let is_inherited
            = inherited_locks().contains(&key);

        lock_path.fs_create_parent()?;

        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock_path.to_path_buf())?;

        let waited = match file.try_lock() {
            Ok(()) => false,

            Err(std::fs::TryLockError::WouldBlock) if is_inherited => {
                return Ok((InstallLock {held: None}, false));
            },

            Err(std::fs::TryLockError::WouldBlock) => true,

            Err(std::fs::TryLockError::Error(error)) => {
                return Err(error.into());
            },
        };

        let file = if waited {
            tokio::task::spawn_blocking(move || -> Result<std::fs::File, Error> {
                file.lock()?;
                Ok(file)
            }).await.unwrap()?
        } else {
            file
        };

        HELD_LOCKS.lock().unwrap().push(key.clone());

        Ok((InstallLock {held: Some((key, file))}, waited))
    }
}

impl Drop for InstallLock {
    fn drop(&mut self) {
        if let Some((key, _file)) = self.held.take() {
            HELD_LOCKS.lock().unwrap().retain(|held| held != &key);
            // The file is closed (and the lock released) right after
        }
    }
}
