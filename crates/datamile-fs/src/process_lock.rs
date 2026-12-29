use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread;

/// A guard that stops the process when a panic unwinds through it.
pub struct LockGuard<G> {
    inner: G,
    name: &'static str,
}

impl<G: Deref> Deref for LockGuard<G> {
    type Target = G::Target;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<G: DerefMut> DerefMut for LockGuard<G> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl<G> Drop for LockGuard<G> {
    fn drop(&mut self) {
        if thread::panicking() {
            fatal_lock(self.name);
        }
    }
}

/// Locks one mutex and names it for a fatal lock report.
#[must_use]
pub fn lock_mutex<'a, T>(
    mutex: &'a Mutex<T>,
    name: &'static str,
) -> LockGuard<MutexGuard<'a, T>> {
    match mutex.lock() {
        Ok(inner) => LockGuard { inner, name },
        Err(_) => fatal_lock(name),
    }
}

/// Takes one read lock and names it for a fatal lock report.
#[must_use]
pub fn lock_read<'a, T>(
    lock: &'a RwLock<T>,
    name: &'static str,
) -> LockGuard<RwLockReadGuard<'a, T>> {
    match lock.read() {
        Ok(inner) => LockGuard { inner, name },
        Err(_) => fatal_lock(name),
    }
}

/// Takes one write lock and names it for a fatal lock report.
#[must_use]
pub fn lock_write<'a, T>(
    lock: &'a RwLock<T>,
    name: &'static str,
) -> LockGuard<RwLockWriteGuard<'a, T>> {
    match lock.write() {
        Ok(inner) => LockGuard { inner, name },
        Err(_) => fatal_lock(name),
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "the shared lock guard stops the process when a panic occurs under a lock"
)]
fn fatal_lock(name: &str) -> ! {
    eprintln!("Fatal lock error: the {name} lock is poisoned");

    std::process::exit(1);
}
