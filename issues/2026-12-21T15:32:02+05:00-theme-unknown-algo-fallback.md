# `theme` silently accepts unknown algorithms and malformed arguments

- Severity: Should fix
- Area: Rust theme Action
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

An unknown `--algo` value falls back to the default kmeans path. Invalid values
in `--args` and invalid numeric options silently use defaults. A typo produces
a wrong palette with no error.

## Evidence

- `actions/rust/theme/src/main.rs:151-158` matches known algorithms and sends
  everything else to `kmeans::extract`.
- `k`, `n`, `d`, `conv`, and `dim` parsing uses `.ok()` and `.unwrap_or`.
- Negative or out-of-range values are clamped without a warning.

## Example

`theme --algo kmeansnvv ...` runs plain kmeans instead of failing. `--args
"k=abc"` uses the default `k=24`.

## Fix

Validate the algorithm name and every argument entry. Fail with the bad name or
value and list the accepted forms. Keep explicit clamping only for values that
have a documented safe range.

## Acceptance criteria

- An unknown algorithm fails with its name.
- A malformed argument value fails with the key and value.
- Valid algorithms and options keep their current output.
- Tests cover one unknown algorithm and one bad numeric argument.
