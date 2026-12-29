# update-comms

design range: 7cb1a4f97f9994728bcac8a41e3e85f2e3a6261b..0587ba3643f310cf6c7b55eae3d1a0dcfaba84ec
Triage: ready-for-agent

## Problem Statement

`datamile update` prints different output depending on how it runs. An offline run writes NDJSON event lines to stdout. An online run forwards raw JSON lines from the daemon to stdout. The command does not show the same Update progress that the daemon logs, and the update path carries several overlapping delivery mechanisms.

The update path has many owners for one result. It has several sink types and a fan-out sink, an HTTP update route used only by tests, a coalescing queue that merges scopes and attaches streams, and synthetic failure streams that look like a pass after a request has already failed. Event order, clean-root events, scoped pass counts, per-Entity failure events, and the `jobs` contract are not complete.

The target is one Update event contract, one log renderer, one JSON line encoder, one pass callback, and one way to wait for the pass slot. The CLI logs the same Update events offline and online. Online, the events are the same events the daemon logs.

## Solution

Move the update pass to one callback seam. The domain owns the Update event type, the pass entry, the shared log function, and the JSON line encoder. The CLI and the daemon pass one callback to the pass. Offline CLI logs local events. The daemon logs every event and forwards the same events to a control update connection. The online CLI decodes those events and logs them with the same shared function.

Remove the HTTP update route, the sink trait, the sink types, the fan-out type, the queue merge rules, and the failure event streams before a pass starts. A pre-pass failure is an ordinary command or control error. A started pass emits Update events and ends with `finished`.

Passes run one at a time and wait in arrival order. A pass emits one root outcome for each root in its pass scope in discovery order, emits removal events in a fixed order, and reports scoped counts and failures under one contract. The CLI and daemon use the same `jobs` validation error as the configuration contract.

## User Stories

1. As a CLI user, I want `datamile update` to print the same log lines offline and online, so that the mode does not change what I read.
2. As a CLI user, I want online `datamile update` to mirror the daemon Update log messages, so that the command and the daemon tell the same story.
3. As a CLI user, I want update logs on stderr and no stdout, so that scripts cannot consume NDJSON by accident.
4. As a CLI user, I want `-v` to show `Unchanged` lines, so that I can inspect clean roots on demand.
5. As a CLI user, I want `--silent` to turn off all logging including Update event lines, so that quiet runs stay quiet.
6. As a CLI user, I want the update exit status to come from the `Finished` failure count, so that log filtering never changes pass or fail.
7. As a CLI user, I want a log write failure to be only a logging failure, so that the pass still reaches `finished`.
8. As a CLI user, I want an explicit `--jobs` to override `compiler.jobs` for the pass, so that one run can use a different worker count.
9. As a CLI user, I want an omitted `--jobs` to use `compiler.jobs` or the available parallelism, so that the default stays as configuration defines it.
10. As a CLI user, I want a bad `--jobs` error to match the configuration job error offline and online, so that the same command gives the same error in both modes.
11. As a CLI user, I want an unreadable control line or a line after `finished` to fail the command, so that a broken daemon stream cannot pass as success.
12. As a CLI user, I want a stream that ends without `finished` to fail, so that a dropped final event cannot turn failure into success.
13. As a CLI user, I want a daemon error object to print `Error:` and exit 1 without an event stream, so that pre-pass failures stay simple.
14. As a daemon operator, I want startup and watcher passes to log Update events through the same function as other passes, so that every update log has one text and level.
15. As a daemon operator, I want the daemon to log every event of a control update even when the client stops reading, so that the daemon record stays complete.
16. As a daemon operator, I want the daemon to log `Startup auto-update error` only when the startup pass fails before it starts, so that a started failure is logged once through the pass callback.
17. As a daemon operator, I want waiting passes to take the pass slot in arrival order, so that a watcher update cannot silently jump ahead of a waiting CLI update.
18. As a daemon operator, I want a waiting pass to run as its own pass with its own scope and callback, so that request merging rules cannot change its behavior.
19. As an HTTP client, I want `/api/update` gone, so that the control socket is the only update trigger for external clients.
20. As an Update event consumer, I want `started` first and `finished` last, so that every started stream has a clear frame.
21. As an Update event consumer, I want one root outcome per root in the pass scope in discovery order, so that worker count does not change log order.
22. As an Update event consumer, I want a clean root in the pass scope to emit `unchanged`, so that every root outcome is visible at debug level.
23. As an Update event consumer, I want `removed` events after the root outcomes ordered by `media_type` then `dir`, so that removal order is stable.
24. As an Update event consumer, I want `started.discovered` to equal the number of roots in the pass scope, so that a scoped pass reports scoped work.
25. As an Update event consumer, I want `started.dirty` to equal the number of roots selected to compile, so that force mode and state checks show the work to run.
26. As an Update event consumer, I want an `UpdateScope::Removal` pass to report zero `discovered` and zero `dirty`, so that a removal pass does not claim to compile roots.
27. As an Update event consumer, I want every per-Entity failure to emit one `failed` event with its Media type and dir or null, so that compile, Logic, state record, and upsert failures all use one shape.
28. As an Update event consumer, I want a failure that stops a started pass to emit one `failed` with `media_type: "-"` and `dir: null`, so that a whole-pass failure is distinct from an Entity failure.
29. As an Update event consumer, I want `finished` counts to equal the matching event lines, so that counts and events cannot disagree.
30. As an Update event consumer, I want a pre-pass failure to be an error object and emit no `failed` or `finished` event, so that no fake pass exists.
31. As a control client, I want control update `jobs` errors to answer one error object and start no pass, so that job validation matches other request checks.
32. As a control client, I want control update `config_path` and reload errors to answer one error object and start no pass, so that pre-pass checks keep their contract.
33. As a control client, I want a valid control update to stream `UpdateEvent` JSON lines ending at `finished` and then close, so that the wire stays one event shape.
34. As an action or Logic author, I want a Logic hook failure to emit one `Failed` event and stop with no direct engine log line, so that failure reporting has one path.
35. As an update maintainer, I want one pass entry with one callback signature, so that the CLI, watcher, startup, and control request do not grow separate output shapes.
36. As an update maintainer, I want one shared `log_event` function, so that text and level cannot drift between offline CLI, online CLI, and daemon logs.
37. As an update maintainer, I want one JSON line encoder that always returns one line, so that `finished` cannot be dropped by an encode failure.
38. As an update maintainer, I want one queue rule instead of scope and stream merging, so that the update slot is easy to reason about.
39. As an update maintainer, I want the old sink, fan-out, and synthetic failure types deleted, so that dead compatibility paths do not remain.
40. As a test maintainer, I want update tests to cover event order, counts, failure events, queue order, log parity, and missing routes at public seams, so that behavior is tested without private helper shape.
41. As a documentation maintainer, I want the glossary and generated CLI and Web docs updated on landing, so that docs describe the new CLI output and removed HTTP route.

## Implementation Decisions

- The `datamile-domain` update module owns `UpdateEvent`, `run_update`, `log_event`, and `encode_line`. `run_update` accepts the pass scope, force mode, optional job count, and one callback `on_event: &dyn Fn(&UpdateEvent)`, and returns a `PassOutcome` result.
- Delete the `UpdateSink` trait, `LogSink`, early stop hook, fan-out sink, server stream sink, and CLI print sink. The pass callback is the only delivery seam.
- `UpdateEvent` keeps its typed tagged JSON shape and its exact `Display` text from the Update design owner. `log_event` writes through the Rust `log` facade: `Failed` at error, `Unchanged` at debug, all other events at info. It returns no result and never fails the pass.
- `encode_line` returns one JSON line text for every Update event and never returns an absent value. It appends no newline; the control connection adds the newline.
- Keep `Started`, `Added`, `Updated`, `Unchanged`, `Removed`, `Failed`, and `Finished`. A pass emits `Started` first, one root outcome for every root in its pass scope in discovery order, then `Removed` events ordered by `media_type` then `dir`, then `Finished` last.
- `Started.discovered` is the number of Entity roots in the pass scope. `Started.dirty` is the number of those roots selected to compile by scope, state, and force mode. A removal scope reports both as zero.
- A clean root in the pass scope emits `Unchanged`. A dirty root that recompiles to the same Lock bytes still counts and emits as `Unchanged`.
- Every per-Entity failure emits one `Failed` event with the Entity's Media type and `dir`. This covers Compile failure, Logic hook failure, state record failure, and Entity index upsert refusal. Remove direct engine log lines for those failures.
- A failure that stops a started pass emits one `Failed` event with `media_type: "-"`, `dir: null`, and the error, then a `Finished` event. Its counts follow the stream events: `discovered` matches `Started`, and the other counts match the event lines. A failure before the pass starts is an ordinary command or control error with no Update events.
- State-file load failures for one Media root emit one `Failed` event with that Media type and `dir: null` after `Started` and before root outcomes. Discovery failures that prevent planning stay pre-pass errors.
- The pass no longer emits events during parallel compile. It collects compile outcomes, restores discovery order, and emits the root outcome events in that order before state recording proceeds. The state record step emits removal and record failure events through the same callback.
- The domain pass leaves `Finished` to the caller that owns index ingest. The server callback emits refused upsert events and then `Finished` with final counts. The offline CLI emits `Finished` from the local pass result.
- The server keeps one update pass slot with arrival-order waiting. Replace the coalescing queue with one fair waiting mechanism. A waiting startup, watcher, or control request runs its own pass with its own scope, force mode, worker count, and callback; request scopes and streams never merge.
- Startup and watcher passes use a callback that calls `log_event`. A control update request uses a callback that calls `log_event` and hands `encode_line` to the connection writer. The control callback never blocks on the client. The writer sends the events of one pass in emission order. Socket backpressure delays the writer and not the pass. The connection closes after the writer sends `finished`, on a write failure, on client close, or on daemon shutdown.
- Startup failure before the pass starts logs `Startup auto-update error` with the error and startup continues. A failure after the pass starts is logged by the pass callback; startup adds no second line.
- Every update pass takes the server commit gate read side for the pass life. A control update request waits for the pass slot, then takes the read side and checks the last reload error and `config_path` before starting its pass.
- Remove the HTTP `/api/update` route, its request type, its handler, and its stream helpers. The control socket is the only daemon update trigger for external clients.
- The control update request uses the configuration `jobs` rule: a present value overrides `compiler.jobs`, an absent value uses `compiler.jobs` or the available parallelism, and an invalid number answers one error object with the same job error as configuration load. The request starts no pass and closes.
- A control update shape, type, `version`, `jobs`, reload error, or `config_path` error answers one error object and closes the connection. No failure event stream exists before a pass starts.
- A valid control update streams `UpdateEvent` JSON lines from `encode_line`, one per line, ending with `finished`. The connection closes after the writer sends `finished`.
- The CLI online path decodes each control line as an error object or the shared `UpdateEvent` type. It calls `log_event` for each Update event, reads no line after `finished`, and fails on an unreadable line or a stream that ends without `finished`.
- The CLI offline path calls the domain pass with a callback that calls `log_event`. Offline and online CLI share the same CLI logger filter. `-v` enables debug and shows `Unchanged`; `--silent` turns all logging off. Each process logger filter decides which lines appear; event text and level match across CLI and daemon.
- The CLI update command writes no stdout. Remove the `OutputMode` print/silent split, the broken stdout pipe success rule, and the mutation of stdout in both update paths. A broken log write is only a logging failure.
- A started pass failure in the CLI or daemon is reported through Update events and the exit status or control stream. Do not add a second `Error:` line for the same failure. A pre-pass failure is the ordinary `Error:` line or control error object.
- Offline CLI validates `--jobs` before taking the instance lock. The local pass, compile subcommand, and configuration load keep their existing shared job validation rule.
- The control update event stream still logs through the shared callback and encodes through the shared encoder. The daemon log receives every event even when a control stream closes early or its writer is still draining.
- Update tests that used the HTTP update route must trigger passes through the control socket or a server test seam. Keep the HTTP route absent and test that a request to it does not run an update.

## Testing Decisions

- Tests assert external behavior: event order, event fields, event counts, Display text, log levels, JSON line bytes, control stream rules, CLI stderr and exit status, queue order, and the missing HTTP route. Do not assert private helper names, internal queue structure, or error prose beyond documented identifiers.
- Test the domain update seam through the public pass callback and existing local-pass integration seam. Cover: started and finished brackets, discovery-order root outcomes, clean `Unchanged`, dirty-unchanged classification, removal order, scoped `discovered` and `dirty`, removal-scope zero counts, per-Entity failure events for Compile, Logic, state record, and upsert paths, whole-pass failure events, `Finished` count equality, and no failures before start.
- Test `log_event` and `encode_line` as the shared event contract: every event variant has the exact Display text, level mapping, one-line JSON output, and no trailing newline. Use the existing domain update event tests as prior art.
- Test the server update slot at the control socket and watcher seams: arrival-order waiting with a slow pass marker, no request merging, independent scopes and callbacks, commit gate release on failed checks, and startup logging rules. Replace existing queue merge and stream sink unit tests.
- Test control update through the existing raw control socket integration seam: valid streams end with `finished` and close, a pass with more events than a small bounded queue streams every event and `finished`, malformed requests and job range errors return one error object and close, config path and reload errors start no pass, and no pre-pass failure events exist.
- Test CLI update through the existing built-binary integration seam. Run the same forced pass offline and online and compare stderr log lines and exit status. Also compare daemon update log lines for an online pass with the CLI lines. Cover `-v`, `--silent`, no stdout, missing `finished`, unreadable lines, no line after `finished`, error objects, and equal `--jobs` errors offline and online.
- Add daemon stderr capture to the CLI daemon fixture or use an equivalent existing process seam so the online parity test checks real daemon log output, not an internal callback mock alone.
- Test the removed HTTP route at the existing HTTP route seam. Update existing integration suites that used `/api/update` to trigger passes through the control socket helper instead.
- Keep tests scoped by crate and package: domain update tests, server update and control tests, and CLI update integration tests. Prior art is the existing local update suite, control update suite, CLI update suite, and HTTP route tests.

## Out of Scope

- Changes to Compile, Discovery, Logic evaluation, Facet values, state-entry format, Lock format, or Entity index semantics beyond choosing event order and emitting the documented failure events.
- WebSocket update frames, `CONFIG_UPDATE` and `MEDIA_UPDATE` broadcasts, View recomputation, and session frames.
- New HTTP update route or compatibility layer for old `/api/update` callers.
- NDJSON output on CLI stdout, the broken stdout pipe success rule, or an `OutputMode` print path.
- Log file rotation, daemon log files, structured log transport, or changing the `log` facade.
- Changes to `compile`, `x`, `eval`, `interface`, `server`, or reload CLI behavior outside the shared job validation rule.
- New Update event variants or changes to event field names and JSON tag values.

## Further Notes

- This spec covers the whole design range above. No old spec or ticket remains for this range.
- The design range touched the Update pass, CLI, control protocol, HTTP route table, and server update stream owners. The glossary change lands with code and adds **Update event** and the Update logging terms used by the design.
- Generated CLI and Web docs must drop NDJSON stdout update output and the `/api/update` route, and describe stderr logging for the CLI update command.
- The landing commit updates the glossary, generated docs, and existing tests and fixtures that call `/api/update`.
- If implementation finds a conflict with the design, stop and reopen design before changing the spec or code.
