# `d.get` remembers the paths it has already parsed

## Problem Statement

Compile hooks and Logic hooks that take a parent read use `d.get` to read
fields from an **Entity**'s **Lock**. A **Filter**, **Grouper** or **Order** hook
runs once per **Entity**, so one path such as `tags.genre` is read once per
**Entity** in the **Media type**, on every **Reload**, **Reset** and Daemon
start.

`d.get` re-parses its path on every call. It splits the text on dots, checks
each segment, converts numeric segments, and builds a fresh step list, then
walks the **Lock**. The path text comes from the configuration source, so the
same handful of strings is parsed tens of thousands of times for answers that
cannot change.

A full-index pass over one real collection measured 36,214 `d.get` calls at
about 660 ns each, which is roughly a quarter of the time the Lua hooks spend.

## Solution

`d.get` parses a path once per distinct path text and remembers the result for
the rest of the VM's life. Every later call with the same text walks the
already-parsed steps.

The string argument of `d.get` is a **Locator** in the sense of
`specs/target-definition`: a generic chain of steps into any table. It has no
media-type requirement and is not tied to locks.

Nothing a config author writes changes. The same paths return the same values,
a malformed path still fails, and a list path still works as it does today.

## User Stories

1. As a collector, I want a **Reload** to finish sooner, so that editing a
   **Filter** or **Order** and seeing the result feels immediate.
2. As a collector, I want a **Reset** and Daemon start to finish sooner, so
   that a restart after a **Compile** does not feel like a rebuild.
3. As a collector whose **Media types** carry many fields per **Entity**, I
   want the cost of reading a field to stop growing with the number of
   **Entities**, so that a bigger library does not make every **Reload**
   slower for no visible reason.
4. As a config author, I want `d.get(entity, "tags.genre")` to return exactly
   what it returns today, so that my **Logic units** do not change behaviour.
5. As a config author, I want a typo in a path to still fail loudly on its
   first use, so that a broken **Filter** cannot pass as a **Filter** that
   matches nothing.
6. As a config author, I want a malformed path to keep failing on every call,
   so that an error I ignored once does not become a silent `nil` later.
7. As a config author, I want a path written as a list of steps to keep
   working, so that a computed path stays possible.
8. As a config author, I want `d.get` to keep returning `false`, `0` and `""`
   as themselves, so that a **Filter** that tests a boolean tag keeps working.
9. As a config author, I want `d.get` to keep returning the target itself for
   a nil or empty path, so that an optional path stays total.
10. As a config author, I want a missing step to keep returning `nil`, so that
    `d.get(e, "objects.info.x") or "Unknown"` keeps working.
11. As a Daemon maintainer, I want the memo to live inside one VM, so that two
    workers never share Lua state and nothing needs a lock.
12. As a Daemon maintainer, I want the memo to be bounded by the number of
    distinct path texts in the configuration, so that it cannot grow with the
    size of the library.
13. As a Daemon maintainer, I want the parsed steps to be read-only inside the
    module, so that a hook cannot corrupt the memo for the next **Entity**.
14. As a Daemon maintainer, I want the existing `d.get` tests to pass without
    edits, so that the memo is proven invisible to the contract.
15. As a plugin author, I want the same `d.get` contract on every VM, so that a
    hook behaves the same during **Compile**, Logic evaluation and actions.

## Implementation Decisions

1. **The memo lives in the `d.get` module, keyed by the path text.** The module
   keeps one Lua table from path text to parsed steps. `parse_string` returns
   the remembered list when it has one, and otherwise parses, stores and
   returns. The memo is a module-level local, so it is created with the VM and
   dies with it. No cross-VM or cross-thread sharing, and no lock.

2. **Only string paths are memoized.** A list path arrives already parsed by
   the caller, so it stays on the current path. Its cost is one table walk, and
   it cannot be used as a table key reliably.

3. **Validation still happens on the first use of a text, and only there.** The
   parse is the validation. A text that parses once parses the same way
   forever, so skipping later parses cannot hide an error. A malformed text is
   never stored, so it fails on every call exactly as it does today.

4. **The remembered list is never handed out.** The module keeps it local and
   the walker only reads it. No caller receives the list, so no caller can
   mutate it.

5. **No cap on the memo.** Its size is the number of distinct path texts in the
   configuration, which is the number of `d.get` call sites, not the number of
   **Entities**. A collection with a million **Entities** and forty call sites
   holds forty entries.

6. **The contract is unchanged.** `d.get` keeps its argument count check, its
   nil and empty path behaviour, its literal key reads, its numeric segment
   rules, and its `nil` result for a missing step.

7. **Nothing outside the `d.get` module changes.** No new Rust API, no change to
   the standard library's registration, and no change to how a VM is created or
   reused.

## Testing Decisions

- **What makes a good test here:** the observable behaviour of the function
  through a real VM. A test writes a Lua chunk, calls `d.get` with a path, and
  asserts the returned value or the error text. It must not reach into the memo
  or assert that a table has an entry, because the memo is an implementation
  detail and a test of it would pass even if `d.get` returned the wrong value.
- **The one seam is the existing one:** the `d.get` tests in the standard
  library, which build a Lua state with the standard library installed and run
  a chunk. No new seam is needed, and no new test crate.
- **Prior art:** the current `d.get` tests already cover the strict path rules,
  the list form, the error text, and the `false`/`0`/`""` cases. The new tests
  follow their shape.
- **New tests:**
  - the same path read twice returns the same value both times;
  - a malformed path fails on its first call and on its second call, so the
    memo cannot turn a loud error into a silent `nil`;
  - a path with numeric segments returns the same value on the second call, so
    a memoized parse keeps the index rules;
  - a list path still works after a string path has been memoized, so the two
    forms do not interfere.
- **No test can prove the memo exists.** A memo has no behavioural fingerprint:
  every call returns what it returned before. So the contract tests protect
  correctness, and the benchmark record under `exp/research/` carries the
  evidence that the speed gain is real. Do not add a test that reaches into the
  memo.

## Out of Scope

- The read bytecode cache, and how a **Lock** becomes Lua values.
- `d.fs`, `d.toml`, `d.json` and the other standard library readers.
- The worker pool, the actor VM and how a pass is scheduled.
- Memoizing a list path, or caching the *result* of a read per **Entity**. The
  memo caches parsing only; the walk still happens per call.
- Changing `d.get`'s signature, its error text, or its rules for numeric
  segments.

## Further Notes

- The measured baseline and the after-measurement belong in the benchmark
  record under `exp/research/`, not in source comments.
- The same function is used during **Compile** and during actions, so the gain
  is not limited to Logic evaluation.
