# actions-shared-errors

design range: 0587ba3643f310cf6c7b55eae3d1a0dcfaba84ec..707be70b4e1679eace425560cb73b15cd2d9e827
Triage: ready-for-agent

This spec covers the action shared-code moves and the action error-handling
moves of the range. It points at `actions/programs.md`, `library/storage.md`,
and `wire/system.md` where they own program behavior.

## Problem Statement

The action programs keep more than one copy of shared rules. A Rust action
library has its own `expand_path`, which copies `datamile-fs`. Two Rust programs
each carry a MusicBrainz client with separate URL parsing, fetch, pagination,
pause rules, and retry handling. Two Python programs each carry
`sanitize_filename`, and the Python helper module only holds Lock field readers.

Several action paths also drop failures. The Discogs cover download writes a
file with blocking `std::fs::write` inside an async function. The two Python
programs duplicate filename sanitizing instead of sharing one owner. Error
paths in collect, calculate_cover_metrics, theme, and Python rename swallow or
ignore failures.

## Solution

Make `libactions` own one MusicBrainz module. Make Rust action programs use
`datamile-fs` for path expansion and delete the duplicate path module from
`libactions`. Make Python programs share one `action_support` module for Lock
field readers and filename sanitizing, and route lyrics and rename through it.

Fix the action error paths. Use async file IO for the Discogs cover write.
Propagate Discogs artists parse errors, metrics PNG write errors, and theme
command or path errors. In Python rename, catch only the expected tty error and
report it. Keep the MusicBrainz retry defaults from design: `--retry` defaults
to 0, and collect uses retry budget 0.

## User Stories

1. As an action maintainer, I want one MusicBrainz module in `libactions`, so
   that collect and musicbrainz_fetch share one URL grammar, pagination rule,
   pause, and retry policy.
2. As an action maintainer, I want Rust actions to call the `datamile-fs`
   `expand_path`, so that `~` expansion has one owner.
3. As a Python action maintainer, I want one `action_support.py` module for Lock
   field readers and filename sanitizing, so that lyrics and rename do not keep
   two sanitizers.
4. As a user, I want the Discogs cover download to use async file IO, so that it
   does not block the async runtime.
5. As a user, I want a bad Discogs artists payload to fail the run, so that the
   action does not write an incomplete album from guessed data.
6. As a user, I want a metrics write failure to fail calculate_cover_metrics, so
   that a missing output file is visible.
7. As a user, I want a theme spawn or output path failure to fail the command,
   so that the action does not report success after a failed write.
8. As a user, I want Python rename to report a tty failure, so that a declined
   or broken prompt does not look like success.
9. As a maintainer, I want the `musicbrainz_fetch --retry` default of 0 and the
   collect retry budget of 0 stated in one module, so that both programs agree.

## Implementation Decisions

- Add a `musicbrainz` module to `libactions`. It parses release and
  release-group URLs, builds the API client, and fetches a release, a
  release-group, or all releases in a release-group as JSON. It uses 100
  releases per page and a 1050 ms pause between page calls. Retry budget 0
  makes one request with no retry, and a larger budget retries a network error,
  5xx, or 429 up to that count with a 1500 ms delay.
- Both Rust programs call the shared MusicBrainz module. `collect` chooses a
  release with tracks and status `Official` first and uses retry budget 0.
  `musicbrainz_fetch --retry` defaults to 0.
- Delete the `paths` module from `libactions`. Rust action programs that expand
  `~` depend on `datamile-fs` and call its `expand_path`.
- Add one Python helper module `action_support.py` under the Python actions.
  Move the Lock field readers there and add one `sanitize_filename`. The helper
  uses the `fs` filename replacement rule from `actions/programs.md`.
- Make lyrics and rename use the shared Python helper. The Nix-built wrapper
  puts the helper module on the Python import path, and the old
  `lock_fields.py` module is removed.
- Use Tokio async file write for the Discogs cover download.
- Propagate the Discogs artists parse error with context. Propagate the metrics
  PNG encode and write error. Propagate the theme output path canonicalization
  error and child process spawn error, and check the child result.
- In Python rename, catch `OSError` around the `/dev/tty` prompt and return a
  reported failure. Do not catch every exception and return success.
- Keep the current program CLI flags, output text, and file formats except for
  the error behavior above.

## Testing Decisions

- Test the shared MusicBrainz module through its public functions. Cover URL
  parsing for release and release-group URLs, pagination limits, retry budget 0
  making one request, and a non-zero budget retrying a retryable status or
  network error. Use the existing action HTTP test seams or a local test server.
- Test that collect and musicbrainz_fetch call the shared module and that their
  retry defaults match the design. Keep collect release preference tests as
  prior art.
- Test the Rust action path expansion through a small action unit test or the
  shared `datamile-fs` path tests. Assert the duplicate `libactions` path module
  is gone and the programs build with the shared function.
- Test Python `action_support.sanitize_filename` once in a Python test. Assert
  lyrics and rename build names through it for a title with characters from the
  replacement set.
- Test action error paths at the program seam or unit seam. Cover a Discogs
  cover write failure, a bad artists payload, a metrics write failure, a theme
  path or spawn failure, and a tty failure in Python rename. Assert non-zero exit
  or propagated error and no success message.
- Existing action Rust tests, Python unit tests, and action integration tests
  are prior art.

## Out of Scope

- The Discogs track-loop duplicate and other within-program duplicate shapes.
  They are Band 2 work unless they block the shared module move.
- Removing unused action crate dependencies. That is a separate cleanup.
- Changing the theme command argument style, math helpers, or palette
  algorithms.
- Changing lock file formats, album TOML formats, or action output formats.
- Changing the Discogs API client behavior beyond the error handling above.
- Changing the `d.system` runner.

## Further Notes

- `actions/programs.md` now owns the Python helper module, the shared
  MusicBrainz module, the `libactions` module table, and the retry defaults.
- `library/storage.md` owns the `datamile-fs` `expand_path` contract that the
  Rust actions use.
- The Nix wrapper change touches the same `devenv.nix` script as the lint guard
  change in `daemon-lock-failure.md`. Land these changes in one order so the two
  edits do not conflict.
- The shared action-code portion of this spec also answers part of Band 2 item
  7. Remaining Band 2 duplicates in `datamile-domain` and internal single-rule
  copies stay for the Band 2 assessment.
