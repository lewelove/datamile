# Coding Standards

## Architecture & Layered Boundaries

- **Deep modules with clear seams:** A crate or module must encapsulate substantial complexity behind a small, self-evident public interface. Avoid shallow pass-through wrappers, single-function crates, and monolithic structs that bundle unrelated indices, caches, or state stores.
- **Strict acyclic layering:** Organize crates and modules into a strict directed acyclic hierarchy where each layer only communicates with its immediate neighbor directly below it. Never punch holes through layers (e.g., controllers or UI components must never directly call database queries, raw hardware drivers, or low-level network clients; always route through the intermediate service layer), and lower layers must never import, mutate, or construct payloads on behalf of upper layers.
- **Program to levels of abstraction:** Lower-level mechanics (e.g., raw hardware I/O, sector parsing, direct socket streams) must be encapsulated in a dedicated concrete driver or abstraction module. Expose clean, high-level domain APIs to the rest of the application so calling code works with domain concepts, not raw implementation details.
- **No speculative polymorphism:** Do not introduce a `trait`, trait object (`dyn Trait`), or boxed trait future when only one production implementation exists. Use concrete types and direct calls until a second real implementation justifies the abstraction.
- **Single boundary crossing:** Parse external or unstructured inputs once at the boundary into strongly typed structs and enums. Never pass untyped dynamic value trees through intermediate logic, and never serialize a typed structure only to re-parse it immediately downstream.
- **Encapsulated state and synchronization:** Never expose raw synchronization primitives (`Mutex`, `RwLock`) as `pub` fields across module or crate boundaries. Expose domain methods that own their locking discipline.
- **Explicit runtime configuration:** Pass runtime configuration and context explicitly as parameters rather than storing them in hidden global statics (`OnceLock`, mutable `LazyLock`, or thread/runtime-global registries).
- **Process lifetime belongs to entrypoints:** Never call `std::process::exit` inside library crates. Return typed errors or explicit outcomes so only binary entrypoints decide process exit status.

## Anti-Accretion & Visibility

- **Minimum visibility by default:** Every module, item, and struct field starts private. Use `pub(crate)` for internal sharing within a crate, and only mark items `pub` at the crate root when a downstream crate actually consumes them. Keeping internal items non-`pub` allows the compiler's `dead_code` lint to catch accretion automatically.
- **Delete with the replacement:** When a new implementation supersedes an older mechanism, remove the obsolete functions, types, tests, and dependency declarations in the same change.
- **No test-only public APIs:** Never keep an unused `pub` function alive solely because a unit test calls it. In-crate unit tests can verify internal (`pub(crate)` or private) logic directly; if production has no callers, remove both the symbol and its dedicated tests.
- **Zero orphaned dependencies:** Every entry in `[dependencies]` and `[dev-dependencies]` in `Cargo.toml` must be actively used. Remove unused crate dependencies immediately when refactoring.
- **Fail fast without silent guesses:** Never invent silent fallbacks or default values to mask missing required inputs or broken invariants. Fail fast by returning explicit, contextual `Result` errors naming the offending input or path.
- **Scoped minimal diffs:** Don't touch blocks of code unrelated to the feature or fix you implement. As much as possible, minimize the number of changed lines.

## Naming, Types & Literals

- **Self-documenting function names:** Use descriptive, self-documenting function names that make clear what the function does from the name alone. Longer names are encouraged whenever they guarantee immediate understanding on first read; avoid vague verbs (`process`, `handle`, `manage`, `do_work`).
- **No `get_` prefix on accessors:** Name getter methods and functions after the value they return rather than prefixing with `get_`.
- **Enums over booleans:** Use descriptive `enum` types instead of booleans (`bool`) for function parameters.
- **No magic numbers or strings:** Avoid magic numbers and strings by extracting recurring or meaningful values into descriptive constants (`const`) or enums. Keep self-explanatory, one-off values inline to avoid clutter, and if a value comes from a spec (e.g., HTTP 200 OK), use a constant regardless.

## Control Flow & Lints

- **Flat control flow:** Reduce code indentation and avoid the Arrow Anti-Pattern. Leverage guard clauses, early return, and `continue`.
- **Always brace blocks:** Always use `{}`, even on one-line `if` statements in languages where braces are optional.
- **Visual breathing room:** Let the reader of the code breathe by adding empty lines between logical blocks of code.
- **Enforced size and complexity bounds:** Respect the function line-count and cognitive-complexity bounds by decomposing multi-phase functions into cohesive helpers along natural abstraction boundaries.
- **Justified `#[allow]` attributes only:** Always document `#[allow]` blocks with a `reason`. Use them only if a genuine reason exists (such as a single-level exhaustive `match` mapping table)—no exceptions.
- **No `unwrap` in production:** Propagate errors with `?` or use `.expect("invariant")` only when failure is logically impossible. Never use `.unwrap()` outside tests.

## Documentation & Inline Comment

- **Mandatory `/simple-english` skill:** Load and apply the `/simple-english` skill before writing or editing any inline documentation (`///`, `//!`) or inline code comments. No exceptions.
- **Explain *why*, never *what*:** Add a small, to-the-point comment to explain *why* the block does what it does (invariants, ordering constraints, edge cases), and use examples when possible. Never narrate syntax.
- **Concise test documentation:** Always document tests with a concise `///` doc comment stating the invariant or failure mode being verified, rather than restating the test name. Be concise and to the point.
- **No comments on untouched code:** Don't add comments or docstrings to a block of code you did not create or modify.

## Testing & Verification

- **Separate unit tests from fixture and E2E tests:** Keep in-crate unit tests (`#[cfg(test)]`) fast, pure, and self-contained—no shared binary fixtures, no relative cross-crate fixture paths, and no mocking of upper-layer state. Place multi-crate integration tests, binary E2E tests, and shared test fixtures in dedicated test crates that exercise real public entrypoints.
- **Dedicated test files:** Keep Rust tests in files or modules dedicated to them (`tests.rs` or `tests/`) rather than mixing test code into production source files.
- **Test-first bug fixes:** If a bug is found while you are working, or the prompt itself indicates that a bug is being fixed, don't write the fix right away. First write the test, observe it failing, then write the fix, and then observe the test passing.
