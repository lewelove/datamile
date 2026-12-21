# The rename Action can overwrite files and lose data

- Severity: Must fix
- Area: Python rename Action
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

The rename Action computes new file names without checking collisions. It then
renames through temporary names and calls `Path.rename` onto the final names.
`Path.rename` replaces an existing destination, so a collision deletes the
other file.

## Evidence

- `actions/python/rename/main.py:98` builds each `new_file_path` without a
  duplicate check.
- `actions/python/rename/main.py:128-137` moves every file to a temp name and
  then renames onto the final name.
- Two tracks with the same disc number, track number, and title produce the
  same destination. An unrelated existing file with that name is also
  replaced.

## Fix

Before the first rename, check that every destination is unique and does not
exist. If a check fails, stop before touching files. On a partial failure during
the rename, restore the already moved files to their original names.

## Acceptance criteria

- Duplicate destinations fail before any file moves.
- An existing destination file fails before any file moves.
- A partial rename failure restores earlier files.
- Tests cover duplicate track names and an existing destination.
