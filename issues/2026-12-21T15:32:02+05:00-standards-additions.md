# Standards additions from the whole-repo audit

- Severity: Process improvement
- Area: `CODING_STANDARDS.md` and `AGENTS.md`
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Proposed rules

1. Hook environment isolation. Every Logic Entity evaluation, Action run, and
   whole-pass Grouper hook must start from the config baseline. A hook global
   must not reach the next run. Tests must cover Logic and Action globals, not
   only Compile globals.

2. Atomic multi-part swaps. When a reload or rebuild changes a VM, media state,
   index, or config, prepare the new values off to the side and swap them
   together only after every fallible step succeeds. A failed step must leave
   the old state whole.

3. No shell string interpolation for paths or config values. Pass argv arrays
   or positional shell arguments. Never build a command string by pasting a
   path or option value into it.

4. Every HTTP client helper checks `response.ok`. A non-2xx response throws an
   error with the server message. No helper returns an error body as a success
   value.

5. No silent defaults for persisted or Lock data. Parse and validate once, then
   fail loudly. Do not use `unwrap_or` to replace an unknown fit, filter, mode,
   or schema value with a default.

6. One key constructor per cache. Build cache keys through one function per
   cache. Do not hand-build the same key string in several modules.

7. One canonical owner for external API parsing. Do not duplicate HTTP clients
   or response parsers across Actions. Parse external responses into typed
   structs instead of probing untyped JSON maps with silent defaults.

8. Deterministic path resolution. Never choose between sibling paths by
   `read_dir` order. Require an explicit path or fail on ambiguity.

9. Process timeout and pipe rules. A timeout must cover the whole process group.
   Detach mode must not create pipes with no reader. Reject option
   combinations that cannot work instead of ignoring them.

10. No dead public helpers. Delete a public helper when no production caller
    uses it. A test is not a reason to keep an unused API.
