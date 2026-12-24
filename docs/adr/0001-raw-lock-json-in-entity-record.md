# Keep raw lock JSON strings in EntityRecord

Logic evaluation decodes the stored text straight into Lua. See ADR-0002 for
that decision.

Each compiled entity keeps its verbatim lock JSON as `raw_json` (`Arc<str>`)
inside `EntityRecord`. A View projects the entity's tree by parsing that stored
text. The index holds only the text, and every HTTP request reads from the
index.

A library of 1,000 albums with full track and lyrics nodes holds thousands of
nested `BTreeMap`, `Vec`, and `String` values after parsing. That adds roughly
50 to 80 MB of idle memory on top of the stored strings. The stored bytes also
let `POST /api/view` project a tree from memory without reading lock files from
disk.

## Considered Options

- **Hold parsed `Arc<LockFile>` in `EntityRecord`:** This avoids parsing again
  during tree projection. It multiplies the heap allocations per entity and
  forces a serialization step on every full-entity View.
- **Read lock files from disk for each View tree projection:** This drops
  `raw_json` from memory. It ties read latency and reload re-evaluation to
  thousands of filesystem reads. It also weakens the in-memory snapshot during
  concurrent updates.

## Consequences

- `EntityRecord` holds one JSON string per entity at rest: `raw_json` (the
  verbatim lock). The string stays plain text. Auxiliary lookups
  (`LocationOwner`, `EvaluatedEntity`) stay typed and compact and sit beside the
  raw lock string in the index.
- Config reload keeps existing Read chunks and builds only missing chunks.
  Tree projection parses `raw_json` one entity at a time. The CPU and heap cost
  is transient, so idle memory stays low.
