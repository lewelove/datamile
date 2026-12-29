# server-runtime-safety

design range: 0587ba3643f310cf6c7b55eae3d1a0dcfaba84ec..707be70b4e1679eace425560cb73b15cd2d9e827
Triage: ready-for-agent

This spec covers the server blocking-work and dropped-error fixes of the range.
It points at `wire/system.md` for the instance lock and server lifetime rules,
and at `playback/playback.md` for the MPD translation base path rule.

## Problem Statement

`Server::load` is async, but it calls the MPD translation base lookup directly
on the async executor. That lookup canonicalizes the music directory path, so a
slow or failed filesystem call blocks the runtime thread.

The instance lock PID file drops every write and read error. `write_pid`
ignores `set_len`, `write_all`, and `flush`. `read_pid` swallows open, read, and
parse failures and returns no PID. The image route also ignores the result of
waiting for an in-flight image render.

The target is to keep filesystem work off the async executor and to report
every failure that reaches a caller-facing result.

## Solution

Run the MPD translation base lookup through the blocking pool, as the startup
load and reload snapshot already do. Make the instance lock PID write return a
result and propagate it through instance lock acquisition. Make PID read return
a result that the busy-lock error reports. Propagate or log the image wait
result with context instead of discarding it.

## User Stories

1. As a daemon user, I want server load to keep path canonicalization off the
   async runtime, so that startup does not block request and control work.
2. As a daemon operator, I want an instance lock PID write failure to fail the
   lock acquisition, so that a lock file with a bad PID is visible.
3. As a daemon operator, I want a PID read failure to appear in the busy lock
   message, so that an unreadable lock owner does not look like a missing PID.
4. As an HTTP client, I want an in-flight image wait failure to be reported, so
   that a broken image task does not hide behind a plain not-found response.

## Implementation Decisions

- In `Server::load`, run the MPD translation base lookup through
  `spawn_blocking`. Keep the async call site awaiting the join result and
  propagating a join or path error with context.
- Make the instance lock PID write return a `Result`. A failure to truncate,
  write, or flush the PID file fails instance lock acquisition with the IO
  error and path.
- Make the PID read return a typed result. The busy lock description reports
  the read or parse failure with the lock path instead of treating it as an
  unknown PID.
- Check the image wait result when a request joins an in-flight image render.
  A wait failure logs with the image address and returns the image error path
  used by the existing route. A successful wait keeps the existing not-found
  check.
- Keep the existing lock file permissions, lock protocol, and busy error text
  for a readable PID.
- Keep the existing image claim, render, and cache behavior.

## Testing Decisions

- Test the server load path with a slow or failing MPD music directory lookup
  at the server test seam. Assert load returns the path error and does not run
  the lookup on the async test thread.
- Test instance lock acquisition with a PID file that cannot be written. Assert
  acquisition returns an IO error naming the path.
- Test the busy lock holder path with a PID file that cannot be read or parsed.
  Assert the holder error includes the read or parse failure and the lock path.
- Test the image route with a failed in-flight wait at the existing HTTP route
  seam. Assert the route does not silently answer not-found and the failure is
  logged or returned as chosen above.
- Existing server load, instance lock, and image route tests are prior art.

## Out of Scope

- Changing the instance lock path, file mode, or one-daemon rule.
- Changing the MPD translation base rule or MPD run lifecycle.
- Changing the image cache, derivative pipeline, or prewarm rules.
- Lock poison handling in server state and MPD locks. That belongs to
  `daemon-lock-failure.md`.
- Changing the busy lock message prose beyond adding the PID read failure.

## Further Notes

- `wire/system.md` owns the instance lock path, mode, and busy lock rule.
- `playback/playback.md` owns the canonical `mpd.music_directory` rule that the
  translation base lookup uses.
- This spec has no design document edit of its own. It enforces the existing
  design and `CODING_STANDARDS.md` on the server load and error paths.
