# Stream stored lock JSON straight into Lua bytecode chunks

Logic evaluation reads each Entity's stored Lock JSON into Lua values. The
decoder walks the stored text once and writes Lua source for the full-lock
chunk and every requested read chunk. It compiles each source string to Lua
bytecode. It does not build a typed `LockFile`, and it does not build a
`serde_json::Value` tree in between.

The decoder is a hand-written `serde::DeserializeSeed` and `serde::Visitor` in
`crates/datamile-domain/src/bytecode.rs`. This ADR overrides the rule against
hand-written visitors. The rule exists to stop custom error text. This visitor
exists to remove an intermediate tree and to capture several read paths in one
pass. `mlua` has no JSON-string reader, and the Lock text must produce bytecode
without a JSON value tree.

## Context

A full-index configuration reload and a startup pass evaluate logic for every
Entity.
The typed path does the JSON work twice: once into Rust structs, then once into
Lua tables. The bytecode path walks the stored text once and produces immutable
chunks that every worker VM can load.

A single-key envelope check is part of the job. The stored text is
`{ "<media_type>": { ... } }`. The full-lock chunk returns that envelope. A read
chunk returns the value at one read path inside the Entity, or `nil` when the
path does not land. A hook receives only the value for its read, never the whole
Lock tree or the chunk itself.

## Why this shape

The typed path allocates a typed lock tree and clones it across threads. The
bytecode path never allocates the typed tree or its clone. One pass over the
stored text produces the full-lock source and all read-chunk sources. The VM
loads a chunk and calls it to get a fresh value.

The emitted Lua keeps the same values a hook saw through the typed path: text,
whole numbers, floats, booleans, lists, nested objects, and absent `null`
fields. Object keys with `null` are omitted. Array items with `null` are
dropped, so later items move up.

## Considered Options

- **Keep the typed parse and encode:** This keeps the existing code, but it
  does the JSON work twice and clones a tree that no hook fully reads.
- **Parse into `serde_json::Value` and call `lua.to_value`:** This is the
  representation ping-pong that the standards forbid. It also allocates a full
  untyped tree per Entity.
- **Send the Lock text to the Lua thread and parse it there:** This moves the
  same work to another thread. It does not remove any of it.
- **Write bytecode to disk:** Bytecode is tied to the LuaJIT build, the GC64
  mode, and the word size, so it lives in RAM only.

## Consequences

- Chunk building fails loudly on broken JSON, a wrong key, an empty envelope, a
  multi-key envelope, or an envelope value that is not an object.
- A chunk is a pure function of the Lock text and, for a read chunk, its read
  path. `LogicEngine` stores the chunks and hands out read chunk handles with
  no JSON work. It stays free of `mlua` and domain VM types.
- A malformed chunk fails that Entity loudly. A reload logs the failure and
  keeps the rest of the index.
- The visitor does not normalize maps. The compiler writes normalized locks, so
  stored text from the compiler is already normalized. A hand-edited lock file
  can reach a hook without that normalization.
