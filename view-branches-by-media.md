# view-branches-by-media

design range: b4c73a617c0af1bc549340f58f732f96b91cc2ef..9f8508dac8e12c1de512352c2b04f273746fdc76
Triage: ready-for-agent

## Problem Statement

The View request `branches` currently accepts two forms: a universal list of paths applied to every target, or a map from Media type to paths. The universal form hides which Media types receive tree data. A cross-Media query projects the same branches for every selected Media type, including types the caller did not intend, and response shape and request shape do not match.

The web app uses the universal branch list for its row projection. Its tree data reads display values and metadata from `objects.info`, numeric and boolean fields from `tags`, and assumes empty maps in tree examples. The map-only branch contract and the new `info` Lock field require the web app and View docs to name the Media types they request and to read fields from the new owners. Tree null values also have no web display rule.

The target model has one `branches` request shape: a map keyed by declared Media type. The response `trees` map already has that shape. The web app builds its branch maps from the declared Media types in the snapshot, uses map values for every View, and reads display fields from tags, info, objects, images, and nodes with one null rule.

## Solution

Implement the map-only `branches` contract from the View, Wire, and Web app view design documents, and update the web app consumers to the new Lock fields and branch maps.

Every View request maps declared Media types to branch lists. An empty branch map requests no trees. A media branch value of an empty list requests the full Lock envelope, and a zero-step branch list requests the whole Entity object. Targets whose Media type is absent receive no tree entry. Validation order is fixed. View examples use real non-empty tree values with `info`.

The web app sends a grid branch map over all Media types in the snapshot, sends media-keyed branch maps for focus, queue, and covers, and uses empty maps when no target Media type applies. It reads `tags` as text, `info` for typed fields, keeps `objects` for structured JSON, displays tree null and absent fields as empty, includes `info` in the summary map, and sends disc numbers from track `info`.

## User Stories

1. As a View API caller, I want `branches` to be one object keyed by declared Media type, so that request and response trees have the same map shape.
2. As a View API caller, I want each branch value to be a list of structured `Steps` paths, so that locator strings are not accepted accidentally.
3. As a View API caller, I want `branches: {}` to request no trees and return an empty `trees` object, so that an explicit request has a defined empty result.
4. As a View API caller, I want a Media type absent from the branch map to receive no tree entry, so that a request bounds its payload.
5. As a View API caller, I want `{ "album": [] }` to return the full Lock envelope for album targets and `{ "album": [[]] }` to return the whole Entity object, so that the old empty-path meanings remain available inside the Media map.
6. As a View API caller, I want an empty `Steps` path inside a branch list to be a legal zero-step path that wins by prefix overlay, so that path overlay rules are complete.
7. As a View API caller, I want an undeclared Media key, a non-object `branches`, or a non-list branch value to fail before any Entity is read, so that request errors do not depend on stored Lock state.
8. As a View API caller, I want request validation to check JSON body shape, top-level keys, `predicate`, `sequence`, `split`, then `branches` in that order, so that the first error is deterministic when several fields are bad.
9. As a View API caller, I want branch keys checked in byte string order and each key checked as a declared Media type before its value list, so that errors inside `branches` are deterministic.
10. As a View API caller, I want branch overlay by shared prefix to keep prefix wins, absent keys absent, arrays at source length with null gaps, and empty arrays empty, so that projection behavior is stable under the new map shape.
11. As a WebSocket client, I want `VIEW_REQUEST`, `VIEW`, and `VIEW_DELTA` examples to use the Media-keyed branch map and `info` in projected trees, so that socket clients see the same contracts as HTTP callers.
12. As a web app user, I want the grid View to request its row branches for every Media type in the snapshot `media` list, so that the grid works for the declared universe.
13. As a web app user, I want the grid branch value for each Media type to be the four row branches `tags`, `info`, `images`, and `objects`, so that card fields and colors read from the projected tree.
14. As a web app user, I want the focus View to use an empty branch map when the drawer is closed and a single Media-keyed whole-entity branch when it is open, so that focus data stays a whole Entity object.
15. As a web app user, I want the queue View to request album whole-entity branches when `album` is declared and an empty branch map otherwise, so that the queue never sends an undeclared Media key.
16. As a web app user, I want the covers View to request the album image address branch when `album` is declared and an empty branch map otherwise, so that the prewarmer receives valid requests with no album Media type.
17. As a web app user, I want a focused Media type that disappears on `CONFIG_UPDATE` to close the drawer and switch the focus request to `predicate: false` with an empty branch map, so that revalidation never sends an undeclared Media key.
18. As a web app user, I want the queue request to drop its album branch when `album` is no longer declared, so that snapshot changes cannot create a 400 request.
19. As a web app user, I want tree entries to supply `tags`, `info`, `objects`, `images`, and `nodes`, so that the summary map carries all Entity data the views read.
20. As a web app user, I want grid cards to read title and artist from text tags, counts and durations from `info`, colors and other structured values from `objects`, and covers from `images`, so that every display field has one owner.
21. As a web app user, I want the drawer, track rows, queue panel, track panel, and now-playing helpers to read album and track numbers, totals, durations, and flags from `info`, so that no code depends on numeric or boolean tags.
22. As a web app user, I want the lyrics and instrumental display to read `tags` text and `info.instrumental`, so that track lyrics behavior follows the new field split.
23. As a web app user, I want a tree field value of `null` to display as empty, the same as an absent field, so that stored object nulls do not render as text.
24. As a web app user, I want playback disc and queue disc controls to send the track's `info.discnumber` value as a string option, so that Action payloads match the track info owner.
25. As a web app user, I want queue and focus Entity data to join to accepted trees by owner `(media, id)`, so that queue rows keep their Entity metadata when trees update.
26. As a web app user, I want a View with an absent field or a missing tree entry to fall back to empty display fields rather than stale data, so that View updates stay truthful.
27. As a web app type maintainer, I want request `branches` to be a Media-keyed map only, so that the union of list and map forms disappears from client types.
28. As a web app type maintainer, I want tag values to be text or string lists and info values to have the target typed shape, so that display code no longer coerces mixed scalar tags.
29. As a web app type maintainer, I want tree and object types to include `info` and allow stored object nulls, so that client types match the Lock contract.
30. As a web app test maintainer, I want fixtures and tests to use map branches, `info` fields, scalar text tags, and stored null values, so that tests assert the target behavior.
31. As a View API test maintainer, I want existing branch projection tests updated to map-only requests and new tests for empty maps, invalid branch values, declared-key checks, and deterministic error order.
32. As a maintainer, I want generated web API and View docs to show Media-keyed branches and `info` tree examples, so that users see no universal-list form.

## Implementation Decisions

- Change the Rust View request parser and branch projection owner to accept only an object map from Media type to branch list. Remove the universal branch-list variant. Keep branch steps structured only. Keep overlay, absent-key, array-gap, and full-envelope/whole-entity rules under the Media map.
- Define `trees` presence by the presence of `branches`: absent request field means no `trees`; present empty map or any map means a `trees` section with entries for targets whose Media type has a branch. Update HTTP and WebSocket request validation errors and order.
- Update View request validation to check body shape, top-level keys, predicate, sequence, split, and branches in that order. Check branch map keys in byte string order and check a declared Media type before the branch value. Reject non-object branches, non-list branch values, malformed Steps, and unknown Media keys before reading stored Locks.
- Update web app View request builders: grid branches map over the snapshot `media` list with the four row paths for each entry; focus closed requests an empty map, focus open requests the focused Media type with a zero-step branch; queue requests the album media with a zero-step branch when `album` is declared and an empty map otherwise; covers requests the album media image address branch when `album` is declared and an empty map otherwise.
- Update web app request lifecycle and snapshot revalidation to rebuild branch maps on `CONFIG_UPDATE` and never retain a branch key for a removed Media type.
- Update web app row branches and types: remove the branches union; include `info` in request branches and tree/object types; update tag value types to text or string lists; add info types for album and track fields used by display; allow stored null in tree values.
- Update web app data readers and components: remove `objects.info` reads and use `info` on the tree/object owner; read counts, totals, durations, flags, encoding, and track/disc numbers from `info`; keep text tags on `tags`; keep structured colors and other arbitrary data on `objects`; display `null` tree fields as empty; include `info` in the summary map and summary ranking.
- Update web playback payloads and track reading to use `info.discnumber` and the other info fields. Keep queue/focus joins by owner `(media, id)` and existing View IDs.
- Update View and tree examples to use real non-empty values with `info` and no empty projected objects. Update Request/Response examples in View and WebSocket contracts.
- Remove the universal branch-list form from types, request builders, tests, and generated web docs. Do not add a compatibility branch that accepts both forms.
- This spec covers View branches, View validation order, wire request/tree examples, and web app consumers and types. It depends on the `Info` field and text-only `Tags` model from the value spec; the path spec is independent.

## Testing Decisions

- Test external contracts through request/response shapes, View errors, projected tree JSON, WebSocket frames, and web app request bodies/rendered display fields. Do not assert internal parser helpers or component implementation details.
- Rust logic tests cover: map-only branch acceptance; rejection of universal-list/non-list/unknown Media keys; empty map producing empty trees; Media-keyed full-envelope and whole-Entity branches; empty Steps inside a branch list; overlay and prefix behavior; absent keys and array gaps; validation first-error order across request fields and branch keys; stored Lock read errors mapping to `CorruptLock`.
- Integration and WebSocket protocol tests cover HTTP `POST /api/view` and `VIEW_REQUEST`/`VIEW`/`VIEW_DELTA` with map branches, empty maps, `info` tree values, and invalid branch errors. Update prior branch tests that pass the old list form.
- Web app unit tests cover request builders and revalidation: grid branch map from snapshot media, focus/queue/covers branch maps, empty maps when a Media type is gone, no stale branch key after config update, request recomposition rules, and covers ordering/prewarmer behavior.
- Web app data tests cover card/panel/drawer/track/now-playing readers with `tags` text, `info` numbers and booleans, `objects` colors, `null` tree values, absent fields, and queue/focus owner joins. Update fixtures that use `objects.info`, numeric or boolean tags, or universal branch lists.
- Client rune tests cover reactive View state after response and snapshot updates where existing tests cover the client runtime. Keep tests scoped to Rust view/logic/server integration tests and web app library/module tests.
- Prior art is the existing View branch and tree integration suite, WebSocket protocol tests, and web tests for presets, View documents, summary map, prewarmer, actions, and player state.

## Out of Scope

- Lock value rules, Info field definitions, compile computed fields, declaration methods, and Lock error identifier definitions. The value/compile spec owns these.
- Path admission, execution working directories, image source paths, and Lock path validation. The path spec owns these.
- Changes to predicate grammar, sequence orders, split bucket semantics, target identity, or View cost model.
- Playback session frame/session object contracts and MPD service behavior.
- Backward compatibility for the universal branch list form, old `objects.info` reads, or numeric/boolean tags in web helpers.
- New web screens or layout, styling, keyboard shortcuts, or saved UI state changes.

## Further Notes

- This spec and the value and path specs share the design range above. The value spec must land before web/info consumer changes are complete; branch-map changes are independent of the path spec.
- The landing commit updates `GLOSSARY.md` for View branch language if needed, generated web docs for View/WebSocket requests and tree examples, and web app tests/fixtures. It removes old `objects.info` and numeric-tag reads from client code and docs.
- If implementation finds a conflict between this spec and the design, stop and reopen design before editing code or this spec.
