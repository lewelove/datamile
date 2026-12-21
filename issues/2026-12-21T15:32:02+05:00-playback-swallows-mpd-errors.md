# MPD playback commands hide failures

- Severity: Should fix
- Area: MPD actor and playback API
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

Playback commands are fire-and-forget. A closed command channel is ignored, and
the HTTP route always answers `200`. A caller cannot tell that MPD is down or
refused a command.

## Evidence

- `crates/datamile-mpd/src/actor.rs:21` `MpdEngine::send` uses
  `let _ = self.tx.send(command).await`.
- `crates/datamile-server/src/api/playback.rs:36` `send_play` always returns
  `{ "status": "ok" }`.
- The behavior is documented in `docs/generated/web/playback.md`, but the API
  gives no failure signal.

## Fix

Return a result from the actor command. Either wait for MPD to accept the
command or return a queued acknowledgement with a later error event. Return an
error status when the actor is gone or the command cannot be queued.

## Acceptance criteria

- A playback request fails when the actor is stopped.
- An MPD command error reaches the caller or a documented error event.
- The web client shows the failure instead of assuming success.
