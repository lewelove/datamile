# The image route hides server failures as `404` and accepts corrupt edits

- Severity: Must fix
- Area: Server image route
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

`ensure_master_image` converts unknown Lock edit values to defaults and turns
every render or write error into a missing image. A corrupt Lock or a broken
cache directory gives a misleading `404`.

## Evidence

- `crates/datamile-server/src/api/images.rs:135` uses
  `parse_fit_mode(&edit.fit).unwrap_or(FitMode::Inside)`.
- `crates/datamile-server/src/api/images.rs:136` uses
  `parse_filter(&edit.filter).unwrap_or(FilterType::CatmullRom)`.
- `crates/datamile-server/src/api/images.rs:140` and `:141` convert render and
  write errors with `.ok()?` to `None`.
- The caller maps `None` to `404 Image not found`.

## Example

A Lock stores `fit = "bogus"`. The daemon silently renders with `Inside`. A
read-only cache directory makes `write_master_at_size` fail and the caller gets
`404` instead of a server error.

## Fix

Reject an unknown `fit` or `filter` as a corrupt Lock and return `500`. Return
`404` only when the image lookup or source file is missing. Return `500` for
decode, resize, write, and cache errors.

## Acceptance criteria

- Unknown `fit` or `filter` values return `500` and name the corrupt field.
- A write failure returns `500`, not `404`.
- A missing source or address still returns `404`.
- Tests cover both corrupt edit values and a write failure.
