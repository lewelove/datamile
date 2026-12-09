## Problem Statement

Actions in Datamile currently target only whole entity directories (`dirs` + `media`) by reading `<dir>/<media>.lock.json` off disk and running `run(ctx)` separately once per directory. Callers cannot address arbitrary subsections of a compiled Lock (such as a track, an image entry, or a tag), cannot batch multiple targets into one action run, and force clients like the web app to know filesystem paths just to invoke an action. Meanwhile, `d.action` carries per-media `label`/`description` callback machinery and nested `ActionPresentation` maps, declaration names allow characters that conflict with dot-separated path addressing, `d.get` mixes varargs with permissive dot-splitting and silent `nil` on malformed paths, and `datamile x` splits target resolution across `--dir` and `--media` flags.

## Solution

Replace directory-based action targeting with a unified WYSIWYG `TargetKey` (`[id, path]`) addressing model over in-memory Locks using 1-based `PathStep` arrays (`["album", "nodes", "track", 1]`) shared identically across the HTTP wire, Rust, `d.get`, and Lua `ctx.targets`. Standardize `d.get(target, path?)` on strict string-or-array path validation, restrict all `d.<unit>(name, ...)` declaration names to unique non-all-digit `[a-z0-9_]+` identifiers (and forbid unattached `d.node`s), upgrade `datamile x` to repeatable and interleaved `-t`/`--target` and `-l`/`--lock` flags with a `cwd` `*.lock.json` fallback, run every action once over all resolved targets in a single `ctx`, and simplify `d.action` to `{ label?, description?, run }` with a flat `ActionMap`.

## User Stories

1. As a Datamile user, I want every `d.<unit>(name, ...)` declaration name restricted to unique `[a-z0-9_]+` identifiers (never all digits) and every `d.node` attached to a `d.media`, so that dot-separated path notation never collides with numeric indices and dead or duplicate declarations fail at config load.
2. As a configuration author, I want `d.get(target, path?)` to accept either a dot-separated string or an array of string/positive-integer steps and return `target` on a nil or empty path, so that `d.get` shares one path model with actions.
3. As a configuration author, I want `d.get` to fail loudly whenever `path` has invalid syntax (empty segments, consecutive dots, non-positive indices, non-sequence tables), even when `target` is `nil`, so that typos never hide behind silent `nil` returns.
4. As a configuration author, I want `d.get` dot-strings to continue accepting hyphens in key names, so that external JSON documents like MusicBrainz (`release-group.id`) work naturally while arbitrary keys with dots use array paths.
5. As an action author or caller, I want `TargetKey` (`[id, path]`) to address any valid subsection of a compiled Lock—an entity (`["album"]`), a node (`["album", "nodes", "track", 1]`), a node list (`["album", "nodes", "track"]`), a tag, or an image entry—with no wildcard syntax or hidden translations.
6. As a client developer, I want wire `path` arrays to use WYSIWYG 1-based Lua indices (`["album", "nodes", "track", 1]`) with zero `0 <-> 1` conversion on the server, so that every layer speaks one path coordinate system and clients explicitly honor the API contract.
7. As an action author, I want `run(ctx)` invoked once per action request with `ctx = { targets, options, isatty }`, so that batch operations can process or spawn one command across multiple targets at once.
8. As an action author, I want each entry in `ctx.targets` to expose `{ media, id, path, lock, value }`, where `lock` is a shared Lua table reference to the full Lock (`{ [media] = ... }`) and `value` is the direct Lua reference or value at `d.get(lock, path)` (always unwrapped past the top media key), so that actions can act on the selected subsection directly or walk up to parent/root context.
9. As a configuration author, I want `d.action` simplified to `{ label?, description?, run }` with strict key validation, optional static string `label`/`description`, and no `media` clause, callback machinery, or `-`/`_` canonicalization, so that actions have one minimal contract.
10. As a client developer, I want `INIT` and `LOGIC_UPDATE` on `/ws` to carry a flat `ActionMap` (`{ [name]: { label?, description? } }`), so that clients know which actions exist and can display configured labels on hover without nested per-media structures.
11. As a client developer, I want `POST /api/x` to accept `{ name, targets, options, execute }` with `execute` defaulting to `true` and `options` accepting `string[]` or `null`, so that UI buttons and scripts can invoke actions against one or more `TargetKey`s without knowing filesystem paths.
12. As a CLI user, I want `datamile x <NAME>` to accept repeatable, interleaved `-t`/`--target <ID> <PATH>` and `-l`/`--lock <FILE> [<PATH>]` flags plus `-- <OPTION>...`, falling back to `*.lock.json` in `cwd` when neither flag is passed, so that CLI target selection is concise while the server remains the sole authority for validating targets.
13. As a CLI user, I want `datamile x` to send `execute: false` and receive deduplicated Locks plus target coordinates (`ActionTargets`) from the daemon, so that interactive terminal actions run in my TTY without transferring duplicate Locks over HTTP.

## Implementation Decisions

- **Naming and schema validation:**
  - All `d.*(name, ...)` declarations (`d.media`, `d.node`, `d.action`, `d.interface`, `d.filter`, `d.grouper`, `d.order`, `d.library`, `d.shelf`, `d.cabinet`) enforce non-empty ASCII `[a-z0-9_]+` with at least one non-digit (`[a-z_]`) and ban duplicate names. Dash-to-underscore canonicalization is removed everywhere (including `datamile interface`).
  - Unattached `d.node` declarations (not reachable from any `d.media`) fail Phase 0 schema validation.
- **Standardized `d.get(target, path?)`:**
  - Accepts at most two arguments (`target`, optional `path`). Varargs are removed.
  - `path` may be `nil`, a string, or a contiguous 1-based array of non-empty strings and finite positive integers (`>= 1`). Any other value or malformed syntax (including `""`, leading/trailing dots, `..`, index `<= 0`, leading-zero numeric segments like `01`, or non-list tables) fails loudly before inspecting `target`.
  - When `path` is `nil` or `{}`, `d.get` returns `target`. String paths split on `.` and convert positive integer segments to `number` (leaving hyphenated keys like `release-group` intact); array paths index each key/integer literally with no fallback between integer and string keys.
- **WYSIWYG `PathStep`, `TargetKey`, and Lock resolution:**
  - `PathStep` is `Key(String) | Index(usize)`, serialized untagged in JSON and Lua as `["album", "nodes", "track", 1]`. Indices are 1-based everywhere (`0` is rejected loudly).
  - `TargetKey` serializes as a 2-tuple `[id, path]`, rejecting an empty `id`, an empty `path`, `path[0]` not being a `Key(media)`, empty keys, or `Index(0)`. `EntityKey` (`{ media_type, dir }`) remains in `datamile-lock` for discovery, state tracking, watcher invalidation, and image cache ownership.
  - No wildcards (`*`): every `TargetKey` resolves one exact subsection in the compiled Lock.
  - Server-side target resolution reads `raw_json` strictly from `LogicEngine` in memory (never from disk), verifies `path[0]` is a registered media type in `MediaManifest`, looks up `(media, id)` (`404 Not Found` if missing), parses `LockFile`, and walks `path` across the Lock (`400 Bad Request` if missing or out of bounds).
- **`d.action` and `ActionMap`:**
  - `d.action(name, { label?, description?, run })` rejects duplicate names, rejects any key outside `{ label, description, run }`, requires `run` to be a function, and validates optional `label` and `description` as non-empty static strings.
  - `ActionMap` is a flat map `{ [name]: ActionDef }` where `ActionDef` is `{ label?, description? }`. `INIT` and `LOGIC_UPDATE` broadcast `actions` as this flat `ActionMap`.
- **Runtime action `ctx` (`ActionTarget`, `ActionTargets`, `ActionInput`):**
  - `ActionTarget` carries `{ media, id, path, lock_index }` (shared between `ActionTargets` over HTTP and `ActionInput` in `datamile-domain`, re-exported by `datamile-server`).
  - `MediaVm::execute_action(name, input)` converts each unique `LockFile` in `input.locks` once into a Lua table `{ [media_type] = EntityLock }`, resolves each target's `value` by walking `target.path` on that Lua table, and invokes `run(ctx)` once with `ctx = { targets, options, isatty }`.
  - Each entry in `ctx.targets` exposes `{ media, id, path, lock, value }`. Because `path[1]` is always `media_type`, `value` is always unwrapped past the top `{ [media] = ... }` envelope (so root `["album"]` gives `EntityLock`, and `d.get(target.lock, target.path) == target.value` always holds). Targetless calls pass `targets = {}`.
- **`POST /api/x`:**
  - `XRequest` accepts strictly `{ name, targets?, options?, execute? }` (`deny_unknown_fields`), with `targets` defaulting to `[]`, `options` accepting `string[] | null` (optional, defaulting to `[]`), and `execute` defaulting to `true`.
  - Unknown actions (`404`) and browser `execute: false` requests (`400`) are rejected before resolution.
  - When `execute` is `true`, executes `run(ctx)` once on `LuaActor` and returns `{ "status": "ok" }` (or `500` `{ "error": "..." }` if `run(ctx)` raises).
  - When `execute` is `false`, returns `ActionTargets` (`{ locks, targets }`) with `locks` deduplicated by `(media, id)` in order of first reference.
- **CLI (`datamile x`):**
  - Syntax: `datamile x <NAME> [-t/--target <ID> <PATH>]... [-l/--lock <FILE> [<PATH>]]... [-- <OPTION>...]`, with `<NAME>` first so `-l`'s optional second argument is unambiguous.
  - Preserves exact interleaved order of `-t` and `-l` occurrences.
  - Parses string paths using the exact same `string -> Vec<PathStep>` syntax parser as `d.get` without validating against schema or daemon state locally.
  - `-l <FILE> [PATH]` expands `~`, reads `<FILE>`, strips `.lock.json` to get `<name>`, reads `json[name].id` as a non-empty string, and builds `TargetKey { id, path }` using `[PATH]` if given or `<name>` otherwise.
  - When neither `-t` nor `-l` is passed, scans `cwd` for `*.lock.json`: `1` file converts via the `-l` rule; `> 1` files fails requiring `-t` or `-l`; `0` files sends `targets = []`.
  - Sends `execute: false` to `/api/x` and executes `run(ctx)` once locally on `MediaVm`.
- **Web app alignment:**
  - Consumes `actions: ActionMap` on `INIT`/`LOGIC_UPDATE`, displays `actions[name]?.label` on hover (`title`) over action buttons (falling back to built-in button labels when `label` is absent), checks `hasAction(name)`, and sends `[[albumId, ["album"]]]` or `[]` `TargetKey` payloads to `POST /api/x`.

## Testing Decisions

Tests verify observable behavior at crate, Lua VM, HTTP/WebSocket, CLI, and web-app seams without mocking internal state. Obsolete tests covering removed behavior (`media` scoping on actions, `ActionPresentation` callbacks, `-`/`_` canonicalization, varargs `d.get`, `--dir`/`--media` on CLI, `dirs`/`media` on `/api/x`) are removed or rewritten:

- **Lock path & stdlib seam (`datamile-lock`, `datamile-stdlib`):** Unit tests for `PathStep` and `TargetKey` 2-tuple serialization, shared `parse_path` rules (positive 1-based indices, rejecting `0`/leading zeros/empty segments, allowing `-`), `LockFile::validate_path` across root/nodes/tags/objects/images, and rigid `d.get(target, path?)` (empty/nil identity, syntax errors before `target` check, literal array keys, hyphenated string keys).
- **Lua VM & schema seam (`datamile-domain`):** Unit tests for non-all-digit `[a-z0-9_]+` and duplicate-name rejection across all `d.*` declarations, unattached `d.node` rejection, simplified `d.action` (`{ label?, description?, run }`), and `MediaVm::execute_action` `ctx.targets` shape (shared `lock` ref, unwrapped `value` ref, WYSIWYG `path`, empty `targets`).
- **HTTP & WebSocket seam (`datamile-tests`):** Live `TestServer` tests covering `POST /api/x` (in-memory `raw_json` resolution, root/node/tag/object/image targets, `options` as `string[] | null`, rejecting invalid `TargetKey`s / unknown keys / browser `execute: false`, deduplicated `ActionTargets` on `execute: false`, error status codes) and flat `ActionMap` on `INIT` / `LOGIC_UPDATE`.
- **CLI seam (`datamile` E2E):** `x_cli` tests covering `-t`/`--target`, `-l`/`--lock` (relative, `~`-expanded, optional `[PATH]`, interleaved with `-t`), `-- <OPTION>...`, `cwd` `*.lock.json` heuristic (`0`, `1`, `> 1` locks), server-side rejection of invalid targets constructed from forged `-l`, and rejection of removed `--dir`/`--media` flags.
- **Web app seam (`interfaces/web-app`):** `bun test` and `bun run lint` covering flat `ActionMap` helpers (`hasAction`, `actionLabel`), hover `title` rendering, and `executeAction` `TargetKey` payloads.

## Out of Scope

- `d.x` (in-Lua action invocation).
- Wildcard expansion (`*` / `[]`) on `TargetKey` or `d.get`.
- `d.mpv`, `d.on`, `d.remote`, session management, and replacing `datamile-mpd`.
- Configurable UI button-binding editor menus in the web app.
- Changing `MPD_STATUS.node_index` from 0-based to 1-based.

## Further Notes

- Existing user configs (such as `~/.config/datamile/actions.lua`, `libraries/experimental.lua`) that use `Experimental` (uppercase), `ctx.lock` / `ctx.media`, `d.action(..., { media = ... })`, or vararg `d.get(ctx.lock, ctx.media, "location", "path")` will need updating after this lands (`ambient50` remains valid under `[a-z0-9_]+`).
