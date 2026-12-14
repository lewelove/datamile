# Stream stored lock JSON straight into Lua for logic evaluation

Logic evaluation reads each entity's stored lock JSON and hands it to the Lua hooks as a table. The decode builds the Lua tables while the JSON parser walks the stored text. It does not build a typed `LockFile`, and it does not build a `serde_json::Value` tree in between.

The decoder is a hand-written `serde::DeserializeSeed` and `serde::Visitor` in `crates/datamile-domain/src/lock_json.rs`. This ADR overrides the rule against hand-written visitors. The rule exists to stop custom error text. This visitor exists to remove an intermediate tree, and it is the only way to reach Lua without that tree, because `mlua` has no JSON-string reader.

## Context

A full-index reload, reset, and startup pass evaluates logic for every entity. The typed path does four things per entity: parse the stored JSON into a typed lock tree, clone that tree into a channel message, serialize the tree into Lua tables, and drop the tree on the other thread. The typed tree also carries every track node and lyric, and no logic hook reads them.

A single-key envelope check is part of the job. The stored text is `{ "<media_type>": { ... } }`, and a hook must receive the inner entity, never the wrapper.

## Why this shape

The typed path does the JSON work twice: once into Rust structs, then once into Lua tables. The direct decode does it once, and it never allocates the typed tree or its clone. The result is one pass over the stored text and one set of Lua allocations.

The decode keeps the same values a hook saw through the typed path: text, whole numbers, floats, booleans, lists, nested objects, and absent `null` fields.

## Considered Options

- **Keep the typed parse and encode:** This keeps the existing code, but it does the JSON work twice and clones a tree that no hook fully reads.
- **Parse into `serde_json::Value` and call `lua.to_value`:** This is the representation ping-pong that the standards forbid. It also allocates a full untyped tree per entity.
- **Send `raw_json` to the Lua thread and parse the typed lock there:** This moves the same work to another thread. It does not remove any of it.
- **Move the typed lock through the channel instead of cloning it:** This removes the clone only and leaves the double pass.

## Consequences

- Logic evaluation has one entry point, `MediaVm::evaluate_logic_json(media_type, raw_json)`. It fails loudly on broken JSON, a wrong key, an empty envelope, a multi-key envelope, or an envelope value that is not an object.
- `LogicEngine` stays free of `mlua` and domain VM types. It hands out `(uid, media_type, Arc<str>)` inputs and applies typed results.
- A lock that is valid JSON but not a valid lock fails that entity alone. The reload logs it and keeps the rest of the index.
- The visitor does not normalize maps. The compiler writes normalized locks, so stored text from the compiler is already normalized. A hand-edited lock file can reach a hook without that normalization.
