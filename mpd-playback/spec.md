# mpd-playback

## Problem Statement

Playback is currently a fixed server feature. The HTTP API exposes fixed routes
for play, queue, current playback, jump, next, previous, stop, clear, and toggle
pause. The MPD bridge sends one `MPD_STATUS` payload with playing-file fields and
queue items, and uses a fixed MPD command layer with an album-owner fallback.
Playable URIs and owner lookup are mixed into the server playback path.

The target model makes playback configuration Actions. Actions call `d.mpd`
primitives to read and change an MPD session. One state pipeline builds a
session list from the raw MPD sample and the current Entity index. `GET
/api/sessions` returns the session state, and a push-only `SESSIONS_UPDATE`
frame tells clients to read it. `mpd.music_directory` is required and absolute.
Paths translate between absolute Location paths and MPD URIs. Owners are derived
from the current Entity index at build time.

The web app needs to play and queue through Actions, read sessions from HTTP, and
react to `SESSIONS_UPDATE` on `/ws`.

## Solution

Implement the playback model from `playback.md`, `actions.md`, `http.md`, and
`ws.md`.

Add the `d.mpd` namespace to the Action VM with the target function set. Require
an absolute `mpd.music_directory` when MPD is enabled, translate absolute paths
to MPD URIs before send, translate MPD file URIs to absolute paths on read, and
reject paths outside the directory. Add one session pipeline that returns one
session object per player with tags, owners, elapsed at read time, and queue
items. Add `GET /api/sessions` and emit `SESSIONS_UPDATE` on the single `/ws`
socket.

Move playback changes to configuration Actions through `POST /api/x`. Retire
the fixed playback routes, the `MPD_STATUS` frame and bridge fields, the fixed
MPD command layer, album-owner fallback, Playable URI lookup and state, and the
old playback docs and web helpers. Update the web player, queue, and controls to
use Actions and `/api/sessions`.

## User Stories

1. As a configuration author, I want to declare playback Actions that call `d.mpd`, so that playback policy lives in configuration.
2. As a configuration author, I want `d.mpd` to exist only in the Action VM, so that hooks and compile code cannot change playback state.
3. As a configuration author, I want MPD command calls to raise a Lua error on failure, so that a failed playback Action fails the request.
4. As a configuration author, I want every `d.mpd` call to fail with a clear disabled error when MPD is off, so that configuration errors are visible.
5. As a configuration author, I want `d.mpd.replace` to clear the queue, add paths, and start at a 0-based position, so that play actions replace the queue in one command list.
6. As a configuration author, I want `d.mpd.add` to append or insert ordered paths at a 0-based position, so that queue actions preserve target order and duplicates.
7. As a configuration author, I want `d.mpd.remove`, `move`, `clear`, `shuffle`, `play`, `jump`, `pause`, `resume`, `stop`, `next`, `previous`, `seek`, `seek_by`, `seek_id`, `set_volume`, `set_repeat`, `set_random`, `set_single`, `set_consume`, `set_crossfade`, and `set_replay_gain`, so that Actions can map to the target MPD primitives.
8. As a configuration author, I want `d.mpd.state()` to return the current session object, so that an Action can inspect queue and player state.
9. As a configuration author, I want `mpd.music_directory` to be required and absolute when MPD is enabled, so that MPD URI translation has one base directory.
10. As a configuration author, I want a path outside `mpd.music_directory` to fail before send with the path in the error, so that invalid playback targets fail loudly.
11. As a system operator, I want remote URLs to stay as MPD reports them and yield an empty owner list, so that non-local streams do not break owner derivation.
12. As an HTTP caller, I want `GET /api/sessions` to return one session per player with `player`, `state`, `current`, `elapsed`, `duration`, player flags, and `items`, so that plain HTTP clients can render playback state.
13. As an HTTP caller, I want each session item to carry MPD `id`, 0-based `position`, absolute `path`, MPD song tags, and derived `owners`, so that the client can map files to work owners without server ranking.
14. As an HTTP caller, I want missing MPD song tags to be `null` and missing durations to be `0.0`, so that the session shape is stable.
15. As an HTTP caller, I want `elapsed` computed at read time from the last MPD sample and capped at `duration` for a playing session, so that reads are fresh without a server timer.
16. As an HTTP caller, I want pause to use sampled elapsed, stop to use zero, and queue state to stay unchanged by elapsed calculation, so that session reads stay consistent.
17. As an HTTP caller, I want an index change to rebuild owners from the current Entity index and send `SESSIONS_UPDATE`, so that playing files reflect current owners without waiting for MPD events.
18. As a socket client, I want `SESSIONS_UPDATE` to carry only a revision and no session payload, so that I call `GET /api/sessions` for current state.
19. As a socket client, I want `SESSIONS_UPDATE` to follow config and media updates in the socket order, so that owner updates derive from the current Entity index.
20. As a socket client, I want a new socket to subscribe, receive `INIT`, and refresh MPD state, so that no playback update is missed during connect.
21. As a web app user, I want Play and Queue buttons to invoke configured Actions through `POST /api/x`, so that playback policy comes from configuration.
22. As a web app user, I want the player and queue to update from `GET /api/sessions` and `SESSIONS_UPDATE`, so that the app uses the target playback state.
23. As a web app user, I want queue actions to preserve target order and duplicates, so that enqueueing the same track twice works.
24. As a web app user, I want the old fixed playback HTTP calls removed from the app, so that no private playback API remains in the client.
25. As an automation caller, I want playback Actions to use the same `POST /api/x` contract as any Action, so that scripts do not need a separate playback API.
26. As a CLI action caller, I want the same `d.mpd` namespace and configuration as the server Action VM, so that a playback Action behaves the same from the CLI.
27. As a repository reader, I want the old playback routes, `MPD_STATUS`, and Playable URI terms removed from generated docs and glossary, so that docs describe the target playback model.
28. As a maintainer, I want no compatibility aliases for fixed playback routes or old socket frames, so that callers use Actions, `/api/sessions`, and `SESSIONS_UPDATE`.

## Implementation Decisions

- Follow `playback.md` for the `d.mpd` function set, boolean and mode argument validation, error behavior, queue position semantics, and path translation. `replace` and multi-path `add` send one MPD command list. Other functions map one to one.
- `d.mpd` exists in the Action VM only. It is available to server Actions and CLI Actions. Configuration load requires an absolute `mpd.music_directory` when MPD is enabled. Absolute `location.path` values translate to MPD URIs by removing that directory. MPD `file` URIs translate back by joining the directory. Remote URLs pass through unchanged.
- Session state follows `playback.md`. One session object carries the current player flags, queue items, absolute paths, MPD song tags, and derived owners. Owner lists come from the current Entity index and use the Target identity order from `locations.md`. An unindexed path has an empty owner list.
- Elapsed time uses the last raw MPD sample with its monotonic sample time. Reads answer current elapsed with the cap rule for playing sessions, sampled elapsed for pause, and zero for stop. No server timer or tick frame exists.
- Build sessions through one pipeline from the last raw MPD sample and the current Entity index. MPD events, completed commands, and index changes send `SESSIONS_UPDATE` through the single `/ws` protocol. Actions do not send socket frames directly.
- Add `GET /api/sessions` as the read route for sessions. The response carries a `sessions` array. The socket only announces `SESSIONS_UPDATE` with the shared revision and no payload.
- Move playback changes to configuration Actions using `POST /api/x`. Example configuration declares actions that collect target paths, check file Nodes, and call `d.mpd` functions. Duplicate targets stay in order.
- Add `SESSIONS_UPDATE` emission to the socket update ordering after config and media frames. The socket protocol and frame dispatch come from `ws-view-subscriptions`.
- Retire the fixed playback routes: media play, media queue, current playback, jump, next, prev, stop, clear, and toggle pause. Retire `MPD_STATUS` and its bridge fields. Retire the fixed MPD command layer and album-owner fallback. Retire Playable URI lookup and stored playing-file state. Remove compatibility aliases.
- Update the web app to call playback Actions through `POST /api/x`, read `GET /api/sessions`, and react to `SESSIONS_UPDATE`. Remove the old playback API helpers and controls calls.
- Update generated docs for playback, configuration, crates, and web routes, and update or remove Playable URI and old playback wording in `GLOSSARY.md` as part of the landing change.

## Testing Decisions

- Test playback through the daemon integration seam with a test MPD double or injected MPD status source: call Actions over `/api/x`, read `GET /api/sessions`, trigger MPD samples and index changes, and assert `SESSIONS_UPDATE` frames on `/ws`. Existing playback and server integration tests are the prior art.
- Test the Action VM seam for `d.mpd` function mapping, argument validation, disabled-MPD errors, path translation, outside-directory errors, duplicate paths, and command failure propagation. Existing Action tests are the prior art.
- Test configuration load for missing or relative `mpd.music_directory` when MPD is enabled and for a valid absolute directory.
- Test session state shape, missing tags, duration and elapsed rules, owner derivation across Media types, index-change owner refresh, and remote URLs.
- Test the web app at the API and store seam: playback controls call Actions, session state maps to the queue and player, `SESSIONS_UPDATE` triggers `GET /api/sessions`, and no fixed playback route remains called. Existing web API and queue tests are the prior art.
- Test that fixed playback routes answer not found or not allowed after removal, and that no `MPD_STATUS` frame is emitted.
- Assert external behavior and wire payloads, not private actor or helper layout.

## Out of Scope

- Facet, Preset, Action declaration, snapshot, View, and `/api/init` changes belong to `facet-preset-split`.
- Socket frame dispatch, View subscriptions, revision, errors, and close-on-lag belong to `ws-view-subscriptions`.
- Media read route retirement belongs to `retire-media-read-api`.
- Full repository documentation and benchmark sweep belongs to `retire-legacy-references`.
- MPD playlists, outputs, stickers, range delete, database update, and a second player are out of scope.
- Portable Locks with relative roots and multi-client UI state sync are out of scope.

## Further Notes

- Blocked by `facet-preset-split` and `ws-view-subscriptions`.
- The spec is a work description. Target behavior lives in `design/playback.md`, `design/actions.md`, `design/http.md`, `design/ws.md`, and `design/locations.md`.
- `/code-review` reads this spec, the design, `CODING_STANDARDS.md`, and the diff. It does not read local tickets.
- If implementation shows that the design is unclear, contradictory, or impractical, stop and discuss with the user before editing design, this spec, or the code.
