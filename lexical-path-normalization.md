# lexical-path-normalization

design range: 707be70b4e1679eace425560cb73b15cd2d9e827..a179e02f28da8baa206ad2d1060e44b0ff8604cc
Triage: ready-for-agent

This spec covers the shared lexical path normalization move of the range. It
points at `library/storage.md`, `playback/playback.md`, and
`config/stdlib.md`.

## Problem Statement

The same lexical path normalization is written in four places. The Lua path
rule, the playback session builder, the MPD action translation, and the server
watcher each collapse `.` and `..` segments with their own loop. The copies
agree today by luck. A change to one copy will split path matching and path
translation behavior.

The target is one normalizer in `datamile-fs`, named `normalize_path` in
`library/storage.md`. Playback, the Lua `d.fs` path rule, and the watcher all
call it.

## Solution

Add `normalize_path` to `datamile-fs` as a shared path operation. It collapses
`.` and `..` segments without filesystem access. A parent segment pops the
previous segment, and a parent segment with no previous segment has no effect.

Replace the four local normalization loops with calls to this one function.
The watcher keeps its canonicalize-first step for existing paths and uses
`normalize_path` for the fallback path.

## User Stories

1. As an MPD user, I want playback paths and MPD action paths to use one
   normalization rule, so that a path accepted for translation is accepted for
   matching.
2. As a Lua config author, I want `d.fs.normalize` and path resolution to use
   the same lexical rule as playback, so that paths agree across the API.
3. As a daemon operator, I want watcher path classification to normalize paths
   the same way as playback, so that cache-root and self-write checks agree.
4. As a maintainer, I want one `normalize_path` function in `datamile-fs`, so
   that a change to lexical path rules lands in one place.

## Implementation Decisions

- Add a public `normalize_path` function to the `datamile-fs` path module. Export
  it from the crate root beside `expand_path` and `resolve_path`.
- The function walks path components in order. It drops `.` components and pops
  the previous component on `..`. A root or prefix component is kept. A parent
  component with no previous component has no effect.
- Replace the local `normalize_lexically` function in the stdlib path rule, the
  local `lexical_normalize` functions in the domain session and MPD action
  modules, and the normalization loop in the server watcher with the shared
  function.
- In the watcher, keep the existing canonicalize step for an existing path and
  the existing parent canonicalize step for a missing leaf. Use `normalize_path`
  only for the final fallback.
- Keep the same return type and path component handling at every call site. No
  call site changes its path resolution order.
- `library/storage.md` owns the `normalize_path` contract. Playback and the
  stdlib path rules refer to that operation.

## Testing Decisions

- Test `normalize_path` in the `datamile-fs` test suite. Cover `.` removal,
  nested `..`, a parent at root, a relative path, a path with no normalizable
  segment, and the concrete example `/music/../music/album/./`.
- Keep the existing stdlib path resolution tests, playback translation tests,
  MPD action tests, and watcher classification tests as the regression seam for
  the call-site replacement.
- No new test asserts that a local helper is gone. The shared function tests and
  the existing behavior suites cover the change.

## Out of Scope

- Changing the path normalization rule itself.
- Resolving symlinks or checking the filesystem in `normalize_path`.
- Changing `expand_path` or `resolve_path` behavior.
- Changing playback admission rules or `mpd.music_directory` validation.
- Other duplicates in the stdlib or playback module.

## Further Notes

- `library/storage.md` adds `normalize_path` as the third shared path operation.
- `playback/playback.md` and `config/stdlib.md` now point at the shared
  `normalize_path` rule instead of restating lexical collapse.
- This spec covers the lexical normalization part of Band 2 item 7. The other
  Band 2 item 7 action duplicates are covered by `actions-shared-errors.md`.
