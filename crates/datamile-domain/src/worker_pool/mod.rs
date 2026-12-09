//! The parallel shape for a pass that runs Lua VMs on several threads, and the
//! measurement that decides whether a pass is worth a pool at all.
//!
//! A pass builds a pool, runs one closure on each thread of it, and collects
//! what every thread produced. The closure owns its VM: it opens one on its own
//! stack when it takes its first item, so a thread that claims no item opens
//! nothing.
//!
//! A worker count is checked against this machine where it enters, so a count
//! this machine cannot run is an error instead of a quiet reduction. This module
//! only drops threads that would have no work.
//!
//! A pool is not always cheaper than a VM that is already warm: it pays one VM
//! open per thread. [`PoolCost`] measures both sides of that trade on this
//! machine, so the choice does not depend on a count tuned for one collection.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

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

/// What one pool pass costs, measured on this machine.
///
/// Two numbers decide whether a pass is worth a pool at all: what one worker VM
/// costs to open, and what one item costs to evaluate on a warm VM. Both depend
/// on the machine, the config and the data, so both are measured instead of
/// guessed with a fixed count of items.
#[derive(Debug, Default)]
pub struct PoolCost {
    boot_nanos: AtomicU64,
    per_item_nanos: AtomicU64,
}

impl PoolCost {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records what opening a VM costs.
    ///
    /// The newest measurement wins, so a config that grew is weighed by what it
    /// costs now, not by what an older config cost. A caller may pass the cost
    /// of a full config load, which also runs discovery and therefore overstates
    /// a worker's open. That overstatement keeps the choice on the warm VM,
    /// which is the safe direction.
    pub fn record_boot(&self, boot: Duration) {
        self.boot_nanos.store(nanos(boot), Ordering::Relaxed);
    }

    /// Records what one item costs to evaluate on a warm VM.
    pub fn record_per_item(&self, per_item: Duration) {
        self.per_item_nanos
            .store(nanos(per_item), Ordering::Relaxed);
    }

    /// Whether a pass of `items` items on `threads` threads pays for the VM
    /// opens it costs.
    ///
    /// The pool saves the serial work that the extra threads take over, which
    /// is `items × per_item × (threads − 1) / threads`. That saving must cover
    /// one VM open per thread. One thread saves nothing, so it never wins. A
    /// cost that has not been measured yet counts as zero, so a pass with no
    /// measurement keeps the warm VM instead of guessing.
    #[must_use]
    pub fn pool_wins(&self, items: usize, threads: usize) -> bool {
        if threads <= 1 || items == 0 {
            return false;
        }

        let per_item = u128::from(self.per_item_nanos.load(Ordering::Relaxed));
        let boot = u128::from(self.boot_nanos.load(Ordering::Relaxed));
        let items = items as u128;
        let threads = threads as u128;

        items * per_item * (threads - 1) > boot * threads
    }
}

/// One duration in nanoseconds, saturating at the largest `u64`.
///
/// A pass cannot last 584 years, so saturation only guards against a nonsense
/// value; no real measurement reaches it.
fn nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
