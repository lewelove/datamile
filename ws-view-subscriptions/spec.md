# ws-view-subscriptions

## Problem Statement

The current `/ws` socket sends prebuilt broadcast strings for `INIT`,
`MEDIA_UPDATED`, `LOGIC_UPDATE`, and `MPD_STATUS`, and it ignores inbound text
frames. It has no server state for client-opened Views, no revision, no generic
error frame, and no delta or recompute path for live Views. The web app refetches
View data over HTTP when broadcast events arrive.

The target model in `ws.md` uses one `/ws` socket for the socket snapshot,
push-only update notifications, and named View subscriptions. A client needs to
open grid and focus Views on one socket, receive complete `VIEW` frames, apply
`VIEW_DELTA` sections against a last-sent base, receive field-path errors, and
recover cleanly after a reconnect. HTTP-only callers need small update frames
that tell them which HTTP read route to call. The socket must cap open Views,
keep frame order, and close a lagged socket instead of serving stale state.

This spec is blocked by `facet-preset-split`, because the socket `INIT` snapshot
and live View responses use the target snapshot and View contracts.

## Solution

Implement the `/ws` protocol from `ws.md` on one endpoint.

The server sends the snapshot as `INIT` first, with a revision. State publishes
increase the revision and send push-only `CONFIG_UPDATE`, `MEDIA_UPDATE`, and
`SESSIONS_UPDATE` notifications in a defined order. Clients call HTTP read
routes on notification or hold a View subscription on the same socket. Client
frames are `VIEW_REQUEST` and `VIEW_CLOSE`. Server View frames are `VIEW`,
`VIEW_DELTA`, `VIEW_ERROR`, and generic `ERROR`. The server keeps per-socket
View state and the last-sent document, recomputes open Views on state changes,
sends a delta when it is smaller than the full View, and sends a full View when
the delta is not smaller. The socket allows 16 open Views and closes when the
broadcast channel reports lag.

The web app switches grid and focus data to live View subscriptions on `/ws`.
It reads the init snapshot after `CONFIG_UPDATE` and stops refetching View data
on every media or logic event.

## User Stories

1. As a socket client, I want to connect to one `/ws` endpoint, so that snapshots, update notifications, and View frames share one connection.
2. As a socket client, I want `INIT` to be the first server frame with the current snapshot and revision, so that I have a known start state.
3. As a socket client, I want the server to subscribe my socket before sending `INIT`, so that a state change during connect is not lost.
4. As an HTTP-only caller, I want a `CONFIG_UPDATE` frame with the new revision when configuration-derived snapshot data changes, so that I can call `GET /api/init`.
5. As an HTTP-only caller, I want a `MEDIA_UPDATE` frame per changed Media type with `changed` and `removed` Entity ids and a revision, so that I can call `POST /api/view` for my current query or changed Entities.
6. As an HTTP-only caller, I want `MEDIA_UPDATE` id arrays in natural string order and only for Media types with changes, so that updates are deterministic and quiet when unchanged.
7. As an HTTP-only caller, I want a `SESSIONS_UPDATE` frame with a revision when playback sessions change, so that I can call `GET /api/sessions` when playback support lands.
8. As a socket client, I want update frames to be push-only notifications, so that I act by calling HTTP read routes or using my open Views.
9. As a socket client, I want every state publish and its frames to carry one shared revision, so that I can tell which frames belong together.
10. As a socket client, I want one writer per socket to keep frame order, with base update frames before View frames, so that I can apply state changes before View deltas derived from them.
11. As a socket client, I want `VIEW_REQUEST` to open a named View with `predicate`, `sequence`, `split`, and `branches`, so that I can query a View over the live state.
12. As a socket client, I want the `view` id to be a non-empty client-chosen string unique among open Views on my socket, so that I can name the grid and focus Views.
13. As a socket client, I want an open View id replacement to replace its request and last-sent state, so that changing a View request resets the delta base.
14. As a socket client, I want every valid `VIEW_REQUEST` to receive one complete `VIEW` frame, so that opening or replacing a View always gives a known state.
15. As a socket client, I want `VIEW` to carry `targets`, plus `trees` when `branches` is requested and `buckets` when `split` is requested, so that the response matches the View contract.
16. As a socket client, I want `VIEW_CLOSE` to remove an open View and its server state with no reply, so that closed Views release their slot and memory.
17. As a socket client, I want closing an id that is not open to be ignored and closing the socket to drop all open Views, so that cleanup is simple.
18. As a socket client, I want a 16-View cap per socket with `VIEW_ERROR` for a seventeenth open, so that one socket cannot hold unbounded server state.
19. As a socket client, I want replacing an open View to reuse its slot, so that view replacement does not consume cap space.
20. As a socket client, I want `VIEW_DELTA` to carry only sections that differ from my last-sent View document, so that small changes stay small.
21. As a socket client, I want a `targets` delta to replace the ordered target list and drop removed tree entries, so that membership and order changes apply cleanly.
22. As a socket client, I want a `trees` delta entry to replace or remove one target tree without touching other trees, so that one changed Entity sends one tree entry.
23. As a socket client, I want a `buckets` delta to replace the whole bucket section, so that bucket membership and nesting stay one consistent value.
24. As a socket client, I want empty delta sections to clear their section, so that empty views and empty buckets are representable.
25. As a socket client, I want the server to send a full `VIEW` when the encoded delta is not smaller, so that large changes do not cost more than a full View.
26. As a socket client, I want the server to recompute open Views after Entity index changes, Logic changes, and Reload, so that live Views stay current.
27. As a socket client, I want the server to compare against the last state sent on my socket, so that a skipped event still produces a correct next delta.
28. As a socket client, I want a reconnect to start with a fresh `INIT` and `VIEW_REQUEST` flow, so that stale connection state is never reused.
29. As a socket client, I want invalid JSON, non-object JSON, missing or non-string `type`, and unknown `type` to receive a generic `ERROR` with no `view` field, so that garbage frames have one clear reply.
30. As a socket client, I want invalid `VIEW_REQUEST` and `VIEW_CLOSE` frames to receive `VIEW_ERROR` with the view id when valid and a field-path message, so that I can fix the failing request.
31. As a socket client, I want failed frames to keep the socket and other open Views alive, and a failed replace to leave the existing View unchanged, so that one bad frame does not destroy session state.
32. As a socket client, I want a failed server-side View recomputation to send `VIEW_ERROR` and keep the last-sent state, so that an unreadable stored Lock does not send half a View.
33. As a socket client, I want a lagged broadcast receiver to close my socket with a clear reason, so that I reconnect and fetch current state instead of keeping stale data.
34. As a socket client, I want the server to dispatch client frames by exact `type`, so that no prefix typo is accepted as a View frame.
35. As a web app user, I want the grid View to be one `/ws` subscription, so that row and bucket changes arrive as deltas.
36. As a web app user, I want the focus drawer View to be a second subscription on the same socket, so that detail changes do not require a second connection.
37. As a web app user, I want the web stores to read `GET /api/init` after `CONFIG_UPDATE`, so that Presets, Actions, and snapshot data refresh from one HTTP route.
38. As a web app user, I want the web app to apply `VIEW` and `VIEW_DELTA` to the grid and focus Views instead of refetching on every event, so that updates are live and light.
39. As a web app user, I want the web app to close a View when its screen or drawer closes, so that open View slots are released.
40. As a web app user, I want a reconnect to rebuild open Views by sending `VIEW_REQUEST` again, so that the app recovers after a socket close.

## Implementation Decisions

- Use one `/ws` endpoint. All frames from `ws.md` use exact `type` dispatch. Client frames are `VIEW_REQUEST` and `VIEW_CLOSE`. Server frames are `INIT`, `CONFIG_UPDATE`, `MEDIA_UPDATE`, `SESSIONS_UPDATE`, `VIEW`, `VIEW_DELTA`, `VIEW_ERROR`, and `ERROR`.
- One server state revision is monotonic. Every committed state publish increases it. `INIT` carries the current revision. All frames from one publish carry the same revision. The revision source is shared with the snapshot from `facet-preset-split`.
- `INIT` uses the snapshot builder from `facet-preset-split` plus `type: "INIT"`. The server subscribes the socket before sending `INIT`. `INIT` is always the first frame.
- Update frames are push-only notifications. They carry no Entity bodies, no snapshot data, and no session payload. `MEDIA_UPDATE` carries `media_type`, `changed`, `removed`, and `revision`. `changed` and `removed` use natural string order and the frame is sent only when at least one id is present.
- `VIEW_REQUEST` opens or replaces a named View. The request uses the exact View shapes from `view.md`. `VIEW_CLOSE` accepts only `type` and `view`. A close for an id that is not open is ignored. A close frame sends no reply.
- Per-socket View state stores the last accepted request, the last-sent complete document, and the comparison base for the next delta. The socket allows 16 open Views. Replacing an open View keeps its slot. A seventeenth open fails with `VIEW_ERROR`.
- View recomputation runs on Entity index changes, Logic changes, and Reload. If the result equals the last-sent document, the server sends nothing. Otherwise the server builds the section delta and full View, compares encoded sizes, sends the smaller form, and stores the sent document as the new last-sent state.
- Delta rules follow `ws.md`: replace `targets`, merge `trees` entries with `null` removal, replace `buckets`, and treat empty present sections as clearing that section. `trees` and `buckets` exist only for Views whose request carried those fields.
- One writer task per socket keeps frame order. A state publish sends config updates, then media updates, then session updates, then View frames in open-view order. Each View's frames stay ordered relative to each other. There are no per-View sequence numbers or acks.
- Error handling follows exact dispatch. Malformed JSON, non-object JSON, missing or non-string `type`, and unknown `type` return `ERROR` with no `view` field. Validation errors on `VIEW_REQUEST` and `VIEW_CLOSE` return `VIEW_ERROR`, with `view` when the frame has a valid non-empty view string. Both error frames keep the socket open and do not affect other open Views.
- A server-side recomputation error for one open View sends `VIEW_ERROR` for that View and keeps its last-sent state. A later successful recomputation sends `VIEW` or `VIEW_DELTA`.
- Slow socket handling: the server broadcast channel keeps its bounded buffer. If the socket receiver reports lagged frames, the server closes that socket with a clear close reason. The client reconnects, receives a fresh `INIT`, calls HTTP read routes, and sends `VIEW_REQUEST` again for its Views.
- State changes from the server update path use the Update pass result to produce `MEDIA_UPDATE` ids and `CONFIG_UPDATE` when snapshot sections change. Reload and Reset produce the snapshot notification and any media changes their result requires. The server no longer serializes every socket's View frames as one shared prebuilt string.
- Remove the old `MEDIA_UPDATED` and `LOGIC_UPDATE` frames from the socket. Playback `MPD_STATUS` replacement and `SESSIONS_UPDATE` emission belong to `mpd-playback`; the socket protocol and ordering reserve the `SESSIONS_UPDATE` slot.
- Update the web app sync engine to own one socket and the View subscription lifecycle. Update the grid and focus stores to send `VIEW_REQUEST`, apply `VIEW` and `VIEW_DELTA`, and close Views when screens close. Update collection, Presets, Actions, and prewarmer stores to call `GET /api/init` on `CONFIG_UPDATE` and stop HTTP refetch on media or logic events.

## Testing Decisions

- Test through the daemon WebSocket integration seam: connect a real test client to `/ws`, send client frames, trigger Update passes, Reload, and Reset, and assert exact server frames, order, revisions, and state after reconnect. Existing daemon integration fixtures that start the server and its WebSocket routes are the prior art.
- Use the daemon HTTP seam together with `/ws` to prove that update notification frames lead a plain HTTP caller to current state through `/api/init` and `/api/view`.
- Use web app tests at the store and data-mapping seam for frame handling, `VIEW_REQUEST` lifecycle, delta application, `CONFIG_UPDATE` refetch, View close, and reconnect behavior. Existing web tests for collection, Presets, View data, and sync-style state are the prior art.
- Use focused server unit tests for delta construction and size comparison where the integration seam cannot force a specific encoded size cheaply. Test section rules for targets, trees including null removal, buckets replacement, and clearing a section. Existing View response tests are the prior art.
- Test error isolation with malformed frames, unknown frame types, invalid `VIEW_REQUEST`, invalid `VIEW_CLOSE`, a failed replace, a failed server recompute, and the 17th open View.
- Test frame ordering and shared revision with a publish that produces a config change, media changes, and open View changes together.
- Test reconnect and slow-socket close behavior. Assert that the reconnecting client gets a fresh `INIT` and rebuilds Views with `VIEW_REQUEST`.
- Test the web app path that a media or logic state event causes `VIEW_DELTA` application without an HTTP View refetch, while `CONFIG_UPDATE` causes one `GET /api/init` request.
- Tests assert external frames, HTTP calls, and rendered or stored data. Avoid tests that depend on private map layouts or internal helper names.

## Out of Scope

- Facet, Preset, Action, snapshot, View request, View response, and `/api/init` server behavior belong to `facet-preset-split`.
- MPD primitives, playback session state, `GET /api/sessions`, playback Actions, and `SESSIONS_UPDATE` emission belong to `mpd-playback`.
- Multi-client UI state sync, search and pagination, HTTP security, system control routes, and image routes are out of scope.
- A shared subscription across sockets, per-View sequence numbers, acknowledgements, resumable Views across connections, and a server timer are out of scope.
- Compatibility aliases for removed frames are out of scope.

## Further Notes

- Blocked by `facet-preset-split`.
- The spec is a work description. The target protocol lives in `design/ws.md`, with request and response shapes in `design/view.md` and the snapshot in `design/http.md`.
- `/code-review` reads this spec, the design, `CODING_STANDARDS.md`, and the diff. It does not read local tickets.
- If implementation shows that the design is unclear, contradictory, or impractical, stop and discuss with the user before editing design, this spec, or the code.
