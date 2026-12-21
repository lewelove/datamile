# `calculate_cover_metrics` does not calculate entropy and skips the hash check

- Severity: Should fix
- Area: Cover metrics Action
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

The `entropy` field stores the byte length of a grayscale PNG, not an entropy
value. The metrics cache also stores a cover hash but never compares it when
deciding whether the cached result is fresh.

## Evidence

- `actions/rust/calculate_cover_metrics/src/metrics.rs:40` `calculate_entropy`
  encodes the grayscale image as PNG and returns `buf.len()`.
- `actions/rust/calculate_cover_metrics/src/main.rs:131` compares only
  `doc.cover.mtime` and `doc.cover.byte_size`.

## Example

Two covers with the same byte size and one-second mtime resolution can reuse
old metrics. A PNG encoder change changes the `entropy` number without any
image change.

## Fix

Implement a real entropy calculation over pixel values, or rename the field to
describe what it measures. Compare the stored hash in the freshness check as
well as size and mtime.

## Acceptance criteria

- The field name and the calculation agree.
- A changed cover with the same size and timestamp is detected by the hash.
- Tests cover fresh and stale metric files.
