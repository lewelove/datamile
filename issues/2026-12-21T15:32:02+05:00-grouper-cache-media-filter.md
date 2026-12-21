# The Grouper cache skips the media-type check used by filters and orders

- Severity: Should fix
- Area: Logic index caches
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

The Filter cache checks that a unit applies to an Entity's Media type. The
Grouper cache inserts every Grouper result for every Entity. A Grouper declared
for one Media type can index an Entity of another Media type when a typed
evaluation carries that name.

## Evidence

- `crates/datamile-logic/src/cache.rs:42` applies `applies_to` for Filters.
- `crates/datamile-logic/src/cache.rs:53` `populate_groupers_cache` has no
  media check.
- `crates/datamile-logic/src/cache.rs:117` applies `applies_to` for Orders.

## Fix

Apply `applies_to` in `populate_groupers_cache` using the Grouper definition
and the Entity Media type. Skip a name whose Grouper does not cover that Media
type.

## Acceptance criteria

- A book Entity is absent from an album-only Grouper cache.
- A Grouper covering both Media types still indexes both.
- A test mirrors the existing filter media-type test.
