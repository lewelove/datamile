# Coding Standards

## Mandatory at Code Review

Every standard and No-Go pattern in this document is **mandatory at code review**, including automated `/code-review` passes. Static lints catch only a subset of structural rot; any violation must **reject the code until fixed**.

Treat ADRs as coding standard overrides. Read `docs/adr/` before you reject a violation. A rule that an ADR in `docs/adr/` overrides is not a violation.

## Architecture & Layered Boundaries

- **Deep modules with clear seams:** A crate or module must encapsulate substantial complexity behind a small, self-evident public interface. Avoid shallow pass-through wrappers, single-function crates, and monolithic structs that bundle unrelated indices, caches, or state stores.
- **Strict acyclic layering:** Organize crates and modules into a strict directed acyclic hierarchy where each layer only communicates with its immediate neighbor directly below it. Never punch holes through layers, and lower layers must never import, mutate, or construct payloads on behalf of upper layers.
- **Program to levels of abstraction:** Lower-level mechanics (raw I/O, binary parsing, network/socket streams, Lua FFI) must be encapsulated in dedicated concrete modules. Expose clean, high-level domain APIs to the rest of the application so calling code works with domain concepts, not raw implementation details.
- **Single boundary crossing:** Parse external or unstructured inputs once at the boundary into strongly typed structs and enums, pass those domain types across internal layers, and serialize once at the exit boundary.
- **Encapsulated state and synchronization:** Never expose raw synchronization primitives (`Mutex`, `RwLock`) as `pub` fields across module or crate boundaries. Expose domain methods that own their locking discipline, respect async/blocking boundaries, and propagate lock failures.

## Anti-Accretion & Visibility

- **Minimum visibility by default:** Every module, item, and struct field starts private. Use `pub(crate)` for internal sharing within a crate, and only mark items `pub` at the crate root when a downstream crate actually consumes them. Keeping internal items non-`pub` allows the compiler's `dead_code` lint to catch accretion automatically.
- **Delete with the replacement:** When a new implementation supersedes an older mechanism, remove the obsolete functions, types, tests, and dependency declarations in the same change.
- **No test-only public APIs:** Never keep an unused `pub` function alive solely because a unit test calls it. In-crate unit tests can verify internal (`pub(crate)` or private) logic directly; if production has no callers, remove both the symbol and its dedicated tests.
- **Zero orphaned dependencies:** Every entry in `[dependencies]` and `[dev-dependencies]` in `Cargo.toml` must be actively used. Remove unused crate dependencies immediately when refactoring.
- **Net subtraction on refactors:** Judge cleanup and typing refactors against `diff --stat`: reject changes that grow production code by replacing direct logic with trait machinery, micro-files, or extra internal DTO layers.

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
- **Justified `#[allow]` attributes only:** Document every `#[allow]` with `reason = "..."`. Never suppress complexity, argument-count, or line-count bounds to avoid decomposition.
- **No `unwrap` or silent error evasion in production:** Propagate errors with `?`, or use `.expect("invariant")` only when failure is logically impossible. Never use `.unwrap()` outside tests, and never silence fallible results.

## Documentation & Inline Comments

- **Mandatory `/simple-english` skill:** Load and apply the `/simple-english` skill before writing or editing any inline documentation (`///`, `//!`) or inline code comments. No exceptions.
- **Oxford comma in lists:** Put a comma before the final `and` or `or` in a list of three or more items.
- **Optimize for cold-reader understanding, not brevity:** Do not sacrifice clarity or omit important context just to keep a comment short—`/simple-english` already keeps the wording clean and direct. Write enough for a developer opening the file cold to understand the mental model on first read.
- **Explain intent, invariants, and examples:** Explain *why* a block exists, any ordering or locking invariants (including what breaks if the order changes), and non-obvious edge cases. Include concrete input/output or failure examples whenever behavior is not obvious at a glance.
- **Skip redundant narration:** Do not add `///` comments to self-evident private helpers, constants, or enum variants whose name and value already tell the whole story, and state shared invariants once at their owning type rather than repeating them on every helper.
- **No transient facts from a conversation:** Do not put benchmark numbers, timings, counts from one machine, or other facts that came from a chat or a one-off run into source comments, documentation, or commit messages. They go stale and they explain nothing about the code. State the invariant or the reason instead. Keep measurements in a benchmark report or in the issue that asked for the change.
- **Full test documentation:** Document every test with a `///` doc comment explaining the scenario, the invariant under test, and the failure mode it catches, rather than restating the test name.
- **Never name negative space:** Comments, inline docs, user docs, ADRs, and `design/` describe the thing that exists in the present or target model. Define each thing by what it is: purpose, shape, inputs, outputs, invariants, and behavior. Do not define it by what it lacks, what it replaced, or what it is not.
  - State allowed fields, keys, and values with a closed table or schema. State the validator result for anything outside it, for example "Any other key fails the configuration load." State absence through the schema, for example "A field appears on the wire exactly when the declaration contains it."
  - State concrete computed results and validation behavior as positive rules. A negation is allowed only when it names the computed result itself, for example "a known Media type with an unknown id selects nothing" or "the `not` leaf computes the complement inside `U`."
  - Use RFC 2119 and RFC 8174 keywords (`MUST`, `MUST NOT`, `REQUIRED`, `SHALL`, `SHOULD`, `MAY`) only for testable requirements on the system or protocol. Prefer a positive required behavior. Use `MUST NOT` only for a real prohibition that has no positive form.
  - Put removal and replacement history in the commit message, changelog, release note, or change spec. Put unmodeled areas only in the coverage map in `design/README.md`, not in domain design documents.
- **Write what a thing is before anything else:** A design document, user doc, or comment starts from the concrete definition. Give the subject, its shape, its fields, what it reads, what it writes, and its invariants. Then remove any sentence whose only job is to exclude another state or repeat another owner's boundary. Specs are work descriptions and may name the current code and the fields, routes, or behavior that the change removes.
- **Keep references inside their layer:** Source comments and doc comments reference only other code symbols. User docs, ADRs, and design documents may cross-reference other user docs, ADRs, and design files.

## Testing & Verification

- **Never write tests for negative space:** When a route, function, file, helper, frame, or field is removed, delete its tests in the same change. Do not add tests that prove the removed thing is absent, such as a removed route answering `404`, a removed helper having no callers, or a removed frame never being sent. Tests describe the current model and its required behavior.
- **Separate unit tests from fixture and E2E tests:** Keep in-crate unit tests (`#[cfg(test)]`) fast, pure, and self-contained—no shared binary fixtures, no relative cross-crate fixture paths, and no mocking of upper-layer state. Place multi-crate integration tests, binary E2E tests, and shared fixtures in dedicated test crates that exercise real public entrypoints.
- **Event-based test waits:** Synchronize a test on an observable contract event, frame, reply, process exit, or explicit test gate. A deadline can bound a positive wait, and a poll interval can live inside one bounded wait helper. Do not use a sleep, quiet period, or timeout to prove absence, ordering, or that work is pending. To prove those claims, wait for a later sentinel event or an explicit gate, then assert the order.
- **Dedicated test files:** Keep Rust tests in files or modules dedicated to them (`tests.rs` or `tests/`) rather than mixing test code into production source files.
- **Test-first bug fixes:** If a bug is found while you are working, or the prompt itself indicates that a bug is being fixed, don't write the fix right away. First write the test, observe it failing, then write the fix, and then observe the test passing.
- **Behavior over structural mirrors:** Pure file moves, module splits, and dead-code deletions rely on existing integration/E2E suites instead of adding synthetic tests for CLI flags, derive macros, or pass-through wrappers.

## No-Go Rust Patterns

1. **Single-implementation traits and owned type erasure (`trait`, `dyn Trait`, `Pin<Box<dyn Future>>`)**
   - *Avoid:* A trait with one production implementation, a trait object stored in a struct or collection, or a boxed future that erases one concrete type. These add an indirection layer and hide ownership from a cold reader.
   - *Use instead:* Direct calls on concrete types, concrete fields, or `match` over a closed `enum`. Introduce a trait only when multiple real implementations exist and a caller chooses between them at runtime.

2. **Process termination (`std::process::exit`)**
   - *Avoid:* Calling `std::process::exit` in libraries or ordinary binary code, or terminating the process to report a recoverable input error or I/O error.
   - *Use instead:* Propagate typed `Result` errors or return `ExitCode` from `main`. The shared lock guard is the one library owner that stops the process with status 1 when a panic occurs while its guard is alive.

3. **Hidden global and ambient state (`OnceLock`, `static mut`, global registries)**
   - *Avoid:* Mutable or lazily initialized process-wide singletons that hide runtime dependencies from function signatures.
   - *Use instead:* Pass configuration, paths, and handles explicitly as arguments or struct fields. *(Plain immutable `static` data and stateless `LazyLock<Regex>` constants are permitted.)*

4. **Runtime borrow traps, lock soup, and poisoned-lock recovery (`RefCell`, `PoisonError::into_inner`)**
   - *Avoid:* `RefCell`/`UnsafeCell` runtime borrow checking, holding blocking locks (`std::sync::Mutex`/`RwLock`) across `.await`, mixing sync and async locks on the same state, discarding lock poison via `.unwrap_or_else(PoisonError::into_inner)`, catching a panic while a lock guard is alive and continuing with suspect shared state.
   - *Use instead:* Pass `&mut` borrows or owned values, keep locks private to a single owning struct, and drop blocking locks before `.await` or `spawn_blocking`. Acquire every long-lived daemon std lock through the shared lock guard in `datamile-fs`. A command-local std lock that pairs with `Condvar` can use its raw guard with an `expect` that names the lock. A panic while a lock guard is alive stops the process. A panic in a task with no lock guard unwinds to the task boundary and fails that task. Domain error types carry only operational failures.

5. **Higher-order closure inversion (`impl FnOnce(&mut State)`, callback-wrapped steps)**
   - *Avoid:* Wrapping a linear `load -> mutate -> save` or `check -> compute -> store` sequence inside a generic closure parameter.
   - *Use instead:* Write sequential imperative steps top-to-bottom or expose direct `load` and `save` methods.

6. **Combinator and arithmetic golf (nested `map_or_else`, long iterator chains, `.mul_add`)**
   - *Avoid:* Inside-out `Option`/`Result` combinator chains (`map_or_else`, chained `and_then`) and fused arithmetic methods like `.mul_add(...)` that obscure standard formulas.
   - *Use instead:* Use `let ... else`, `if let`, `match`, early returns, simple `for` loops, and standard `+` / `*` operators that read left-to-right.

7. **Representation ping-pong (`serde_json::Value` trees, redundant parse/serialize round-trips)**
   - *Avoid:* Passing or mutating untyped `serde_json::Value` trees, probing JSON maps by string keys, or serializing a struct only to re-parse it downstream.
   - *Use instead:* Parse once at the outer boundary into concrete Rust structs and enums, pass those types through all internal layers, and serialize once on output.

8. **Silent fallbacks, error swallowing, and stringly-typed guesses**
   - *Avoid:* Dropping fallible results with `let _ =`, `.ok()`, or `.unwrap_or_default()`, substituting silent defaults for missing required fields, or indexing untyped string maps.
   - *Use instead:* Validate required inputs at the boundary and fail fast with contextual `Result` errors naming the failing input or path. Reserve `let _ =` strictly for channel `send` (where receiver drop is expected) and cleanup inside `Drop`.

9. **Two owners for one behavior**
   - *Avoid:* Implementing the same behavior in two places where both copies must change together, such as a protocol field name, validation check, path rule, or lookup policy. Also avoid adding a second copy beside the existing owner instead of replacing it.
   - *Use instead:* Keep one canonical owner for that behavior. Put the change there and delete the obsolete code, types, tests, and Cargo dependencies in the same change.

10. **Blocking I/O and heavy sync work inside `async fn`**
    - *Avoid:* Calling `std::fs` (`exists`, `canonicalize`, `read`, `WalkDir`), synchronous Lua evaluation, or CPU-heavy image/audio work directly on the async executor—especially while holding an async lock.
    - *Use instead:* Isolate blocking and CPU work in synchronous functions invoked via `tokio::task::spawn_blocking` (or `tokio::fs` for single async file operations) after dropping async locks.

11. **Stringly-typed filesystem paths (`String` instead of `PathBuf` / `&Path`)**
    - *Avoid:* Storing, keying, or passing filesystem paths as `String`, or stripping path types with `.to_string_lossy()` inside domain types and maps.
    - *Use instead:* Keep `PathBuf` and `&Path` across structs, map keys, and internal APIs; format for display only at UI or log edges.

12. **Anonymous multi-tuples and tuple type aliases**
    - *Avoid:* Passing or returning 3+ element tuples (`(A, B, C)`) or hiding tuple layouts behind `type Foo = (A, B, C)`.
    - *Use instead:* Define a named `struct` with self-documenting field names.

13. **Silencing complexity and size lints (`#[allow(clippy::too_many_*)]`)**
    - *Avoid:* Adding `#[allow]` for `too_many_arguments`, `too_many_lines`, or `cognitive_complexity` to bypass refactoring, or adding per-item `#[allow]` for lints already enabled as `"allow"` under `[workspace.lints.clippy]` in `Cargo.toml`.
    - *Use instead:* Group parameters into a request/context struct and split multi-phase functions into cohesive step functions. *(Only flat, single-level exhaustive `match` mapping tables may allow `too_many_lines`.)*

14. **Shell string interpolation and ad-hoc text parsers (`sh -c`, manual arg loops)**
    - *Avoid:* Formatting shell strings with `format!` for `sh -c`, hand-rolling CLI parsers over `std::env::args()`, or repeating inline `.split(',')` parsing.
    - *Use instead:* Pass argv directly via `Command::new(bin).arg(...)`, centralize option parsing in one typed function, and use `clap` for CLI arguments unless ordered per-item flag grouping cannot be expressed cleanly (document the exception).

15. **Unbounded task fan-out (`tokio::spawn` in loops)**
    - *Avoid:* Spawning an unbounded `tokio::spawn` per item in a loop or detaching background tasks with no concurrency or shutdown bound.
    - *Use instead:* Bound concurrency (`buffer_unordered(n)` or a fixed worker pool) and tie background tasks to explicit shutdown or channel closure.

16. **Trait-machinery & micro-module bloat (manual `serde::Visitor`s, single-use `Iterator`s, tiny wrapper files)**
    - *Avoid:* Hand-writing `serde::de::Visitor` state machines to customize error strings, wrapping already-loaded slices in custom `Iterator` structs, splitting sub-30-line code into its own file, or re-wrapping already-encapsulated `pub(crate)` handles (`Sender`, actor handles, registries) in 1-line forwarding methods.
    - *Use instead:* Use `#[derive(Deserialize)]` when standard errors suffice or match directly on `mlua::Value`/tables, use plain loops over in-memory slices, keep small commands and DTOs co-located with their caller, and expose already-safe handles as `pub(crate)` within the crate.

17. **Lossy handoff and hidden stream limits (`try_send` drops, close-on-full, unnamed timeouts)**
    - *Avoid:* A required record stream that drops records or closes because a fixed queue is full, or that closes a live reader after an unnamed timeout constant. A slow consumer and a dead consumer are different states.
    - *Use instead:* Put one ordered queue or dedicated writer between producer and consumer. The producer send path keeps every record and never waits on the consumer. The consumer owns backpressure and closes on a write failure, a closed receiver, or the named shutdown contract. A capacity limit or timeout that drops records or closes a live stream is valid only when the design names that limit.
