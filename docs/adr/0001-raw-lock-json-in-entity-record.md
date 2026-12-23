# Keep raw lock JSON strings in EntityRecord

Logic evaluation now decodes the stored text straight into Lua. See ADR-0002 for that decision.

Each compiled entity keeps its verbatim lock JSON as `raw_json` (`Arc<str>`) inside `EntityRecord`. We keep the text and parse it again only when the entity's tree is projected. We do not keep parsed `LockFile` trees in memory, and we do not read lock files from disk for each HTTP request.

A library of 1,000 albums with full track and lyrics nodes holds thousands of nested `BTreeMap`, `Vec`, and `String` values after parsing. That adds roughly 50 to 80 MB of idle memory on top of the stored strings. The stored bytes also let `GET /api/media/{type}/{*id}` answer with no serialization step.

## Considered Options

- **Hold parsed `Arc<LockFile>` in `EntityRecord`:** This avoids parsing again during tree projection. It multiplies the heap allocations per entity and forces a serialization step on every full-entity HTTP fetch.
- **Serve `GET /api/media/{type}/{*id}` from disk only:** This drops `raw_json` from memory. It ties read latency and reload re-evaluation to thousands of filesystem reads. It also weakens the in-memory snapshot during concurrent updates.

## Consequences

- `EntityRecord` holds two JSON strings per entity at rest: `raw_json` (the verbatim lock) and `dict_raw` (the entity surface). Both stay strings, and neither is stored as a parsed AST. Auxiliary lookups (`LocationOwner`, `EvaluatedEntity`) must stay typed and compact. They must not clone `NodeLock` tags or `serde_json::Value` trees next to those strings.
- Config reload keeps existing Read chunks and builds only missing chunks. Tree projection parses `raw_json` one entity at a time. The CPU and heap cost is transient, so idle memory stays low.
