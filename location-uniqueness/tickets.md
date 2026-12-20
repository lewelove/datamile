# Tickets: location-uniqueness

## #1: [x] Absolute Node paths in compile and the lock parser

Scope: The compiler writes a canonical absolute path for every Node Location
inside and outside the Entity dir. The lock parser rejects a relative Node
Location path with an error that names the media type, the entity id and the
path, and says to recompile. The CLI compile test asserts both inside and
outside nodes are absolute.

Blocked by: None (can start immediately)

Implement: `specs/location-uniqueness/implement.md`.

TDD tests:
- a compiled node inside the entity dir stores a canonical absolute path
- a compiled node outside the entity dir stores a canonical absolute path and keeps its dependency
- a symlinked node stores the canonical target path
- a lock with a relative node path fails with an error naming the media type, id and path
- the CLI compile test asserts absolute node paths

Acceptance criteria:
- [ ] every non-virtual Node Location in a written Lock is an absolute canonical path
- [ ] a relative Node Location path fails the lock parse with a recompile hint
- [ ] outside targets still record a hot-reload dependency
- [ ] existing fixtures use absolute node paths
- [ ] datamile-lock and the compile tests pass

## #2: [x] One owner per Media type and the derived owner lookup

Scope: The Entity index rejects two non-virtual Locations on the same canonical
path in one Media type, across Entity roots and Nodes. A failed check keeps the
previous index. The index derives a path-to-owners lookup sorted by media type,
id and steps. The Playable lookup and the album-owner fallback leave the server,
and the playback state frame carries all owners.

Blocked by: #1, locator #1

Implement: `specs/location-uniqueness/implement.md`.

TDD tests:
- a duplicate node path in one media type fails with both targets named
- a node path equal to an entity root in one media type fails
- the same path in two media types succeeds
- a failed index pass keeps the previous index active
- the owner list has one entry per media type and an unknown path has none
- a node owner carries its steps and an entity root owner omits steps
- the playback state frame carries owners and no album-owner preference

Acceptance criteria:
- [ ] the uniqueness check runs on scan, compile ingest, reset and reload
- [ ] a duplicate error names the media type, path and both targets
- [ ] the derived owner lookup is sorted by media type, id and steps
- [ ] the Playable lookup and album-owner fallback are gone
- [ ] the owner list is observed through the playback state frame
