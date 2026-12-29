# cache-path-keys

design range: 0587ba3643f310cf6c7b55eae3d1a0dcfaba84ec..707be70b4e1679eace425560cb73b15cd2d9e827
Triage: ready-for-agent

This spec covers the cache, path identity, and object-read moves of the range.
It points at `library/storage.md`, `config/stdlib.md`, `library/images.md`, and
`engine/runtime.md`.

## Problem Statement

A failed canonicalization silently turns into the raw path in two places. The
object cache keys entries by that raw path, so a directory symlink and its
target can own two cache entries for one file. The Entity index lookup and
removal do the same, so a path alias can miss the indexed Entity.

The cache also drops failures with no trace. A serialize failure, a failed
atomic cache write, and a failed deletion of an unparsable cache file all vanish.
A broken or read-only cache directory looks the same as a working one.

The target is path identity by canonical path only. A missing path stays a
missing file. Any other canonicalization failure is an IO error that names the
path. Cache write and removal failures stay non-fatal, and they log a warning
so an operator can see the broken cache.

## Solution

Canonicalize before cache lookup and before Entity index lookup. A missing path
keeps the missing-file outcome. A canonicalization failure on an existing path
returns an IO error naming the path and writes no cache entry. The object
readers `d.fs.read_json`, `d.fs.read_toml`, and `d.fs.read_image` return `nil`
for a missing file and propagate the canonicalization failure for an existing
path.

Keep the cache write failure non-fatal as `library/storage.md` states, and log a
warning with the cache path and error. Log a warning when an unparsable cache
file cannot be removed, and still report the cache miss.

Remove every raw-path fallback from cache keying and from Entity index lookup
and removal. The Update pass hands canonical Entity directories to the index.

## User Stories

1. As a library user, I want a symlinked directory and its target to share one
   cache entry, so that the cache does not duplicate work for one file.
2. As a library user, I want a broken symlink read to fail with the path and OS
   error, so that a bad filesystem entry is visible.
3. As a library user, I want a missing file to keep its existing missing
   behavior, so that optional cover or metadata files still work.
4. As a Lua config author, I want `d.fs.read_json` and `d.fs.read_toml` to return
   `nil` for a missing file and fail for an existing path that cannot be
   resolved, so that the failure names the path.
5. As a Lua config author, I want `d.fs.read_image` to follow the same rule, so
   that all object readers behave the same way.
6. As an operator, I want a failed cache write to log the path and error, so
   that a full or read-only cache directory is visible while reads still work.
7. As an operator, I want a failed cache cleanup to log a warning, so that a
   cache file that stays behind is visible.
8. As a maintainer, I want Entity lookup and removal to use canonical root
   directories only, so that one Entity cannot be found under two path
   spellings.

## Implementation Decisions

- The object cache canonicalizes the input path before it builds the digest.
  The digest still hashes the canonical path bytes.
- A `NotFound` canonicalization failure is a missing file. The read fails as a
  missing file and the higher object reader maps it to `nil`.
- Any other canonicalization failure returns the storage IO error naming the
  path and writes no cache entry.
- Delete the raw-path fallback in the object cache and in the Entity index
  lookup and removal methods.
- The Entity index receives canonical root directories. The Update pass gives
  removal lookups the canonical root stored in the state entry, so a vanished
  directory never falls back to a raw path.
- `d.fs.read_json`, `d.fs.read_toml`, and `d.fs.read_image` keep `nil` for an
  absent path and for a missing file. They propagate a canonicalization failure
  for an existing path.
- A serialize failure or atomic write failure for a cache entry logs a warning
  with the cache path and error. The computed value still returns to the caller.
- A cache file that does not parse is still a miss and is removed. If that
  removal fails, log a warning with the cache path and error and return the
  miss.
- The cache read failure rule stays a miss. A cache file that cannot be read or
  parsed never fails the caller.

## Testing Decisions

- Test the object cache through its public read path. Cover a symlinked path and
  its target sharing one cache file, a broken symlink returning IO error with no
  cache file, and a missing path keeping its missing-file result.
- Test cache write failure with a read-only or invalid cache directory and a
  captured logger. Assert the warning names the path, the value returns, and no
  cache entry exists.
- Test an unparsable cache file that cannot be removed. Assert the call returns
  the computed value, logs a warning, and leaves the file.
- Test `d.fs.read_json`, `d.fs.read_toml`, and `d.fs.read_image` in the stdlib
  suite. Cover a missing path returning `nil` and an existing path with a
  canonicalization failure propagating an error.
- Test the Entity index lookup and removal through its public methods with
  canonical directory paths, and through the Update removal path with a vanished
  root that has a stored canonical state key.
- Existing cache, filesystem, stdlib, and Update tests are prior art. Keep the
  new assertions at the public read and update seams.

## Out of Scope

- Changing the cache file naming rule, the digest inputs, or the cache directory
  layout.
- Cache eviction, cleanup of stale stamps, or a cache retry policy.
- Making a cache write failure fail the command or read. The design keeps that
  failure non-fatal, and this spec only adds the warning log.
- Changes to Lock path admission, compile path resolution, or playback path
  fallback rules.
- Changes to image master rendering or derivative rules.

## Further Notes

- `library/storage.md` changed the canonicalization rule, added the
  canonicalization error row, and added the self-write lock poison rule. The
  self-write lock handling belongs to `daemon-lock-failure.md`.
- `config/stdlib.md` and `library/images.md` state the error propagation rule
  for the object readers.
- `engine/runtime.md` states the Entity lock poison rule. Entity path lookup is
  covered here because path identity is the subject.
- `engine/compile.md` already states that the Entity root directory is
  canonical. This spec makes lookup and removal follow that target.
