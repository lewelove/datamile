# Logic and Action hooks leak globals between runs

- Severity: Must fix
- Area: Lua runtime isolation
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

The isolated environment overlay is reset before Compile, but it is not reset
before Logic evaluation or Action runs. A global written by one hook stays
visible to the next Entity, the next Action, and the Grouper `groups` pass on
the same VM.

## Evidence

- `crates/datamile-domain/src/lua_vm.rs:185` `execute_action` runs without
  `clear_entity_env`.
- `crates/datamile-domain/src/lua_vm.rs:292` `evaluate_logic_chunks` runs
  without `clear_entity_env`.
- `crates/datamile-domain/src/compiler.rs:264` is the only caller of
  `clear_entity_env`.

## Example

A Filter hook runs `SEEN = (SEEN or 0) + 1; return SEEN == 1`. The first Entity
passes and the next Entity fails on the same VM. An Action that sets a global
also changes the next Action run.

## Fix

Clear the isolated environment overlay before each Logic Entity evaluation,
each Action run, and the whole-pass Grouper `groups` hook. Keep the config
baseline from `init.lua` intact.

## Acceptance criteria

- A Logic hook global does not reach the next Entity on the actor VM or a
  worker VM.
- An Action global does not reach the next Action request.
- A Grouper `groups` hook does not see globals from Entity evaluation.
- Tests cover Logic, Action, and Grouper hook isolation.
