### #1: [ ] Unique `[a-z0-9_]+` non-all-digit names, rigid `d.get`, `PathStep`, `TargetKey`, and `LockFile::validate_path`

**What to build:** Enforce unique non-all-digit `[a-z0-9_]+` names across all `d.<unit>(name, ...)` declarations and forbid unattached `d.node`s in `datamile-domain` (and remove `-` -> `_` replacement on `datamile interface`); standardize `d.get(target, path?)` on strict string-or-array paths in `datamile-stdlib`; add `PathStep`, `parse_path`, `TargetKey`, and `LockFile::validate_path` in `datamile-lock`.

**Blocked by:** None (can start immediately)

- **TDD tests:**
  - `datamile-stdlib`: `d.get(target, path?)` returns `target` for `nil` or `{}` paths; splits valid dot-strings (preserving hyphens like `"release-group.id"`, turning positive ints into numeric lookups without falling back to string keys); validates `path` before inspecting `target` so malformed syntax (`""`, `".a"`, `"a."`, `"a..b"`, `"a.0"`, `"a.01"`, non-list tables, empty/zero/float array steps, >2 arguments) fails loudly even when `target` is `nil`; array paths handle literal keys containing dots or numeric strings (`{ "1" }`).
  - `datamile-lock`: `parse_path` parses `"album"` and `"album.nodes.track.1"` (preserving `-` in segments) and rejects `""`, leading/trailing dots, `..`, `"0"`, `"01"`; `TargetKey` JSON 2-tuple round-trip rejects empty `id`, empty `path`, non-key first step, empty key steps, and `Index(0)`; `LockFile::validate_path` accepts valid paths across root, `location`, `tags`, `objects`, `images`, and `nodes`, and rejects unknown media types, missing keys, non-positive or out-of-bounds 1-based indices, and indexing scalars/objects.
  - `datamile-domain`: All `d.*(name, ...)` declarations reject uppercase, hyphens, dots, empty strings, all-digit names (like `"123"`), and duplicate names, while accepting `[a-z0-9_]+` with at least one non-digit (like `"ambient50"`); Phase 0 rejects unattached `d.node`s. Drop obsolete tests covering vararg `d.get` or `-` canonicalization.
- **Acceptance criteria:**
  - [ ] `PathStep`, `parse_path`, `TargetKey`, and `LockFile::validate_path` are exported from `datamile-lock`
  - [ ] `d.get(target, path?)` strictly validates string/array paths before walking `target`
  - [ ] All `d.*(name, ...)` declarations outside non-all-digit `[a-z0-9_]+`, duplicate names, and unattached `d.node`s fail Phase 0 / config load
  - [ ] `devenv shell -- lint` and workspace unit tests pass

---

### #2: [ ] Simplified `d.action`, flat `ActionMap` on `/ws`, and `ActionInput` (`ctx.targets`)

**What to build:** Strip `media` scoping, callback `label`/`description`, and `ActionPresentation` nesting from `d.action` and `/ws`; enforce strict `{ label?, description?, run }` body keys; introduce `ActionDef`, `ActionMap`, `ActionTarget`, `ActionTargets`, and `ActionInput` in `datamile-domain`; build `ctx = { targets, options, isatty }` in `MediaVm::execute_action` with WYSIWYG `path`, shared `lock` Lua refs, and unwrapped `value` refs. Drop dead tests for `ActionPresentation`, `media` scoping, and label/description callbacks.

**Blocked by:** #1

- **TDD tests:**
  - `datamile-domain`: `d.action` accepts optional static `label`/`description` strings, rejects unknown keys (including `media`), rejects function callbacks or empty strings, and rejects duplicate names.
  - `datamile-domain`: `MediaVm::execute_action` passes `ctx.targets` entries with `{ media, id, path, lock, value }`, shares one Lua `lock` table reference across targets of the same entity, unwraps `value` to match `d.get(lock, path)` (root `["album"]` unwraps to `EntityLock`, scalar paths give scalars), and passes `targets = {}` when empty.
  - `datamile-server`: `INIT` and `LOGIC_UPDATE` emit `"actions"` as a flat `ActionMap` (`{ "<name>": { "label"?: ..., "description"?: ... } }`).
- **Acceptance criteria:**
  - [ ] `ActionPresentation`, `ActionEntry`, `ActionDeclarations`, `ActionCtx`, and `__DATAMILE_RESOLVE_ACTIONS` are deleted
  - [ ] `ctx.targets` entries expose `{ media, id, path, lock, value }` matching `d.get(lock, path)`
  - [ ] `INIT` and `LOGIC_UPDATE` emit `actions` as flat `ActionMap`
  - [ ] `devenv shell -- lint` and unit tests pass

---

### #3: [ ] `POST /api/x` over `TargetKey` targets from in-memory Locks

**What to build:** Replace `dirs`/`media` in `POST /api/x` with `{ name, targets, options, execute }` (`options: string[] | null`), validate `TargetKey` paths strictly against registered media types and `LogicEngine`'s in-memory `raw_json` via `LockFile::validate_path` (never reading disk), return deduplicated `ActionTargets` (`{ locks, targets }`) when `execute: false`, and execute once on `LuaActor` when `execute: true`. Re-export `ActionDef`, `ActionInput`, `ActionMap`, `ActionTarget`, `ActionTargets`, `PathStep`, and `TargetKey` from `datamile-server`.

**Blocked by:** #2

- **TDD tests (`datamile-tests`):**
  - `POST /api/x` (`execute: true`) runs once across multiple `TargetKey`s targeting root entities, 1-based nodes, tags, objects, and image entries; accepts `options` as `string[]`, `null`, or omitted; rejects raw string `options` (`422`), invalid `TargetKey`s like empty `path` or index `0` (`422`), unknown keys like `dirs`/`media` (`422`), browser `execute: false` (`400`), unknown media type (`400`), missing Lock path or out-of-bounds 1-based index (`400`), missing action or missing `(media, id)` entity (`404`), and returns `500` when `run(ctx)` raises.
  - `POST /api/x` (`execute: false`) returns deduplicated `locks` once per referenced entity and `targets` (`ActionTarget`) carrying `{ media, id, path, lock_index }`.
- **Acceptance criteria:**
  - [ ] `POST /api/x` accepts only `{ name, targets, options, execute }` (`execute` default `true`, `options` as `string[] | null`)
  - [ ] Target resolution reads strictly from in-memory `LogicEngine` (`raw_json`), never disk
  - [ ] `datamile-tests/tests/actions.rs` and `lua_actor.rs` rewritten against the new contract and green

---

### #4: [ ] `datamile x` CLI with `-t`/`--target`, `-l`/`--lock`, and `cwd` `*.lock.json` heuristic

**What to build:** Replace `--dir` and `--media` on `datamile x` with `<NAME>` first plus repeatable, interleaved `-t`/`--target <ID> <PATH>` and `-l`/`--lock <FILE> [<PATH>]`, parse string paths via `parse_path`, implement the `cwd` `*.lock.json` heuristic when neither flag is passed, forward `targets` and `options` (`string[]`) to `/api/x` (`execute: false`) without validating schema/entities locally, and execute `run(ctx)` once locally on `MediaVm`. Drop dead tests for `--dir`/`--media` and `media` scoping.

**Blocked by:** #3

- **TDD tests:**
  - `-t`/`--target <ID> <PATH>` repeated runs `run(ctx)` once with multiple targets (root, 1-based node, tag/object paths, and `-- <OPTION>...`).
  - `-l`/`--lock <FILE> [PATH]` (relative, `~`-expanded, with and without `[PATH]` override, and interleaved with `-t` / `-l`) reads `[name].id` from `<name>.lock.json` and preserves exact argument order; a forged `--lock` with a non-existent id fails at the server (`404`), and invalid `[PATH]` syntax fails at `parse_path`.
  - Omitting `-t` and `-l`: in a dir with 1 `*.lock.json` targets `[id, [name]]`; in a dir with 2 `*.lock.json` fails with an ambiguity error; in a dir with 0 `*.lock.json` runs targetless (`targets = {}`).
  - Passing old `--dir` or `--media` flags fails CLI argument parsing.
- **Acceptance criteria:**
  - [ ] `datamile x` accepts only `<NAME>` followed by repeatable/interleaved `-t`/`--target <ID> <PATH>` and `-l`/`--lock <FILE> [<PATH>]` and `-- <OPTION>...`
  - [ ] CLI parses path strings and reads `--lock` `id` locally without validating schema/actions/entities before calling `/api/x`
  - [ ] All E2E tests for `datamile x` pass

---

### #5: [ ] Web app and docs alignment

**What to build:** Update `interfaces/web-app` to consume flat `actions: ActionMap` from `INIT`/`LOGIC_UPDATE`, show `action.label` on hover (`title`) over action buttons (with fallback labels), and invoke `POST /api/x` with `[albumId, ["album"]]` / `[]` `TargetKey` payloads and `options: string[] | null`; update generated docs (`stdlib/get.md`, `config/actions.md`, `config/media.md`, `config/logic.md`, `config/interfaces.md`, `cli/x.md`, `web/x.md`, `web/ws.md`, and `crates/datamile-{lock,domain,server}.md`) to match the new contract.

**Blocked by:** #3, #4

- **TDD tests (`interfaces/web-app`):**
  - `actions.test.ts`: `hasAction(actions, name)` checks `Object.hasOwn(actions, name)` and `actionLabel(actions, name)` returns the configured label or `null`.
  - `api.test.ts`: `executeAction(name, targets, options)` posts `{ name, targets, options, execute: true }` to `/api/x`.
- **Acceptance criteria:**
  - [ ] `interfaces/web-app` action buttons (`ModalDrawer`, `NavigationBar`, `App.svelte` shortcuts) send `TargetKey` payloads and display `label` on hover (`title`)
  - [ ] `devenv shell -- lint`, `devenv shell -- tests`, and `devenv shell -- build` all pass cleanly
