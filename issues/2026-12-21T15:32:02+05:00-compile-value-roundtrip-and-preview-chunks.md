# The compile command wastes work and round-trips through `serde_json::Value`

- Severity: Should fix
- Area: CLI compile path
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

Compact output parses each pretty Lock JSON into a `serde_json::Value` tree and
serializes it again. The compile CLI also builds bytecode chunks through
`preview_root` and then discards them.

## Evidence

- `crates/datamile/src/compile.rs:298` parses the Lock with
  `serde_json::from_str` and writes `serde_json::to_string(&value)`.
- `crates/datamile-domain/src/compiler.rs:233` `preview_root` calls
  `compile_root_impl`.
- `crates/datamile-domain/src/compiler.rs:310` builds chunks inside
  `compile_root_impl` even for `WriteMode::Preview`.
- `crates/datamile/src/compile.rs:180` calls `preview_root` for every root.

## Example

`datamile compile path` builds full-lock and read bytecode chunks for every
root, then drops them. `datamile compile path` in compact mode also allocates
a JSON value tree per Lock before printing.

## Fix

Add a compact serialization path that does not build a `Value` tree. Build
chunks only for the path that stores them in an Entity record. Keep preview
compiles free of bytecode work.

## Acceptance criteria

- Compact compile output is byte-identical to the current compact JSON.
- Compact compile allocates no `serde_json::Value` tree.
- Preview compiles do not build bytecode chunks.
- Tests cover pretty and compact output and unchanged Lock bytes.
