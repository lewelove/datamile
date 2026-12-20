# Implementation: location-uniqueness

## Ticket #1: absolute Node paths

### Compiler

`crates/datamile-domain/src/lua_bridge.rs`, `node_location`:

- Canonicalize the selected target as it does now.
- Store `canonical.to_string_lossy()` as `location.path` for a file and for a
  dir.
- Call `record_dependency` only when `!canonical.starts_with(&root_canon)`.
- Remove the `strip_prefix` branch that wrote a relative path.

Image source paths in `crates/datamile-domain/src/compiler.rs` are not
Locations. They stay as they are.

### Lock parser

`crates/datamile-lock/src/error.rs` adds one variant:

```rust
#[error("Lock '{media_type}' entity '{id}' has relative node path '{}'; recompile the lock", path.display())]
RelativeNodeLocation {
    media_type: String,
    id: String,
    path: PathBuf,
}
```

`crates/datamile-lock/src/entity.rs` adds
`EntityLock::relative_node_path(&self) -> Option<&Path>`. It walks `nodes`
recursively and returns the first `Location` path that is not absolute.

`crates/datamile-lock/src/lock_file.rs` `from_json_str` calls it after the
media-type check and returns the new error with the media type and entity id.

### Fixtures

Every test fixture lock with a relative node Location path must use an absolute
path. The usual shape is `/lib/<entity>/<file>`.

### CLI compile test

The compile test asserts that a node inside the root and a node outside the root
both store a canonical absolute path, and that the outside node still records a
dependency.

## Ticket #2: one owner per Media type and the derived owner lookup

### Ingest

`crates/datamile-domain/src/ingest.rs`:

- `LocationOwner { path: PathBuf, steps: Steps, is_file: bool }` lives in
  `datamile-logic`.
- `WalkCtx` collects the entity root owner (`steps: []`) and one owner for every
  Node with a `Location` of kind file or dir. The steps are
  `["nodes", name, index + 1, ...]` from the root. Every path is canonicalized
  at ingest, so two spellings of one file compare equal.
- `EntityRecord` gains `locations: Vec<LocationOwner>` and drops `playable_uris`.
- Remove `PlayableLookupItem`, `PlayableMeta` and `ParsedEntity.playables`.

### Index

`crates/datamile-logic/src/engine.rs`:

- `OwnerTarget { media: String, id: String, steps: Steps }`.
- `path_owners: HashMap<PathBuf, Vec<OwnerTarget>>` derived from
  `EntityRecord.locations`.
- `upsert_entity` checks every location of the new entity against the other
  owners in the same media type. A duplicate returns a `PathConflict` error
  naming the media type, the path and both targets. The engine is unchanged on
  error.
- `remove_entity_by_id` drops the entity's owners.
- Remove `playable_lookup` and `forget_playable_owner`.
- Owners are sorted by `(media, id, steps)`.

The incremental Update pass, `rebuild_index` and startup run on a clone or a
fresh `LogicEngine` and swap it in only after every entity is accepted. A path
conflict fails the pass and keeps the previous index. Other upsert errors stay
per-entity refusals.

### Server

`crates/datamile-server/src/state.rs`: replace `playable_owners` with
`path_owners(&[&Path]) -> Vec<Vec<OwnerTarget>>` keyed by the absolute path.

`crates/datamile-server/src/mpd_bridge.rs`: remove `album_owner`. Join the MPD
URI with `music_directory` to get the absolute path, look up the owners, and put
`owners` in the queue item and the status frame.

`interfaces/web-app/src/types.ts`, `library/nowPlaying.ts` and
`modules/player.svelte.ts`: read `owners` and pick the `album` owner on the
client.

### Tests

- Index tests for a duplicate node path, a node path equal to an entity root, a
  duplicate across two media types, and the previous index staying active.
- Owner list sorted, one per media type, an unknown path empty, a node owner
  with steps and a root owner without steps.
- The MPD frame carries owners and no album preference.
