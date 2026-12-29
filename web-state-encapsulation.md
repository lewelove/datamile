# web-state-encapsulation

design range: 0587ba3643f310cf6c7b55eae3d1a0dcfaba84ec..707be70b4e1679eace425560cb73b15cd2d9e827
Triage: ready-for-agent

This spec covers the web state encapsulation part of the range. The design
document for the web client is in `clients/web-app/`, and this change follows
the existing target with no design edit.

## Problem Statement

Two web state owners expose their mutable internals to every caller. The
library sync owner exposes the WebSocket field and a `send` method that accepts
an untyped payload. The prewarmer exposes the mutable pinned texture map.
Components and tests write those fields directly, so the owner cannot keep its
transport and cache invariants.

## Solution

Keep the WebSocket field, the pinned texture map, and the sync send details
private. Expose domain methods on each owner. `send` accepts the typed
WebSocket message union and serializes it inside the sync owner. Tests use
reset or attach methods on the owner instead of assigning private fields.

## User Stories

1. As a web maintainer, I want the sync owner to keep its WebSocket field
   private, so that connection state changes only through one owner.
2. As a web maintainer, I want sync `send` to take a typed WebSocket message, so
   that callers cannot send an arbitrary payload shape.
3. As a web maintainer, I want the prewarmer to keep its pinned texture map
   private, so that texture lifetime follows the prewarmer rules.
4. As a component author, I want a prewarmer method for the pinned texture
   lookup and cleanup that the album grid needs, so that the grid does not
   reach into the map.
5. As a test author, I want explicit reset and attach methods on the sync and
   prewarmer owners, so that tests do not mutate private fields.

## Implementation Decisions

- Make the sync WebSocket field private. Keep connection open, close, and
  reconnect steps inside the sync owner.
- Add explicit owner methods for test reset and socket attach. Tests use those
  methods instead of assigning the private field.
- Change sync `send` to accept the typed `WsMessage` union. Serialization to
  JSON text stays inside the sync owner.
- Make the prewarmer pinned texture map private. Add the methods the album grid
  needs for lookup and texture lifetime, and keep mutation inside the
  prewarmer.
- Update the view, prewarmer, and support fixtures to call the owner methods.
- Keep existing store rune behavior and update ordering unchanged.

## Testing Decisions

- Test sync `send` through the public method with a typed message and a fake
  WebSocket. Assert the sent text parses to the same typed message.
- Test the sync reset and attach methods at the public owner seam. Existing view
  tests that assigned the private field use these methods instead.
- Test the prewarmer lookup and lifetime methods through the public owner seam.
  Existing prewarmer tests that replaced the private map use the reset method
  instead.
- Keep tests in the existing web client suite (`bun run test:client`) and use
  the existing prewarmer and view tests as prior art.

## Out of Scope

- Typed parsing of inbound WebSocket text in one boundary function. That is the
  next boundary change and is not part of Band 1.
- Config merge and persisted state strict parsing.
- Changing message shapes or server wire contracts.
- Changing album grid rendering or prewarmer scheduling.

## Further Notes

- No design document changes in this range belong to this spec. It enforces
  `CODING_STANDARDS.md` on the web state owners.
- The web tests currently write `_ws`, `send`, and `pinnedTextures` directly.
  Update those tests with the new owner methods in the same change.
