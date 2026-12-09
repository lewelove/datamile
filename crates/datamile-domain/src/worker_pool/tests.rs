//! Contract of the shared worker pool: how many threads a pass gets, and when a
//! pool is worth its VM opens.

use std::time::Duration;

use super::{PoolCost, thread_count};
use crate::config::available_threads;

/// A pass never asks for more threads than it has items, because a thread with
/// no item opens a VM and evaluates nothing. It also never asks for zero
/// threads, which no pool can run. A count below the item count is kept as the
/// caller asked for it; checking that count against the machine is the caller's
/// job, so a pass cannot quietly reduce it here.
#[test]
fn a_pass_never_asks_for_more_threads_than_items() {
    assert_eq!(thread_count(Some(2), 1000), 2);
    assert_eq!(thread_count(Some(4), 3), 3);
    assert_eq!(thread_count(Some(1), 10), 1);
    assert_eq!(thread_count(None, 10), available_threads());
    assert_eq!(thread_count(None, 0), 1);
    assert_eq!(thread_count(Some(2), 0), 1);
}

/// A pool is chosen only when the serial work its threads take over covers the
/// VM opens it costs. The boundary is where the two sides meet: one item below
/// it keeps the warm VM, one item above it pays for the pool.
#[test]
fn a_pool_needs_the_work_to_pay_for_its_vm_opens() {
    let cost = PoolCost::new();
    cost.record_per_item(Duration::from_millis(1));
    cost.record_boot(Duration::from_millis(100));

    // Four threads save three quarters of the serial work, so 133 items save
    // 99.75 ms against a 100 ms boot per thread.
    assert!(!cost.pool_wins(133, 4));
    assert!(cost.pool_wins(134, 4));
}

/// One thread saves no serial work, so it never pays for a pool.
#[test]
fn a_single_thread_never_pays_for_a_pool() {
    let cost = PoolCost::new();
    cost.record_per_item(Duration::from_millis(1));
    cost.record_boot(Duration::from_millis(1));

    assert!(!cost.pool_wins(10_000, 1));
    assert!(!cost.pool_wins(0, 4));
}

/// A pass with no measurement keeps the warm VM instead of guessing that the
/// pool is cheaper. Guessing would open a VM per thread on the first pass of
/// every process.
#[test]
fn an_unmeasured_pass_keeps_the_warm_vm() {
    assert!(!PoolCost::new().pool_wins(10_000, 4));
}
