//! The parallel shape for a pass that runs Lua VMs on several threads.
//!
//! A pass builds a pool, runs one closure on each thread of it, and collects
//! what every thread produced. The closure owns its VM: it opens one on its own
//! stack when it takes its first item, so a thread that claims no item opens
//! nothing.
//!
//! A worker count is checked against this machine where it enters, so a count
//! this machine cannot run is an error instead of a quiet reduction. This module
//! only drops threads that would have no work.

use anyhow::{Context, Result};

use crate::config::available_threads;

/// The number of threads a pass uses for `items` items.
///
/// `workers` is `None` for the available parallelism, and a count a caller has
/// already checked with [`crate::config::validate_jobs`]. A thread with no item
/// would open a VM and evaluate nothing, so the count never exceeds the work
/// and never drops below one.
#[must_use]
pub fn thread_count(workers: Option<usize>, items: usize) -> usize {
    workers.unwrap_or_else(available_threads).min(items.max(1))
}

/// Runs `worker` once on every thread of a new pool and returns every result.
///
/// Each pass owns its pool, so the threads and the VMs they opened go away
/// together when the pass ends. Results come back in thread order, which says
/// nothing about the order the work finished in. A caller that needs work order
/// must carry that order in what its worker returns.
pub fn run_on_each_thread<T, F>(threads: usize, worker: F) -> Result<Vec<T>>
where
    T: Send,
    F: Fn() -> T + Sync,
{
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .context("failed to build the worker pool")?;

    Ok(pool.broadcast(|_| worker()))
}

#[cfg(test)]
mod tests;
