### 1. Strict `[a-z0-9_]+` Non-All-Digit Naming & Unattached Node Checks (`datamile-domain`, `datamile`)

- Add a shared identifier helper in Lua (`core.lua` / `media.lua`) and Rust (`schema.rs`):
  - Non-empty ASCII string.
  - Every byte matches `[a-z0-9_]` (`c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'`).
  - Contains at least one `[a-z_]` (not all ASCII digits, so declaration names can never collide with integer steps in dot-paths).
- Enforce `[a-z0-9_]+` (non-all-digit) and ban duplicate names across **all** `d.<unit>(name, ...)` declarations:
  - `d.media`, `d.node` (in `media.lua` and `schema.rs`),
  - `d.action`, `d.interface`, `d.filter`, `d.grouper`, `d.order`, `d.library`, `d.shelf`, `d.cabinet` (in `config.lua` and `schema.rs`).
- Reject empty strings, all-digit names, uppercase letters, hyphens, dots, or duplicate declarations with a contextual error naming the unit kind and bad/duplicate name.
- Include `declared_nodes: Vec<String>` (all keys from `REGISTRY.media_nodes`) in `__DATAMILE_GET_MEDIA_MANIFEST()`.
- In `validate_media_schema` (`crates/datamile-domain/src/schema.rs`):
  - Validate `[a-z0-9_]+` (non-all-digit) on all media names, node names, logic unit names, action names, and interface names.
  - Collect every node name reachable from any `d.media`'s `nodes` tree; fail Phase 0 if any `declared_nodes` entry is unattached (`d.node '<name>' is not attached to any d.media`).
  - Remove `MediaPresence`, `actions: &ActionDeclarations`, and `require_media` usage for actions.
- In `crates/datamile/src/interface.rs`: remove `.replace('-', "_")` so interface lookup uses the declared name verbatim.

### 2. Rigid `d.get(target, path?)` (`crates/datamile-stdlib`)

Update `crates/datamile-stdlib/src/functions/get/mod.lua` to `function(target, ...)` with strict 1–2 argument arity:
- If `select("#", ...) > 1`, error (`"d.get: expected at most 2 arguments (target, path?)"`).
- Extract `local path = ...`.
- Parse and validate `path` **before** inspecting `target`:
  - `path == nil`: return `target`.
  - `type(path) == "string"`:
    - Reject `""`, leading `.`, trailing `.`, or `..` (`error("d.get: invalid path syntax ...")`).
    - Split on `.` by index scan (`string.find(..., ".", pos, true)`):
      - If segment matches `^[0-9]+$`:
        - Reject `"0"` or leading zeros (`segment:sub(1, 1) == "0"`): error (`"d.get: path index must be a positive integer (>= 1)"`).
        - Parse `tonumber(segment)` and check finite positive integer; push integer step.
      - Otherwise push string step (allows `-`, e.g., `"release-group"`).
  - `type(path) == "table"`:
    - Require `H.islist(path)` (contiguous 1-based sequence; `{}` is valid and empty).
    - For each `i, step in ipairs(path)`:
      - Must be `(type(step) == "string" and step ~= "")` or `(H.is_finite(step) and math.floor(step) == step and step >= 1)`.
      - Otherwise error (`"d.get: path step %d must be a non-empty string or positive integer"`).
  - Any other `type(path)`: error (`"d.get: path must be a string, list, or nil"`).
- Walk `steps` starting from `current = target`:
  - If `#steps == 0`, return `target`.
  - For each `step` in `steps`:
    - If `type(current) ~= "table"`, return `nil`.
    - `current = current[step]` (no numeric/string cross-fallback).
  - Return `current`.

### 3. `PathStep`, `parse_path`, `TargetKey`, and `LockFile::validate_path` (`crates/datamile-lock`)

Add to `crates/datamile-lock`:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PathStep {
    Key(String),
    Index(usize),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "(String, Vec<PathStep>)", into = "(String, Vec<PathStep>)")]
pub struct TargetKey {
    pub id: String,
    pub path: Vec<PathStep>,
}
```

- `parse_path(raw: &str) -> Result<Vec<PathStep>, LockError>`:
  - Rejects `""`, leading `.`, trailing `.`, or `..` (`LockError::InvalidTargetPath`).
  - Splits on `.`:
    - If segment consists solely of ASCII digits:
      - Rejects leading `'0'` (including `"0"`, `"00"`, `"01"`) -> `LockError::InvalidTargetPath`.
      - Parses as `usize` -> `PathStep::Index(n)` (failing on overflow).
    - Otherwise -> `PathStep::Key(segment.to_string())`.
- `TargetKey::try_from((id, path))`:
  - Rejects empty `id`.
  - Rejects empty `path`.
  - Rejects `path[0]` if not `PathStep::Key(media)` or `media.is_empty()`.
  - Rejects any empty `PathStep::Key("")` or `PathStep::Index(0)`.
  - Exposes `pub fn media_type(&self) -> &str` returning `path[0]`'s key string.
- `LockFile::validate_path(&self, path: &[PathStep]) -> Result<(), LockError>`:
  - Checks `path.first()` is `Some(PathStep::Key(media))` matching `self.media_type` (otherwise `LockError::InvalidTargetPath`).
  - Converts `&self.entity` via `serde_json::to_value(&self.entity)` and walks `path[1..]`:
    - `PathStep::Key(k)` -> requires `Value::Object`, looks up `map.get(k)` (missing returns `LockError::InvalidTargetPath`).
    - `PathStep::Index(i)` -> requires `i >= 1`, requires `Value::Array`, looks up `arr.get(i - 1)` (missing/out-of-bounds returns `LockError::InvalidTargetPath`).

### 4. Simplified `d.action`, `ActionDef`, and `ActionMap` (`crates/datamile-domain`)

In `core.lua` and `config.lua`:
- `datamile.action(name, t)`:
  - Validates `name` passes the shared `[a-z0-9_]+` non-all-digit check; rejects duplicate names.
  - Validates `t` is a table, `type(t.run) == "function"`.
  - Rejects any key in `t` other than `label`, `description`, `run` (including `media`).
  - Validates `t.label` and `t.description` if non-nil: must be non-empty strings (`type(v) == "string" and v ~= ""`).
  - Preserves declaration order in `REGISTRY.actions_order`; stores `{ label, description, run }` in `REGISTRY.actions[name]`.
- `__DATAMILE_GET_ACTIONS()` returns `IndexMap<String, ActionDef>` (or preserves `actions_order` into `ActionMap` in Rust):
  ```rust
  #[derive(Debug, Deserialize, Serialize, Clone, Default, PartialEq, Eq)]
  pub struct ActionDef {
      #[serde(default, skip_serializing_if = "Option::is_none")]
      pub label: Option<String>,
      #[serde(default, skip_serializing_if = "Option::is_none")]
      pub description: Option<String>,
  }

  pub type ActionMap = IndexMap<String, ActionDef>;
  ```
- Remove `ActionPresentation`, `ActionEntry`, `ActionDeclarations`, `resolve_actions`, `__DATAMILE_RESOLVE_ACTIONS`, and `ActionCtx`.
- `ConfigSnapshot.actions` is `ActionMap`.

### 5. `ActionTarget`, `ActionTargets`, `ActionInput`, and `MediaVm` Execution (`crates/datamile-domain`)

Replace `ActionCtx` with WYSIWYG types aligned with Lua `ctx`:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionTarget {
    pub media: String,
    pub id: String,
    pub path: Vec<PathStep>,
    pub lock_index: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionTargets {
    pub locks: Vec<LockFile>,
    pub targets: Vec<ActionTarget>,
}

#[derive(Debug, Clone)]
pub struct ActionInput {
    pub locks: Vec<LockFile>,
    pub targets: Vec<ActionTarget>,
    pub options: Vec<String>,
    pub isatty: bool,
}
```

How `MediaVm::execute_action(&self, name: &str, input: &ActionInput) -> Result<()>` builds `ctx` in Lua:
1. Convert each `LockFile` in `input.locks` **once** into a Lua table (`lock_tables[i]`), WYSIWYG `{ [media_type] = EntityLock }`.
2. Build `ctx.targets` (1-based Lua sequence):
   - `target.media = t.media`
   - `target.id = t.id`
   - `target.lock = lock_tables[t.lock_index]` (shared Lua table reference)
   - `target.path`: Lua sequence built directly from `t.path` (`Key(s)` -> Lua string, `Index(n)` -> Lua integer `n`)
   - `target.value`: walk `lock_tables[t.lock_index]` along `t.path` in Lua so `target.value` is a direct Lua reference to that table (or scalar value) and `d.get(target.lock, target.path) == target.value` always holds. Since `t.path` always starts with `Key(media)`, `target.value` is always unwrapped past the top `media_type` envelope.
3. Set `ctx.options = input.options` and `ctx.isatty = input.isatty`.
4. Call `run(ctx)` once.

### 6. HTTP Endpoints (`crates/datamile-server`)

Re-export `ActionDef`, `ActionInput`, `ActionMap`, `ActionTarget`, and `ActionTargets` from `datamile-server` (and `PathStep`, `TargetKey` from `datamile-lock`).

#### `POST /api/x`
- `XRequest`:
  ```rust
  #[derive(Debug, Clone, Deserialize, Serialize)]
  #[serde(deny_unknown_fields)]
  pub struct XRequest {
      pub name: String,
      #[serde(default)]
      pub targets: Vec<TargetKey>,
      #[serde(default)]
      pub options: Option<Vec<String>>,
      #[serde(default = "default_true")]
      pub execute: bool,
  }
  ```
  - `options` accepts `string[]` or `null` (or omitted); `"options": "-f"` fails deserialization with `422 Unprocessable Entity`. `options.unwrap_or_default()` becomes `ActionInput.options`.
- `pub type XResponse = ActionTargets;` (`{ locks: Vec<LockFile>, targets: Vec<ActionTarget> }`) returned when `execute == false`.
- Checks & Resolution:
  - Validate `request.name` is registered in `config.actions` (exact match, no `-` -> `_` replacement) -> unknown action returns `404 Not Found`.
  - `!request.execute && is_browser(&headers)` -> `400 Bad Request`.
  - Resolve all `request.targets` on a blocking thread against `config.state.media_types()` and `LogicEngine`'s in-memory `raw_json` (never touching disk):
    - `media = target.media_type()` not in `config.state.media_types()` -> `400 Bad Request`.
    - Unknown `(media, target.id)` in `LogicEngine` -> `404 Not Found`.
    - Corrupt stored `raw_json` (`LockFile::from_json_str` fails) -> `500 Internal Server Error`.
    - `lock.validate_path(&target.path)` fails -> `400 Bad Request`.
    - Deduplicate `LockFile`s by `(media, id)` in order of first reference.
- Execution:
  - `execute == true`: runs `actor.execute_action(&request.name, input)` once on `LuaActor`. Returns `200 OK` `{ "status": "ok" }` or `500` `{ "error": "..." }` if `run(ctx)` raised.
  - `execute == false`: returns `200 OK` `ActionTargets { locks, targets }`.

#### `/ws` (`INIT` & `LOGIC_UPDATE`)
- `"actions": ActionMap` (`{ "<name>": { "label"?: "...", "description"?: "..." } }`).

### 7. CLI (`crates/datamile/src/x.rs`)

- Signature (`<NAME>` forced first at `index = 1` so `-l`'s optional path argument is unambiguous):
  ```rust
  #[derive(Args)]
  pub(crate) struct XArgs {
      #[arg(value_name = "NAME", required = true, index = 1)]
      name: String,
      #[arg(
          short = 't',
          long = "target",
          value_names = ["ID", "PATH"],
          num_args = 2,
          action = clap::ArgAction::Append
      )]
      targets: Vec<String>,
      #[arg(
          short = 'l',
          long = "lock",
          value_names = ["FILE", "PATH"],
          num_args = 1..=2,
          action = clap::ArgAction::Append
      )]
      locks: Vec<String>,
      #[arg(last = true, value_name = "OPTION")]
      options: Vec<String>,
  }
  ```
- Order-preserving extraction via `clap::ArgMatches`:
  - Because `-l` has `num_args = 1..=2` and can interleave with `-t`, parse the raw `ArgMatches` for the `x` subcommand using `get_occurrences::<String>("lock")` + `indices_of("lock")` and `get_occurrences::<String>("target")` + `indices_of("target")`, merge by argv index, and build `targets: Vec<TargetKey>` in exact caller order:
    - `-t <ID> <PATH>`: parse `<PATH>` via `datamile_lock::parse_path` (`string -> Vec<PathStep>`) and push `TargetKey::try_from((id, path))`.
    - `-l <FILE> [PATH]`: expand `~` (`datamile_fs::expand_path`) and read `<FILE>` locally; strip `LOCK_SUFFIX` (`.lock.json`) from file name to get `<name>` (erroring if missing `.lock.json`); parse JSON (`serde_json::Value`) and extract `json[name]["id"]` as non-empty string; take `[PATH]` if provided else `<name>` as `path_str`; parse `path_str` via `datamile_lock::parse_path` and push `TargetKey::try_from((id, path))`.
- Default heuristic when neither `-t` nor `-l` is passed:
  - Scan `.` (`cwd`, non-recursive) for `*.lock.json` files (`is_lock_file` && `is_file`), sorted by name:
    - `0` files -> `Vec::new()` (targetless).
    - `1` file -> apply the `-l` rule above with no override path.
    - `> 1` files -> bail with `ambiguous locks in '<cwd>' (<files>); pass -t/--target <ID> <PATH> or -l/--lock <FILE>`.
- Flow on blocking thread:
  1. `load_config_only` + `require_daemon`.
  2. Construct `targets: Vec<TargetKey>` as above (never validating against config/schema/actions locally).
  3. Send `POST /api/x` `{ name: self.name, targets, options: self.options, execute: false }` via `DaemonClient::fetch_x` -> receive `ActionTargets { locks, targets }`.
  4. Build `ActionInput { locks, targets, options, isatty }` and execute `loaded.vm.execute_action(&self.name, &input)` once. Exit `0` on success, `1` on error.

### 8. Web App (`interfaces/web-app`)

- Update `types.ts`:
  - `ActionDef { label?: string | null; description?: string | null }` and `ActionMap = Record<string, ActionDef>`.
  - `PathStep = string | number` and `TargetKey = [string, PathStep[]]`.
  - `WsMessage` `INIT` & `LOGIC_UPDATE` carry `actions?: ActionMap`; drop `ActionPresentation` and `ActionEntry`.
- Update `library/actions.ts` and `library/collection.svelte.ts`:
  - `actions: ActionMap = $state({})`.
  - `hasAction(actions, name)` checks `Object.hasOwn(actions, name)`.
  - `actionLabel(actions, name)` returns `actions[name]?.label ?? null`.
  - `actionDescription(actions, name)` returns `actions[name]?.description ?? null`.
- Update `api.ts`:
  - `executeAction(name: string, targets: TargetKey[] = [], options: string[] | null = null)` posts `{ name, targets, options, execute: true }` to `/api/x`.
- Update `ModalDrawer.svelte`, `NavigationBar.svelte`, and `App.svelte`:
  - `ModalDrawer.svelte`: send `[[albumId, ["album"]]]` when `albumId` is non-empty; render `title={collection.actionLabel(action.name) || action.fallback}` on hover.
  - `NavigationBar.svelte`: send `executeAction("open_config_in_terminal")` (targetless `[]`); render `title={collection.actionLabel("open_config_in_terminal") || "Open Config"}` on hover.
  - `App.svelte`: check `collection.hasAction(name)` and invoke `executeAction(name, [[shortcutAlbumId, ["album"]]])` (or `[]` for `open_config_in_terminal`) using `shortcutAlbumId` directly without `shortcutAlbumPath`.
