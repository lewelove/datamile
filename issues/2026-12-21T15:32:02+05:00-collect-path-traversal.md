# `collect` can write outside the requested root

- Severity: Should fix
- Area: Rust collect Action
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

`sanitize_filename` replaces forbidden characters but leaves `.` and `..`
unchanged. The collect Action joins the formatted album name onto the root
directory. An album name or format string that produces `..` writes files above
the root.

## Evidence

- `actions/rust/libactions/src/fs.rs:7` `sanitize_filename` does not reject
  `.` or `..`.
- `actions/rust/collect/src/fs.rs:15-21` formats the name and calls
  `root.join(dir_name)`.

## Example

Run `collect --format-album "{album}" ...` for an album titled `..`. The Action
creates `root/..` and writes `album.toml`, `history.toml`, and `virtual.toml`
above the requested root.

## Fix

Reject an empty name, `.`, and `..` after sanitizing. Keep the result as one
normal path component below the root.

## Acceptance criteria

- Empty, `.`, and `..` formatted names fail before any write.
- A normal album name still creates the expected directory.
- A test covers the traversal case.
