# Dead code and duplicated clients add maintenance cost

- Severity: Should fix
- Area: Whole repository
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

Several helpers have no production caller. MusicBrainz fetching and parsing
exist in two Action crates. The five theme kmeans variants repeat the same
argument parsing and kmeans setup. Each copy can drift from the others.

## Evidence

Unused helpers:

- `actions/rust/libactions/src/fs.rs:17` `toml_array`.
- `actions/rust/libactions/src/fs.rs:25` `write_file_content`.
- `actions/rust/embed/src/models.rs:12`, `:28`, and `:44` unused `From<bool>`
  impls.
- `interfaces/web-app/src/library/sync.svelte.ts:60` `send`.
- `crates/datamile-lock/src/entity.rs:353`, `:384`, and `:440`
  `Tags::text`, `Tags::number`, and `Objects::get` are called only by tests.

Duplicated code:

- `actions/rust/collect/src/musicbrainz.rs` and
  `actions/rust/musicbrainz_fetch/src/client.rs` both parse URLs, fetch
  MusicBrainz pages, and browse releases.
- `actions/rust/theme/src/kmeans.rs`, `kmeansn.rs`, `kmeansnd.rs`,
  `kmeansnh.rs`, and `kmeansnv.rs` repeat argument parsing and the kmeans run.

## Fix

Delete helpers with no caller. Keep one MusicBrainz client in a shared module
and parse responses into typed structs. Share the kmeans argument parsing and
cluster setup across the theme variants.

## Acceptance criteria

- No unused public helper remains.
- One MusicBrainz client owns URL parsing, HTTP retries, pagination, and
  response types.
- Theme variants share one argument parser and one kmeans setup.
- Existing Action and theme tests pass.
