# Cache Lua bytecode chunks in the Entity index

Logic evaluation and Actions need a fresh Lua value for each read of each Entity on every full pass. The direct JSON-to-Lua decoder from ADR-0002 removes the typed lock tree, but each pass still decodes the stored lock text and builds Lua tables again. The Entity index now keeps Lua bytecode per Entity: one full-lock chunk for Actions and one read chunk per distinct read declared for its Media type. A VM loads a chunk and calls it to get a fresh value. Bytecode is tied to the LuaJIT build, the GC64 mode and the word size, so it lives in RAM only and is never written to disk.

## Considered Options

- **Keep direct JSON-to-Lua on every pass:** this is ADR-0002 alone. It is simpler and has no bytecode cache to invalidate, but it repeats the decode and the Lua table build for every Entity on every reload, reset and startup pass.
- **Cache parsed typed Lock trees:** this avoids the decode but keeps more heap memory per Entity and needs a clone or a channel copy across threads.
- **Write bytecode to disk:** this would survive a restart, but the bytes are tied to one LuaJIT build, GC64 mode and word size. A build change makes them invalid.

## Consequences

- The direct JSON-to-Lua conversion stays where it is the right path, including the build of the chunks and any read that has no cached chunk.
- A changed Lock text replaces the full-lock chunk and every read chunk for that Entity. A reload that changes only a hook body keeps the read set and reuses the chunks. A reload that changes the read set adds chunks for new reads and drops removed ones.
- The chunks are immutable bytes and are safe to share across worker VMs. Each call builds a fresh Lua value, so a hook cannot poison another run.
- `EntityRecord` gains the full-lock chunk and the read chunks. The runtime lifecycle and evaluation rules live in `specs/logic-runtime`.
