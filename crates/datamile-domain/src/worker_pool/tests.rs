//! Contract of the shared worker pool thread count.

use super::thread_count;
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
