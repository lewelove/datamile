# `theme --open-with` interpolates paths into a shell string

- Severity: Should fix
- Area: Rust theme Action
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

The `--open-with` option builds a shell command string with the output path
inside double quotes and runs it with `sh -c`. Quotes, backticks, or `$()` in
the path are interpreted by the shell.

## Evidence

- `actions/rust/theme/src/main.rs:117` builds `format!("{prog} \"{}\"", ...)`.
- `actions/rust/theme/src/main.rs:119` runs `Command::new("sh").arg("-c")`.

## Example

An album directory named ``Album `touch /tmp/pwned` `` creates a `theme.toml`
path whose backticks run a command when `--open-with` is set.

## Fix

Use `Command::new(prog).arg(path)` when `prog` is one executable. If the option
must carry arguments, parse them into an argv list and pass the path as a
separate argument. Never embed a path inside a shell string.

## Acceptance criteria

- A path with quotes, spaces, `$()`, and backticks reaches the program as one
  argument.
- No shell interprets the path text.
- A test covers a path with shell metacharacters.
